//! Bounded, read-only NTFS USN input. Only identities and times leave the
//! reader.
//!
//! NTFS logs each kind of change once per opening of a file: a program that
//! keeps a file open and goes on writing leaves one record, and the next
//! only when the file is closed. So a checkpoint also keeps the files that
//! were changed and not closed yet (see [`OpenFile`]).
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
        // 2026-12-15 00:00:00 UTC as a FILETIME.
        record[32..40].copy_from_slice(&134_417_664_000_000_000i64.to_le_bytes());
        assert_eq!(
            decode(&record, 40, 41).unwrap()[0].time_ms,
            1_797_292_800_000
        );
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
    fn a_file_stays_listed_until_its_closing_record() {
        let change = |file, parent, reason, attributes| Change {
            file,
            parent,
            reason,
            attributes,
            usn: 6,
            time_ms: 7,
        };
        let mut open = HashMap::new();
        follow(
            &mut open,
            &[
                change(1, 10, 0x2, 0x20),         // extended, not closed
                change(2, 10, 0x2, 0x20),         // extended ...
                change(2, 10, 0x8000_0002, 0x20), // ... and closed
                change(3, 10, 0x100, 0x10),       // a folder
                change(4, 10, 0x2, 0x20),
                change(4, 11, 0x2002, 0x20), // moved while open
            ],
        );
        let mut left: Vec<_> = open.values().map(|f| (f.file, f.parent)).collect();
        left.sort_unstable();
        assert_eq!(left, [(1, 10), (4, 11)]);
        // Opened again after closing: a new record lists it again.
        follow(&mut open, &[change(1, 10, 0x8000_0002, 0x20)]);
        assert!(!open.contains_key(&1));
        follow(&mut open, &[change(1, 10, 0x1, 0x20)]);
        assert!(open.contains_key(&1));
    }
    #[test]
    fn a_search_settles_what_it_could_see() {
        let file = |file, usn| OpenFile {
            file,
            parent: 10,
            usn,
            time_ms: 7,
        };
        let mut open: HashMap<_, _> = [file(1, 99), file(2, 100), file(3, 150)]
            .map(|f| (f.file, f))
            .into();
        let found = OpenList {
            from: 100,
            files: vec![file(3, 170), file(4, 160)],
        };
        take_over(&mut open, &found);
        let mut left: Vec<_> = open.values().map(|f| (f.file, f.usn)).collect();
        left.sort_unstable();
        // 1: its record is gone, so nobody knows. 2: seen, so closed since.
        assert_eq!(left, [(1, 99), (3, 170), (4, 160)]);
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
use std::{collections::HashMap, io, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub file: u64,
    pub parent: u64,
    pub reason: u32,
    pub attributes: u32,
    /// Its position in the journal.
    pub usn: i64,
    /// When it was logged, Unix epoch milliseconds (UTC).
    pub time_ms: i64,
}

const REASON_CLOSE: u32 = 0x8000_0000;
const ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// A file changed by a program that had not closed it at its last record.
/// It may go on changing without another record until it is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFile {
    pub file: u64,
    pub parent: u64,
    /// Position and time of that last record.
    pub usn: i64,
    pub time_ms: i64,
}

/// Every file open at a mark, as far as the journal goes back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenList {
    /// Where the search started: a record from before may tell of more.
    pub from: i64,
    pub files: Vec<OpenFile>,
}

/// Take over what a search of the journal found. Files known from before
/// stay listed only if their record was already gone from it: any other has
/// been closed since, or is in the list.
pub(crate) fn take_over(open: &mut HashMap<u64, OpenFile>, found: &OpenList) {
    open.retain(|_, f| f.usn < found.from);
    open.extend(found.files.iter().map(|f| (f.file, *f)));
}

