//! A volume index written to a file. Reading a volume needs administrator
//! rights; building a scan from what was read does not. So the desktop app's
//! elevated helper only reads volumes and writes these files, and the app,
//! with ordinary rights, builds its snapshots from them (see
//! `scanner::VolumeIndex`).
//!
//! Layout, all little-endian:
//!
//! ```text
//! "DDINDEX\0"  format: u32  created_at_ms: i64  read_ms: u64
//! volume: u32 length + UTF-8   records: u64  torn: u64  names: u64  arena: u64
//! flags[records]: u8   seq[records]: u16   size[records]: u64
//! modified[records]: u32   names[names]: (owner u32, parent u32,
//! parent_seq u16, len u16, start u32)   arena: UTF-8 bytes
//! ```
//!
//! Everything read back is checked (counts, name bounds, UTF-8), because the
//! file sits on disk between two programs.
#![cfg_attr(not(windows), allow(dead_code))]

use std::io::{self, BufReader, BufWriter, Read, Write};

use super::tree::{NameRef, Records};

const MAGIC: &[u8; 8] = b"DDINDEX\0";
/// Bumped whenever the layout changes; a reader refuses other formats.
pub(crate) const FORMAT: u32 = 1;

/// Records and names a file may hold: far above any real volume, low enough
/// that a damaged count cannot make the reader allocate without bound.
const MAX_RECORDS: u64 = 1 << 32;
const MAX_ARENA: u64 = u32::MAX as u64;

/// What the file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    /// The volume's device path (`\\?\Volume{…}`).
    pub volume: String,
    pub created_at_ms: i64,
    /// How long reading the volume took.
    pub read_ms: u64,
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("volume index file: {msg}"),
    )
}

pub(crate) fn write(records: &Records, header: &Header, out: impl Write) -> io::Result<()> {
    let mut w = BufWriter::with_capacity(1 << 20, out);
    w.write_all(MAGIC)?;
    w.write_all(&FORMAT.to_le_bytes())?;
    w.write_all(&header.created_at_ms.to_le_bytes())?;
    w.write_all(&header.read_ms.to_le_bytes())?;
    let volume = header.volume.as_bytes();
    w.write_all(&(volume.len() as u32).to_le_bytes())?;
    w.write_all(volume)?;
    let n = records.len() as u64;
    w.write_all(&n.to_le_bytes())?;
    w.write_all(&records.torn.to_le_bytes())?;
    w.write_all(&(records.names.len() as u64).to_le_bytes())?;
    w.write_all(&(records.arena.len() as u64).to_le_bytes())?;
    w.write_all(&records.flags)?;
    for v in &records.seq {
        w.write_all(&v.to_le_bytes())?;
    }
    for v in &records.size {
        w.write_all(&v.to_le_bytes())?;
    }
    for v in &records.modified {
        w.write_all(&v.to_le_bytes())?;
    }
    for nm in &records.names {
        w.write_all(&nm.owner.to_le_bytes())?;
        w.write_all(&nm.parent.to_le_bytes())?;
        w.write_all(&nm.parent_seq.to_le_bytes())?;
        w.write_all(&nm.len.to_le_bytes())?;
        w.write_all(&nm.start.to_le_bytes())?;
    }
    w.write_all(records.arena.as_bytes())?;
    w.flush()
}

fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// `count` items of `N` bytes each, as one buffer.
fn take_many<const N: usize>(r: &mut impl Read, count: usize) -> io::Result<Vec<u8>> {
    let len = count
        .checked_mul(N)
        .ok_or_else(|| invalid("a count is too large"))?;
    let mut b = vec![0u8; len];
    r.read_exact(&mut b)?;
    Ok(b)
}

