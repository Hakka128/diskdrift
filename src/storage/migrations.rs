//! Schema migrations, tracked with `PRAGMA user_version`.
//!
//! Each migration is a plain SQL script applied inside its own transaction and
//! advances `user_version` by one. `init` and every open run this, so a stale
//! database is upgraded transparently and an absent one is created empty.

use rusqlite::{Connection, TransactionBehavior};

use crate::error::{DiskDriftError, Result};

/// Migrations, indexed by version-1. Never edit a released script — append a
/// new one instead.
const MIGRATIONS: &[&str] = &[
    // v1 — initial schema (see DESIGN.md §5 for rationale of the two extra
    // columns vs. the suggested schema: `skipped_count` is required by
    // `diskdrift status`, `size_kind` reserves the allocated-size dimension).
    "\
    CREATE TABLE snapshots (\
        id INTEGER PRIMARY KEY,\
        created_at INTEGER NOT NULL,\
        root_path TEXT NOT NULL,\
        total_size INTEGER NOT NULL,\
        file_count INTEGER NOT NULL,\
        dir_count INTEGER NOT NULL,\
        scan_duration_ms INTEGER NOT NULL,\
        skipped_count INTEGER NOT NULL DEFAULT 0,\
        size_kind TEXT NOT NULL DEFAULT 'apparent'\
    );\
    CREATE TABLE entries (\
        snapshot_id INTEGER NOT NULL,\
        path TEXT NOT NULL,\
        size INTEGER NOT NULL,\
        file_count INTEGER NOT NULL,\
        dir_count INTEGER NOT NULL,\
        PRIMARY KEY (snapshot_id, path),\
        FOREIGN KEY (snapshot_id) REFERENCES snapshots(id) ON DELETE CASCADE\
    );\
    CREATE INDEX idx_entries_path ON entries(path);\
    ",
    // v2 — a `meta` key/value table: general purpose (store app metadata) and
    // the vehicle for real migration tests (v1 → v2 upgrades preserve data).
    "\
    CREATE TABLE meta (\
        key TEXT PRIMARY KEY,\
        value TEXT NOT NULL\
    );\
    ",
    // v3 — intern directory paths. v1 stored the full path text in every
    // `entries` row, and the PK autoindex and `idx_entries_path` each kept
    // another copy, so a snapshot of a ~300k-directory home folder cost
    // ~114 MB. Each distinct path now lives once in `paths`, and an entry is
    // a few integers. `entries` becomes WITHOUT ROWID: its PK is the only key
    // it needs. `path_id` has no FOREIGN KEY on purpose: enforcing one would
    // need an index on `entries(path_id)` (more bytes per row), and paths
    // left unused by deleted snapshots are removed explicitly by `Storage`.
    // Existing rows are carried over unchanged. The dropped table's pages
    // stay as free space until `diskdrift compact`.
    "\
    CREATE TABLE paths (\
        id INTEGER PRIMARY KEY,\
        path TEXT NOT NULL UNIQUE\
    );\
    INSERT INTO paths (path) SELECT DISTINCT path FROM entries ORDER BY path;\
    CREATE TABLE entries_v3 (\
        snapshot_id INTEGER NOT NULL,\
        path_id INTEGER NOT NULL,\
        size INTEGER NOT NULL,\
        file_count INTEGER NOT NULL,\
        dir_count INTEGER NOT NULL,\
        PRIMARY KEY (snapshot_id, path_id),\
        FOREIGN KEY (snapshot_id) REFERENCES snapshots(id) ON DELETE CASCADE\
    ) WITHOUT ROWID;\
    INSERT INTO entries_v3 (snapshot_id, path_id, size, file_count, dir_count) \
        SELECT e.snapshot_id, p.id, e.size, e.file_count, e.dir_count \
        FROM entries e JOIN paths p ON p.path = e.path;\
    DROP TABLE entries;\
    ALTER TABLE entries_v3 RENAME TO entries;\
    ",
    // v4 — what "how full is the disk" and "which files are biggest" need.
    // `snapshots` records the size and free space of the volume holding the
    // root at scan time (NULL when unknown, as in every older snapshot).
    // `large_files` keeps only the largest files of a snapshot (a few hundred
    // rows, not one per file): the containing directory is a `paths` row, the
    // name is the file's own. Rows go with their snapshot (FK cascade).
    "\
    ALTER TABLE snapshots ADD COLUMN volume_total INTEGER;\
    ALTER TABLE snapshots ADD COLUMN volume_free INTEGER;\
    CREATE TABLE large_files (\
        snapshot_id INTEGER NOT NULL,\
        dir_id INTEGER NOT NULL,\
        name TEXT NOT NULL,\
        size INTEGER NOT NULL,\
        modified_at INTEGER,\
        PRIMARY KEY (snapshot_id, dir_id, name),\
        FOREIGN KEY (snapshot_id) REFERENCES snapshots(id) ON DELETE CASCADE\
    ) WITHOUT ROWID;\
    ",
    // v5 — how each snapshot read its tree: 'walk' (directory by directory)
    // or 'index' (the NTFS volume index). NULL for older snapshots, which
    // were all walks. The index also counts folders a walk cannot open, so
    // changes are only computed between snapshots read the same way.
    "ALTER TABLE snapshots ADD COLUMN scan_method TEXT;",
    // v6. Only directory keys and references are durable. No new file names.
    "ALTER TABLE paths ADD COLUMN parent_key INTEGER;
     CREATE TABLE journal_roots (
       snapshot_id INTEGER PRIMARY KEY REFERENCES snapshots(id) ON DELETE CASCADE,
       volume TEXT NOT NULL, journal INTEGER NOT NULL, cursor INTEGER NOT NULL,
       root_ref INTEGER NOT NULL, policy TEXT NOT NULL
     );
     CREATE TABLE journal_dirs (
       snapshot_id INTEGER NOT NULL REFERENCES journal_roots(snapshot_id) ON DELETE CASCADE,
       reference INTEGER NOT NULL, path_id INTEGER NOT NULL,
       PRIMARY KEY(snapshot_id,reference)
     ) WITHOUT ROWID;
     CREATE INDEX idx_snapshots_root_id ON snapshots(root_path,id);",
    // v7. Files a program had changed and still kept open at a checkpoint:
    // NTFS logs no further growth of them until they are closed. Directory
    // and file references only, no names. `full_at` is when the whole volume
    // index was last read.
    "ALTER TABLE journal_roots ADD COLUMN full_at INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE journal_open (
       snapshot_id INTEGER NOT NULL REFERENCES journal_roots(snapshot_id) ON DELETE CASCADE,
       reference INTEGER NOT NULL, parent INTEGER NOT NULL,
       usn INTEGER NOT NULL, time INTEGER NOT NULL,
       PRIMARY KEY(snapshot_id,reference)
     ) WITHOUT ROWID;",
];