/// Bring the list of open files up to date with later changes.
pub(crate) fn follow(open: &mut HashMap<u64, OpenFile>, changes: &[Change]) {
    for c in changes {
        if c.attributes & ATTRIBUTE_DIRECTORY != 0 {
            continue;
        }
        if c.reason & REASON_CLOSE != 0 {
            open.remove(&c.file);
        } else {
            let file = OpenFile {
                file: c.file,
                parent: c.parent,
                usn: c.usn,
                time_ms: c.time_ms,
            };
            open.insert(c.file, file);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Batch {
    pub volume: String,
    pub journal: u64,
    pub start: i64,
    pub next: i64,
    pub changes: Vec<Change>,
    /// With the mark for a full read: the files open at `start`. `None` with
    /// a replay, which continues the list its checkpoint keeps.
    pub open: Option<OpenList>,
}
#[derive(Clone, Debug)]
pub struct Baseline {
    pub snapshot: i64,
    pub volume: String,
    pub journal: u64,
    pub cursor: i64,
    pub root_ref: u64,
    /// When the whole volume index was last read for this root.
    pub full_at_ms: i64,
}

/// More changes or open files than this ask for a full read.
#[cfg(windows)]
const MAX_LISTED: usize = 65_536;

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
/// A FILETIME (100 ns steps since 1601) as Unix epoch milliseconds.
#[cfg(any(windows, test))]
fn unix_ms(filetime: i64) -> i64 {
    filetime / 10_000 - 11_644_473_600_000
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
            usn,
            time_ms: unix_ms(i64::from_le_bytes(field(data, 32)?)),
        });
        data = &data[length..];
    }
    Ok(out)
}

/// More than this is not searched for open files. Windows' own journals
/// hold 32 MiB; some programs set up bigger ones.
#[cfg(windows)]
const MAX_SEARCH: i64 = 1 << 30;

/// Read an existing journal only. On a full read (`since` is `None`) capture
/// the *starting* watermark so changes racing the MFT are replayed by the
/// next request, and search what the journal still holds for open files.
#[cfg(windows)]
pub fn read(root: &Path, since: Option<(u64, i64)>) -> io::Result<Batch> {
    const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;
    let mut attempts = 0;
    loop {
        match read_once(root, since) {
            // Windows dropped the oldest records while they were searched.
            Err(e)
                if since.is_none()
                    && e.raw_os_error() == Some(ERROR_JOURNAL_ENTRY_DELETED)
                    && attempts < 3 =>
            {
                attempts += 1;
            }
            result => return result,
        }
    }
}

#[cfg(windows)]
fn read_once(root: &Path, since: Option<(u64, i64)>) -> io::Result<Batch> {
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
    let (id, start) = since.unwrap_or((j.id, j.first.max(j.lowest).max(0)));
    let limit = if since.is_some() {
        64 << 20
    } else {
        MAX_SEARCH
    };
    if !j.covers(id, start) || j.next - start > limit {
        return Err(invalid());
    }
    let mut open = HashMap::new();
    let mut result = Batch {
        volume,
        journal: id,
        start,
        next: j.next,
        changes: vec![],
        open: None,
    };
    let mut cursor = start;
    let mut buf = vec![0u8; if since.is_some() { 128 << 10 } else { 1 << 20 }];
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
        if since.is_none() {
            follow(&mut open, &changes);
        } else {
            if result.changes.len() + changes.len() > MAX_LISTED {
                return Err(invalid());
            }
            result.changes.extend(changes);
        }
        cursor = next;
    }
    if since.is_none() {
        if open.len() > MAX_LISTED {
            return Err(invalid());
        }
        result.start = cursor;
        result.open = Some(OpenList {
            from: start,
            files: open.into_values().collect(),
        });
    }
    result.next = cursor;
    let after = query()?;
    if !after.covers(id, result.start) || after.next < cursor {
        return Err(invalid());
    }
    Ok(result)
}

#[cfg(not(windows))]
pub fn read(_: &Path, _: Option<(u64, i64)>) -> io::Result<Batch> {
    Err(io::ErrorKind::Unsupported.into())
}

/// When this Windows session started: whatever was open before is closed,
/// even if a crash kept that out of the journal.
#[cfg(windows)]
pub(crate) fn booted_ms(now_ms: i64) -> i64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount64() -> u64;
    }
    // SAFETY: takes nothing and cannot fail.
    now_ms.saturating_sub(unsafe { GetTickCount64() } as i64)
}
#[cfg(not(windows))]
pub(crate) fn booted_ms(_now_ms: i64) -> i64 {
    0
}

/// What a file really holds now. A directory listing repeats the size the
/// file had when it was last closed, so a file still open is asked itself.
#[cfg(windows)]
pub(crate) fn current_metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    use std::os::windows::fs::OpenOptionsExt;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    // No access asked for: this neither reads the file nor gets in the way
    // of the program using it.
    std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)?
        .metadata()
}
#[cfg(not(windows))]
pub(crate) fn current_metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
}

#[cfg(windows)]
pub fn reference(path: &Path) -> io::Result<u64> {
    super::ntfs::volume::file_reference(path)
}
#[cfg(not(windows))]
pub fn reference(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}