pub(crate) fn read(input: impl Read) -> io::Result<(Records, Header)> {
    let mut r = BufReader::with_capacity(1 << 20, input);
    if &take::<8>(&mut r)? != MAGIC {
        return Err(invalid("not a DiskDrift volume index"));
    }
    let format = u32::from_le_bytes(take(&mut r)?);
    if format != FORMAT {
        return Err(invalid(&format!(
            "format {format}, this version reads {FORMAT}"
        )));
    }
    let created_at_ms = i64::from_le_bytes(take(&mut r)?);
    let read_ms = u64::from_le_bytes(take(&mut r)?);
    let volume_len = u32::from_le_bytes(take(&mut r)?) as usize;
    if volume_len > 1024 {
        return Err(invalid("the volume name is too long"));
    }
    let mut volume = vec![0u8; volume_len];
    r.read_exact(&mut volume)?;
    let volume = String::from_utf8(volume).map_err(|_| invalid("the volume name is not UTF-8"))?;

    let n = u64::from_le_bytes(take(&mut r)?);
    let torn = u64::from_le_bytes(take(&mut r)?);
    let names_len = u64::from_le_bytes(take(&mut r)?);
    let arena_len = u64::from_le_bytes(take(&mut r)?);
    if n > MAX_RECORDS || names_len > MAX_RECORDS || arena_len > MAX_ARENA {
        return Err(invalid("a count is out of range"));
    }
    let (n, names_len, arena_len) = (n as usize, names_len as usize, arena_len as usize);

    let mut records = Records {
        torn,
        ..Records::default()
    };
    let mut flags = vec![0u8; n];
    r.read_exact(&mut flags)?;
    records.flags = flags;
    let bytes = take_many::<2>(&mut r, n)?;
    let (seq, _) = bytes.as_chunks::<2>();
    records.seq = seq.iter().map(|c| u16::from_le_bytes(*c)).collect();
    let bytes = take_many::<8>(&mut r, n)?;
    let (size, _) = bytes.as_chunks::<8>();
    records.size = size.iter().map(|c| u64::from_le_bytes(*c)).collect();
    let bytes = take_many::<4>(&mut r, n)?;
    let (modified, _) = bytes.as_chunks::<4>();
    records.modified = modified.iter().map(|c| u32::from_le_bytes(*c)).collect();

    let bytes = take_many::<16>(&mut r, names_len)?;
    let (entries, _) = bytes.as_chunks::<16>();
    let mut names = Vec::with_capacity(names_len);
    for e in entries {
        let u32_at = |o: usize| u32::from_le_bytes([e[o], e[o + 1], e[o + 2], e[o + 3]]);
        let u16_at = |o: usize| u16::from_le_bytes([e[o], e[o + 1]]);
        names.push(NameRef {
            owner: u32_at(0),
            parent: u32_at(4),
            parent_seq: u16_at(8),
            len: u16_at(10),
            start: u32_at(12),
        });
    }
    let mut arena = vec![0u8; arena_len];
    r.read_exact(&mut arena)?;
    let arena = String::from_utf8(arena).map_err(|_| invalid("names are not UTF-8"))?;
    for nm in &names {
        let start = nm.start as usize;
        let end = start + nm.len as usize;
        if nm.owner as usize >= n
            || end > arena.len()
            || !arena.is_char_boundary(start)
            || !arena.is_char_boundary(end)
        {
            return Err(invalid("a name points outside the file"));
        }
    }
    records.names = names;
    records.arena = arena;
    let mut rest = [0u8; 1];
    if r.read(&mut rest)? != 0 {
        return Err(invalid("trailing bytes"));
    }
    Ok((
        records,
        Header {
            volume,
            created_at_ms,
            read_ms,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tree::{F_DIR, F_IN_USE};
    use super::*;

    fn sample() -> (Records, Header) {
        let mut r = Records::new(8);
        r.flags[5] = F_IN_USE | F_DIR;
        r.seq[5] = 5;
        r.flags[6] = F_IN_USE;
        r.seq[6] = 2;
        r.size[6] = 1 << 40;
        r.modified[6] = 1_797_033_600;
        r.torn = 3;
        for (owner, parent, s) in [(5u32, 5u32, "."), (6, 5, "大文件 ünï.bin")] {
            let start = r.arena.len() as u32;
            r.arena.push_str(s);
            r.names.push(NameRef {
                owner,
                parent,
                parent_seq: 5,
                len: s.len() as u16,
                start,
            });
        }
        let h = Header {
            volume: r"\\?\Volume{0a1b2c3d-0000-0000-0000-100000000000}".into(),
            created_at_ms: 1_797_033_600_123,
            read_ms: 4_321,
        };
        (r, h)
    }

    fn bytes() -> Vec<u8> {
        let (r, h) = sample();
        let mut out = Vec::new();
        write(&r, &h, &mut out).unwrap();
        out
    }

    #[test]
    fn round_trip() {
        let (r, h) = sample();
        let (back, header) = read(bytes().as_slice()).unwrap();
        assert_eq!(header, h);
        assert_eq!(back.flags, r.flags);
        assert_eq!(back.seq, r.seq);
        assert_eq!(back.size, r.size);
        assert_eq!(back.modified, r.modified);
        assert_eq!(back.torn, 3);
        assert_eq!(back.names.len(), 2);
        assert_eq!(back.name(&back.names[1]), "大文件 ünï.bin");
    }

    #[test]
    fn damage_is_refused() {
        let good = bytes();
        let mut wrong_magic = good.clone();
        wrong_magic[0] = b'X';
        assert!(read(wrong_magic.as_slice()).is_err());

        let mut other_format = good.clone();
        other_format[8] = 2;
        let err = read(other_format.as_slice()).unwrap_err();
        assert!(err.to_string().contains("format 2"), "{err}");

        assert!(read(&good[..good.len() - 1]).is_err(), "truncated");
        let mut longer = good.clone();
        longer.push(0);
        assert!(read(longer.as_slice()).is_err(), "trailing bytes");

        // A name pointing past the arena.
        let (mut r, h) = sample();
        r.names[1].len = 200;
        let mut out = Vec::new();
        write(&r, &h, &mut out).unwrap();
        assert!(read(out.as_slice()).is_err());

        // A name splitting a character.
        let (mut r, h) = sample();
        r.names[1].len = 1;
        let mut out = Vec::new();
        write(&r, &h, &mut out).unwrap();
        assert!(read(out.as_slice()).is_err());
    }
}