// Stable FNV-1a over the same prefix as SQLite LIKE. This is a candidate
// filter only. LIKE and the component check still decide membership.
pub(super) fn directory_key(path: &str) -> i64 {
    let prefix = path.strip_suffix(std::path::MAIN_SEPARATOR).unwrap_or(path);
    prefix.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x100000001b3)
    }) as i64
}

pub(super) fn parent_key(path: &str) -> Option<i64> {
    path.rsplit_once(std::path::MAIN_SEPARATOR)
        .map(|(parent, _)| directory_key(parent))
}

/// Latest schema version this binary understands.
pub fn latest_version() -> i64 {
    MIGRATIONS.len() as i64
}

/// What one migration step found once it held the write lock.
enum Step {
    Applied,
    /// Another process applied this step while we waited for the lock.
    AlreadyDone,
    /// Another process upgraded past what this binary understands.
    Newer,
}

/// Bring `conn` up to the latest schema version. Idempotent; refuses databases
/// from a NEWER DiskDrift. Safe when several processes open an old database
/// at once: each step takes the write lock first and then re-reads the
/// version, so a step another process has just applied is skipped rather
/// than run twice.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let current = schema_version(conn)?;

    if current > latest_version() {
        return Err(DiskDriftError::NewerSchema);
    }

    for (idx, script) in MIGRATIONS.iter().enumerate() {
        let target = (idx + 1) as i64;
        if target <= current {
            continue;
        }
        let mut apply = || -> rusqlite::Result<Step> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if now > latest_version() {
                return Ok(Step::Newer);
            }
            if now >= target {
                // Dropping the transaction rolls back; nothing was written.
                return Ok(Step::AlreadyDone);
            }
            tx.execute_batch(script)?;
            if target == 6 {
                // Page by ID so upgrades do not retain a whole path table in RAM.
                let mut read =
                    tx.prepare("SELECT id,path FROM paths WHERE id>?1 ORDER BY id LIMIT 1024")?;
                let mut update = tx.prepare("UPDATE paths SET parent_key=?1 WHERE id=?2")?;
                let mut last = i64::MIN;
                loop {
                    let rows = read
                        .query_map([last], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    if rows.is_empty() {
                        break;
                    }
                    for (id, path) in rows {
                        update.execute((parent_key(&path), id))?;
                        last = id;
                    }
                }
                tx.execute_batch("CREATE INDEX idx_paths_parent ON paths(parent_key)")?;
            }
            tx.pragma_update(None, "user_version", target)?;
            tx.commit()?;
            Ok(Step::Applied)
        };
        match apply().map_err(|e| DiskDriftError::Migration(format!("v{target}: {e}")))? {
            Step::Applied | Step::AlreadyDone => {}
            Step::Newer => return Err(DiskDriftError::NewerSchema),
        }
    }
    Ok(())
}

/// Current `PRAGMA user_version`.
pub fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}
