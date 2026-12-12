//! Storage-side record shapes.
//!
//! SQLite stores `INTEGER` as `i64`; filesystem sizes are `u64`. Conversion is
//! explicit and total (saturating at `i64` bounds — physically unreachable for
//! real filesystems, but never a crash / silent wrap).

use rusqlite::Row;

/// `u64` → SQLite `i64`, saturating at `i64::MAX` (8 EiB).
pub fn u64_to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// SQLite `i64` → `u64`, clamping negative (should never happen for sizes).
pub fn i64_to_u64(v: i64) -> u64 {
    v.max(0) as u64
}

/// A row from the `snapshots` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRecord {
    pub id: i64,
    /// Unix epoch milliseconds (UTC).
    pub created_at_ms: i64,
    /// The normalized (canonical) scan root, lossy UTF-8.
    pub root_path: String,
    /// Stored in i64; use the `*_u64` getters for the original u64 values.
    pub total_size: i64,
    pub file_count: i64,
    pub dir_count: i64,
    pub scan_duration_ms: i64,
    pub skipped_count: i64,
    /// "apparent" in Milestone 1 ("allocated" reserved).
    pub size_kind: String,
    /// How the tree was read: "walk" or "index" (schema v5; older snapshots
    /// read as "walk"). See [`crate::scanner::ScanMethod`].
    pub scan_method: String,
}

/// Column order is shared by every SELECT in `database.rs` — keep in sync!
pub fn snapshot_column_list() -> &'static str {
    "id, created_at, root_path, total_size, file_count, dir_count, \
     scan_duration_ms, skipped_count, size_kind, COALESCE(scan_method, 'walk')"
}

impl SnapshotRecord {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            created_at_ms: row.get(1)?,
            root_path: row.get(2)?,
            total_size: row.get(3)?,
            file_count: row.get(4)?,
            dir_count: row.get(5)?,
            scan_duration_ms: row.get(6)?,
            skipped_count: row.get(7)?,
            size_kind: row.get(8)?,
            scan_method: row.get(9)?,
        })
    }

    pub fn total_size_u64(&self) -> u64 {
        i64_to_u64(self.total_size)
    }
    pub fn file_count_u64(&self) -> u64 {
        i64_to_u64(self.file_count)
    }
    pub fn dir_count_u64(&self) -> u64 {
        i64_to_u64(self.dir_count)
    }
    pub fn scan_duration_ms_u64(&self) -> u64 {
        i64_to_u64(self.scan_duration_ms)
    }
    pub fn skipped_count_u64(&self) -> u64 {
        i64_to_u64(self.skipped_count)
    }
}

/// One `entries` row to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryToWrite {
    pub path: String,
    pub size: u64,
    pub file_count: u64,
    pub dir_count: u64,
}

/// One `entries` row read back (sizes restored to `u64`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRecord {
    pub path: String,
    /// Directory-level aggregate on disk (`size`, `file_count`, `dir_count`).
    pub size: u64,
    pub file_count: u64,
    pub dir_count: u64,
}

impl EntryRecord {
    pub fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let path: String = row.get(0)?;
        let size: i64 = row.get(1)?;
        let file_count: i64 = row.get(2)?;
        let dir_count: i64 = row.get(3)?;
        Ok(Self {
            path,
            size: i64_to_u64(size),
            file_count: i64_to_u64(file_count),
            dir_count: i64_to_u64(dir_count),
        })
    }
}

/// Size and free space of the volume that holds a snapshot's root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeSpace {
    pub total: u64,
    pub free: u64,
}

/// One of the largest files of a snapshot, to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeFileToWrite {
    /// The containing directory, in the same spelling as its `entries` row.
    pub dir: String,
    /// The file's own name.
    pub name: String,
    pub size: u64,
    /// Unix epoch milliseconds (UTC), when the file system reported it.
    pub modified_at_ms: Option<i64>,
}

/// One of the largest files of a snapshot, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeFileRecord {
    pub dir: String,
    pub name: String,
    pub size: u64,
    pub modified_at_ms: Option<i64>,
}

/// The volume of a root as one snapshot found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumePoint {
    pub snapshot_id: i64,
    pub created_at_ms: i64,
    pub space: VolumeSpace,
}

/// What a snapshot records besides its directory entries (schema v4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotExtras {
    pub volume: Option<VolumeSpace>,
    pub large_files: Vec<LargeFileToWrite>,
    /// "walk" or "index" (schema v5); `None` is stored as unknown and read
    /// back as "walk".
    pub scan_method: Option<String>,
}

/// Full payload for `Storage::save_snapshot`.
#[derive(Debug, Clone)]
pub struct NewSnapshot {
    pub created_at_ms: i64,
    pub root_path: String,
    pub total_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub scan_duration_ms: u64,
    pub skipped_count: u64,
    pub entries: Vec<EntryToWrite>,
}
