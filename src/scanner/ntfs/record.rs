//! Parsing of NTFS on-disk structures: file records, their attributes and
//! data runs. No I/O here, so it builds and is tested on every platform;
//! only Windows reads a real volume.
#![cfg_attr(not(windows), allow(dead_code))]

pub(crate) const ATTR_STANDARD_INFORMATION: u32 = 0x10;
pub(crate) const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
pub(crate) const ATTR_FILE_NAME: u32 = 0x30;
pub(crate) const ATTR_DATA: u32 = 0x80;
pub(crate) const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END: u32 = 0xFFFF_FFFF;

pub(crate) const FLAG_IN_USE: u16 = 0x0001;
pub(crate) const FLAG_DIRECTORY: u16 = 0x0002;

pub(crate) const NAMESPACE_DOS: u8 = 2;

pub(crate) const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
pub(crate) const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

/// NTFS protects every 512 bytes of a record with the update sequence,
/// whatever the disk's sector size.
const FIXUP_STRIDE: usize = 512;

pub(crate) fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    let s = b.get(o..o.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

pub(crate) fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    let s = b.get(o..o.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    let s = b.get(o..o.checked_add(8)?)?;
    let mut a = [0u8; 8];
    a.copy_from_slice(s);
    Some(u64::from_le_bytes(a))
}

/// Record number part of a file reference (low 48 bits).
pub(crate) fn ref_record(r: u64) -> u64 {
    r & 0x0000_FFFF_FFFF_FFFF
}

/// Sequence number part of a file reference (high 16 bits).
pub(crate) fn ref_seq(r: u64) -> u16 {
    (r >> 48) as u16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordError {
    /// No "FILE" signature: never used, or zeroed.
    NotFile,
    /// A sector's check value does not match: the record was torn mid-write.
    Torn,
    /// Offsets point outside the record.
    Malformed,
}

/// Undo the update-sequence protection in place.
pub(crate) fn apply_fixup(rec: &mut [u8]) -> Result<(), RecordError> {
    if rec.get(0..4) != Some(b"FILE".as_slice()) {
        return Err(RecordError::NotFile);
    }
    let usa_ofs = u16_at(rec, 4).ok_or(RecordError::Malformed)? as usize;
    let usa_count = u16_at(rec, 6).ok_or(RecordError::Malformed)? as usize;
    if usa_count == 0 {
        return Err(RecordError::Malformed);
    }
    let usn = u16_at(rec, usa_ofs).ok_or(RecordError::Malformed)?;
    for i in 1..usa_count {
        let end = i * FIXUP_STRIDE;
        if end > rec.len() {
            return Err(RecordError::Malformed);
        }
        if u16_at(rec, end - 2) != Some(usn) {
            return Err(RecordError::Torn);
        }
        let src = usa_ofs + 2 * i;
        let fix = rec.get(src..src + 2).ok_or(RecordError::Malformed)?;
        let fix = [fix[0], fix[1]];
        rec[end - 2..end].copy_from_slice(&fix);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Header {
    pub seq: u16,
    pub flags: u16,
    pub first_attr: usize,
    pub bytes_in_use: usize,
    /// 0 for a base record; otherwise the base record's file reference.
    pub base: u64,
}

pub(crate) fn header(rec: &[u8]) -> Option<Header> {
    Some(Header {
        seq: u16_at(rec, 0x10)?,
        flags: u16_at(rec, 0x16)?,
        first_attr: u16_at(rec, 0x14)? as usize,
        bytes_in_use: u32_at(rec, 0x18)? as usize,
        base: u64_at(rec, 0x20)?,
    })
}

/// One attribute of a record; `raw` is the whole attribute, header included.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Attr<'a> {
    pub kind: u32,
    pub non_resident: bool,
    pub name_len: u8,
    pub raw: &'a [u8],
}

impl<'a> Attr<'a> {
    pub(crate) fn resident_value(&self) -> Option<&'a [u8]> {
        if self.non_resident {
            return None;
        }
        let len = u32_at(self.raw, 0x10)? as usize;
        let ofs = u16_at(self.raw, 0x14)? as usize;
        self.raw.get(ofs..ofs.checked_add(len)?)
    }

    pub(crate) fn lowest_vcn(&self) -> Option<u64> {
        self.non_resident.then(|| u64_at(self.raw, 0x10)).flatten()
    }

    /// The stream's real size; only meaningful in the extent whose lowest VCN is 0.
    pub(crate) fn data_size(&self) -> Option<u64> {
        self.non_resident.then(|| u64_at(self.raw, 0x30)).flatten()
    }

    pub(crate) fn runlist(&self) -> Option<&'a [u8]> {
        if !self.non_resident {
            return None;
        }
        let ofs = u16_at(self.raw, 0x20)? as usize;
        self.raw.get(ofs..)
    }
}

pub(crate) struct Attrs<'a> {
    rec: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Iterator for Attrs<'a> {
    type Item = Attr<'a>;

    fn next(&mut self) -> Option<Attr<'a>> {
        if self.pos + 16 > self.end {
            return None;
        }
        let kind = u32_at(self.rec, self.pos)?;
        if kind == ATTR_END {
            return None;
        }
        let len = u32_at(self.rec, self.pos + 4)? as usize;
        if len < 16 || self.pos + len > self.end {
            self.pos = self.end;
            return None;
        }
        let raw = &self.rec[self.pos..self.pos + len];
        self.pos += len;
        Some(Attr {
            kind,
            non_resident: raw[8] != 0,
            name_len: raw[9],
            raw,
        })
    }
}

