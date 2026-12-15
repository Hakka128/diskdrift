//! Bounded, read-only NTFS USN input. Only identities leave the reader.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_lengths_versions_and_boundaries() {
        let mut record = [0u8; 64];
        record[0..4].copy_from_slice(&64u32.to_le_bytes());
        record[4] = 2;
        record[8] = 18;
        record[16] = 31;
        record[24] = 40;
        record[40..44].copy_from_slice(&0x8000_0001u32.to_le_bytes());
        record[56] = 2;
        record[58] = 60;
        assert_eq!(decode(&record, 40, 41).unwrap()[0].parent, 31);
        assert!(decode(&record, 41, 42).is_err());
        assert!(decode(&record[..60], 40, 41).is_err());
        record[4] = 3;
        assert!(decode(&record, 40, 41).is_err());
        record[4] = 2;
        record[0] = 0;
        assert!(decode(&record, 40, 41).is_err());
    }
    #[test]
    fn v2_reason_is_independent_of_timestamp_and_source_info() {
        // Serialize the Windows SDK USN_RECORD_V2 fields in declaration order.
        // Deliberately set conflicting flags in the neighboring fields.
        for (i, reason) in [0x8000_0001u32, 0x1000, 0x2000, 0x10000, 0x100000, 0]
            .into_iter()
            .enumerate()
        {
            let mut record = Vec::new();
            record.extend(64u32.to_le_bytes());
            record.extend(2u16.to_le_bytes());
            record.extend(0u16.to_le_bytes());
            record.extend(78u64.to_le_bytes());
            record.extend(56u64.to_le_bytes());
            record.extend((42 + i as i64).to_le_bytes());
            record.extend((0x01da_1234_0000_0000u64 | u64::from(!reason)).to_le_bytes());
            record.extend(reason.to_le_bytes());
            record.extend(0x8000_4000u32.to_le_bytes()); // SourceInfo
            record.extend(987u32.to_le_bytes()); // SecurityId
            record.extend(0x420u32.to_le_bytes()); // FileAttributes
            record.extend(2u16.to_le_bytes());
            record.extend(60u16.to_le_bytes());
            record.extend([b'x', 0, 0, 0]);
            let changes = decode(&record, 42, 48).unwrap();
            let event = &changes[0];
            assert_eq!(
                (event.file, event.parent, event.attributes),
                (78, 56, 0x420)
            );
            assert_eq!(event.reason, reason);
        }
    }
    #[test]
    fn validates_epoch() {
        let info = Journal {
            id: 1,
            first: 100,
            lowest: 101,
            next: 150,
        };
        assert!(!info.covers(1, 100));
        assert!(!info.covers(2, 101));
        assert!(!info.covers(1, 151));
        assert!(info.covers(1, 101));
    }
}

use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub file: u64,
    pub parent: u64,
    pub reason: u32,
    pub attributes: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Batch {
    pub volume: String,
    pub journal: u64,
    pub start: i64,
    pub next: i64,
    pub changes: Vec<Change>,
}
#[derive(Clone, Debug)]
pub struct Baseline {
    pub snapshot: i64,
    pub volume: String,
    pub journal: u64,
    pub cursor: i64,
    pub root_ref: u64,
}

#[cfg(any(windows, test))]
struct Journal {
    id: u64,
    first: i64,
    lowest: i64,
    next: i64,
}
#[cfg(any(windows, test))]
impl Journal {
    fn covers(&self, id: u64, from: i64) -> bool {
        self.id == id && from >= self.first.max(self.lowest).max(0) && from <= self.next
    }
}
#[cfg(any(windows, test))]
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or discontinuous NTFS journal",
    )
}
#[cfg(any(windows, test))]
fn field<const N: usize>(data: &[u8], offset: usize) -> io::Result<[u8; N]> {
    data.get(offset..offset + N)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(invalid)
}
#[cfg(any(windows, test))]
fn decode(mut data: &[u8], mut lower: i64, upper: i64) -> io::Result<Vec<Change>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let length = u32::from_le_bytes(field(data, 0)?) as usize;
        if length < 60
            || !length.is_multiple_of(8)
            || length > data.len()
            || u16::from_le_bytes(field(data, 4)?) != 2
        {
            return Err(invalid());
        }
        let name = u16::from_le_bytes(field(data, 58)?) as usize;
        let bytes = u16::from_le_bytes(field(data, 56)?) as usize;
        if name < 60 || !(bytes | name).is_multiple_of(2) || name + bytes > length {
            return Err(invalid());
        }
        let usn = i64::from_le_bytes(field(data, 24)?);
        if usn < lower || usn >= upper {
            return Err(invalid());
        }
        lower = usn + 1;
        out.push(Change {
            file: u64::from_le_bytes(field(data, 8)?),
            parent: u64::from_le_bytes(field(data, 16)?),
            // USN_RECORD_V2 (winioctl.h): USN at 24, LARGE_INTEGER
            // TimeStamp at 32, DWORD Reason at 40, SourceInfo at 44.
            reason: u32::from_le_bytes(field(data, 40)?),
            attributes: u32::from_le_bytes(field(data, 52)?),
        });
        data = &data[length..];
    }
    Ok(out)
}

/// Read an existing journal only. On a full read capture the *starting*
/// watermark so changes racing the MFT are replayed by the next request.
#[cfg(windows)]
pub fn read(root: &Path, since: Option<(u64, i64)>) -> io::Result<Batch> {
    use super::ntfs::volume::control;
    use std::fs::File;
    let volume = super::volume_of(root)?;
    let handle = File::open(&volume)?;
    let query = || -> io::Result<Journal> {
        let mut bytes = [0u8; 128];
        let n = control(&handle, 0x900f4, &[], &mut bytes)?;
        let b = &bytes[..n];
        Ok(Journal {
            id: u64::from_le_bytes(field(b, 0)?),
            first: i64::from_le_bytes(field(b, 8)?),
            next: i64::from_le_bytes(field(b, 16)?),
            lowest: i64::from_le_bytes(field(b, 24)?),
        })
    };
    let j = query()?;
    let (id, start) = since.unwrap_or((j.id, j.next));
    if !j.covers(id, start) || j.next - start > 64 << 20 {
        return Err(invalid());
    }
    let mut result = Batch {
        volume,
        journal: id,
        start,
        next: j.next,
        changes: vec![],
    };
    let mut cursor = start;
    let mut buf = vec![0u8; 128 * 1024];
    while cursor < j.next {
        let mut input = [0u8; 40];
        input[0..8].copy_from_slice(&cursor.to_le_bytes());
        input[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        input[32..40].copy_from_slice(&id.to_le_bytes());
        let n = control(&handle, 0x900bb, &input, &mut buf)?;
        let next = i64::from_le_bytes(field(&buf[..n], 0)?);
        if next <= cursor {
            return Err(invalid());
        }
        let changes = decode(&buf[8..n], cursor, next)?;
        if result.changes.len() + changes.len() > 65536 {
            return Err(invalid());
        }
        result.changes.extend(changes);
        cursor = next;
    }
    let after = query()?;
    if !after.covers(id, start) || after.next < cursor {
        return Err(invalid());
    }
    result.next = cursor;
    Ok(result)
}

#[cfg(not(windows))]
pub fn read(_: &Path, _: Option<(u64, i64)>) -> io::Result<Batch> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
pub fn reference(path: &Path) -> io::Result<u64> {
    super::ntfs::volume::file_reference(path)
}
#[cfg(not(windows))]
pub fn reference(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}