pub(crate) fn attributes<'a>(rec: &'a [u8], h: &Header) -> Attrs<'a> {
    Attrs {
        rec,
        pos: h.first_attr,
        end: h.bytes_in_use.min(rec.len()),
    }
}

/// The parts of a `$FILE_NAME` value this tool needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FileName<'a> {
    pub parent: u64,
    pub namespace: u8,
    /// UTF-16LE bytes.
    pub name: &'a [u8],
}

pub(crate) fn file_name(value: &[u8]) -> Option<FileName<'_>> {
    let len = *value.get(0x40)? as usize;
    Some(FileName {
        parent: u64_at(value, 0)?,
        namespace: *value.get(0x41)?,
        name: value.get(0x42..0x42 + 2 * len)?,
    })
}

/// Last-modified time from a `$STANDARD_INFORMATION` value, as Unix seconds
/// (0 when absent or before 1970).
pub(crate) fn modified_unix_secs(value: &[u8]) -> u32 {
    const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    match u64_at(value, 0x08) {
        Some(ft) if ft > FILETIME_UNIX_EPOCH => {
            u32::try_from((ft - FILETIME_UNIX_EPOCH) / 10_000_000).unwrap_or(u32::MAX)
        }
        _ => 0,
    }
}

/// One `$ATTRIBUTE_LIST` entry: where a piece of an attribute lives.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListEntry {
    pub kind: u32,
    pub name_len: u8,
    pub file_ref: u64,
}

pub(crate) fn attribute_list(value: &[u8]) -> Vec<ListEntry> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let (Some(kind), Some(len)) = (u32_at(value, pos), u16_at(value, pos + 4)) {
        let len = len as usize;
        if len < 0x1A || pos + len > value.len() {
            break;
        }
        out.push(ListEntry {
            kind,
            name_len: value[pos + 6],
            file_ref: u64_at(value, pos + 0x10).unwrap_or(0),
        });
        pos += len;
    }
    out
}

/// A run of clusters; `lcn` is `None` for a sparse run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub vcn: u64,
    pub lcn: Option<u64>,
    pub len: u64,
}

fn read_le(bytes: &[u8], signed: bool) -> u64 {
    let mut v: u64 = 0;
    for (i, b) in bytes.iter().enumerate() {
        v |= (*b as u64) << (8 * i);
    }
    let bits = bytes.len() * 8;
    if signed && bits > 0 && bits < 64 && (v >> (bits - 1)) & 1 == 1 {
        v |= !0u64 << bits;
    }
    v
}

pub(crate) fn decode_runlist(bytes: &[u8], start_vcn: u64) -> Option<Vec<Run>> {
    let mut runs = Vec::new();
    let mut pos = 0;
    let mut lcn: i64 = 0;
    let mut vcn = start_vcn;
    loop {
        let head = *bytes.get(pos)?;
        if head == 0 {
            break;
        }
        let len_size = (head & 0x0F) as usize;
        let ofs_size = (head >> 4) as usize;
        if len_size == 0 || len_size > 8 || ofs_size > 8 {
            return None;
        }
        pos += 1;
        let len = read_le(bytes.get(pos..pos + len_size)?, false);
        pos += len_size;
        let run_lcn = if ofs_size == 0 {
            None
        } else {
            let delta = read_le(bytes.get(pos..pos + ofs_size)?, true) as i64;
            pos += ofs_size;
            lcn = lcn.checked_add(delta)?;
            if lcn < 0 {
                return None;
            }
            Some(lcn as u64)
        };
        runs.push(Run {
            vcn,
            lcn: run_lcn,
            len,
        });
        vcn = vcn.checked_add(len)?;
    }
    Some(runs)
}

#[cfg(test)]
pub(crate) mod testutil {
    pub(crate) fn put16(b: &mut [u8], o: usize, v: u16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    pub(crate) fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    pub(crate) fn put64(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    fn pad8(mut v: Vec<u8>) -> Vec<u8> {
        while !v.len().is_multiple_of(8) {
            v.push(0);
        }
        v
    }

    pub(crate) fn resident(kind: u32, value: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 0x18];
        a.extend_from_slice(value);
        let mut a = pad8(a);
        let len = a.len() as u32;
        put32(&mut a, 0, kind);
        put32(&mut a, 4, len);
        put16(&mut a, 0x0A, 0x18);
        put32(&mut a, 0x10, value.len() as u32);
        put16(&mut a, 0x14, 0x18);
        a
    }

    pub(crate) fn file_name_value(parent: u64, namespace: u8, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut v = vec![0u8; 0x42];
        put64(&mut v, 0, parent);
        v[0x40] = units.len() as u8;
        v[0x41] = namespace;
        for u in units {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    pub(crate) fn non_resident(kind: u32, lowest_vcn: u64, data_size: u64, runs: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 0x40];
        a.extend_from_slice(runs);
        let mut a = pad8(a);
        let len = a.len() as u32;
        put32(&mut a, 0, kind);
        put32(&mut a, 4, len);
        a[8] = 1;
        put16(&mut a, 0x0A, 0x40);
        put64(&mut a, 0x10, lowest_vcn);
        put16(&mut a, 0x20, 0x40);
        put64(&mut a, 0x30, data_size);
        a
    }

    /// A 1 KiB FILE record holding `attrs`, protected the way NTFS writes it.
    pub(crate) fn record(seq: u16, flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        put16(&mut r, 4, 0x30);
        put16(&mut r, 6, 3);
        put16(&mut r, 0x10, seq);
        put16(&mut r, 0x14, 0x38);
        put16(&mut r, 0x16, flags);
        put64(&mut r, 0x20, base);
        let mut off = 0x38;
        for a in attrs {
            r[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        put32(&mut r, off, 0xFFFF_FFFF);
        off += 8;
        put32(&mut r, 0x18, off as u32);
        put32(&mut r, 0x1C, 1024);
        // Real bytes at the sector ends, which the fixup must bring back
        // (only where no attribute lies).
        if off <= 510 {
            r[510] = 0xAB;
            r[511] = 0xCD;
        }
        r[1022] = 0x12;
        r[1023] = 0x34;
        put16(&mut r, 0x30, 0x0042);
        for i in 1..3 {
            let at = i * 512 - 2;
            let orig = [r[at], r[at + 1]];
            r[0x30 + 2 * i..0x30 + 2 * i + 2].copy_from_slice(&orig);
            put16(&mut r, at, 0x0042);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn runlist_with_sparse_and_backwards_runs() {
        let bytes = [0x11, 0x30, 0x20, 0x01, 0x60, 0x11, 0x10, 0xE0, 0x00];
        let runs = decode_runlist(&bytes, 0).unwrap();
        assert_eq!(
            runs,
            vec![
                Run {
                    vcn: 0,
                    lcn: Some(0x20),
                    len: 0x30
                },
                Run {
                    vcn: 0x30,
                    lcn: None,
                    len: 0x60
                },
                Run {
                    vcn: 0x90,
                    lcn: Some(0),
                    len: 0x10
                },
            ]
        );
    }

    #[test]
    fn runlist_with_wide_fields() {
        // 3-byte length, 4-byte offset.
        let bytes = [0x43, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x40, 0x00];
        let runs = decode_runlist(&bytes, 7).unwrap();
        assert_eq!(
            runs,
            vec![Run {
                vcn: 7,
                lcn: Some(0x4000_0000),
                len: 0x01_0000
            }]
        );
    }

    #[test]
    fn runlist_rejects_garbage() {
        assert!(decode_runlist(&[0x11, 0x30], 0).is_none());
        assert!(decode_runlist(&[0x11, 0x30, 0xF0, 0x00], 0).is_none()); // LCN < 0
    }

    #[test]
    fn record_round_trip() {
        let fname = file_name_value((3u64 << 48) | 5, 1, "大文件.bin");
        let mut r = record(
            9,
            FLAG_IN_USE,
            0,
            &[
                resident(ATTR_FILE_NAME, &fname),
                non_resident(ATTR_DATA, 0, 123_456, &[0x21, 0x1F, 0x00, 0x10, 0x00]),
            ],
        );
        apply_fixup(&mut r).unwrap();
        assert_eq!(&r[510..512], &[0xAB, 0xCD]);
        assert_eq!(&r[1022..1024], &[0x12, 0x34]);
        let h = header(&r).unwrap();
        assert_eq!((h.seq, h.flags, h.base), (9, FLAG_IN_USE, 0));
        let attrs: Vec<_> = attributes(&r, &h).collect();
        assert_eq!(attrs.len(), 2);
        let fname = file_name(attrs[0].resident_value().unwrap()).unwrap();
        assert_eq!(ref_record(fname.parent), 5);
        assert_eq!(ref_seq(fname.parent), 3);
        assert_eq!(fname.namespace, 1);
        let units: Vec<u16> = fname
            .name
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "大文件.bin");
        assert_eq!(attrs[1].kind, ATTR_DATA);
        assert_eq!(attrs[1].lowest_vcn(), Some(0));
        assert_eq!(attrs[1].data_size(), Some(123_456));
        let runs = decode_runlist(attrs[1].runlist().unwrap(), 0).unwrap();
        assert_eq!(
            runs,
            vec![Run {
                vcn: 0,
                lcn: Some(0x1000),
                len: 0x1F
            }]
        );
    }

    #[test]
    fn torn_and_empty_records_are_refused() {
        let mut r = record(1, FLAG_IN_USE, 0, &[]);
        r[1023] ^= 0xFF;
        assert_eq!(apply_fixup(&mut r), Err(RecordError::Torn));
        let mut zero = vec![0u8; 1024];
        assert_eq!(apply_fixup(&mut zero), Err(RecordError::NotFile));
    }

    #[test]
    fn modified_time_from_standard_information() {
        let mut v = vec![0u8; 0x30];
        // 2026-12-12 00:00:00 UTC = 1_797_033_600 Unix seconds.
        put64(
            &mut v,
            0x08,
            116_444_736_000_000_000 + 1_797_033_600 * 10_000_000,
        );
        assert_eq!(modified_unix_secs(&v), 1_797_033_600);
        assert_eq!(modified_unix_secs(&[0u8; 0x30]), 0);
        assert_eq!(modified_unix_secs(&[0u8; 4]), 0);
    }

    #[test]
    fn attribute_list_entries() {
        let mut v = vec![0u8; 0x20 * 2];
        for (i, (kind, vcn, rec)) in [(ATTR_DATA, 0u64, 40u64), (ATTR_DATA, 500, 41)]
            .into_iter()
            .enumerate()
        {
            let o = i * 0x20;
            put32(&mut v, o, kind);
            put16(&mut v, o + 4, 0x20);
            put64(&mut v, o + 8, vcn);
            put64(&mut v, o + 0x10, rec);
        }
        let list = attribute_list(&v);
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[1].kind, ref_record(list[1].file_ref)),
            (ATTR_DATA, 41)
        );
    }
}
