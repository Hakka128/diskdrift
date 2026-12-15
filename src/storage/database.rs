//! Connection setup and the [`Storage`] facade.
//!
//! One connection, WAL journal, `synchronous=NORMAL` (crash-safe; not
//! power-loss-safe, documented in DESIGN §5), foreign keys enforced, a busy
//! timeout for the rare concurrent reader, and a migration header when opened.
//!
//! Schema (v7): `snapshots` (one row per scan, with the volume's size and
//! free space when known), `paths` (each distinct directory path once),
//! `entries` (one row per directory per snapshot, keyed by
//! `(snapshot_id, path_id)`) and `large_files` (a snapshot's largest files).
//! Callers only ever see path strings; the interning is internal to this
//! module.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::config;
use crate::error::{DiskDriftError, Result};
use crate::pathutil::is_direct_child;

use super::migrations;
use super::models::{
    snapshot_column_list, EntryRecord, LargeFileRecord, NewSnapshot, SnapshotExtras,
    SnapshotRecord, VolumePoint, VolumeSpace,
};

// Never resume a preview checkpoint: v2 took timestamp bits for reason flags,
// v3 did not keep the files that were open. A policy mismatch forces one fresh baseline without changing history.
fn checkpoint_policy(excluded: &str) -> String {
    format!("usn-v4|{excluded}")
}

/// Where the next incremental snapshot of a root can take up from.
pub(crate) struct Checkpoint<'a> {
    pub batch: &'a crate::scanner::journal::Batch,
    /// One directory reference per entry of the snapshot, in its order.
    pub identities: &'a [u64],
    /// The data directory, which the scan left out.
    pub policy: &'a str,
    /// Files in the root that were changed and not closed yet.
    pub open: &'a [crate::scanner::journal::OpenFile],
    pub full_at_ms: i64,
}

/// Handle to the DiskDrift database.
#[derive(Debug)]
pub struct Storage {
    conn: Connection,
    data_dir: PathBuf,
}

impl Storage {
    /// Create the data directory (if needed), open the DB and migrate it.
    /// Idempotent — safe to call repeatedly.
    pub fn init(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        Self::open(data_dir)
    }

    /// Open (creating if absent) and migrate. Fails with a clear error if the
    /// file exists but is not a SQLite database, or is not writable.
    pub fn open(data_dir: &Path) -> Result<Self> {
        let db_path = config::db_path(data_dir);
        let conn = Connection::open(&db_path)?;
        conn.busy_timeout(Duration::from_millis(5000))?;
        // Refuse a database from a newer DiskDrift before changing anything
        // that persists in the file (the journal mode does).
        if migrations::schema_version(&conn)? > migrations::latest_version() {
            return Err(DiskDriftError::NewerSchema);
        }
        configure(&conn)?;
        let mut storage = Self {
            conn,
            data_dir: data_dir.to_path_buf(),
        };
        migrations::migrate(&mut storage.conn)?;
        Ok(storage)
    }

    /// Like [`Storage::open`] but refuses to create the database: returns
    /// `None` when the DB file does not exist yet (used by `diskdrift status` so
    /// that merely inspecting status never materializes storage).
    pub fn open_if_exists(data_dir: &Path) -> Result<Option<Self>> {
        if !config::db_path(data_dir).exists() {
            return Ok(None);
        }
        Ok(Some(Self::open(data_dir)?))
    }

    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }
    /// Absolute path of the database file.
    pub fn database_path(&self) -> PathBuf {
        config::db_path(&self.data_dir)
    }

    /// On-disk size of the database file (0 when missing).
    pub fn database_size(&self) -> u64 {
        std::fs::metadata(self.database_path())
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// True when the database file exists.
    pub fn database_exists(&self) -> bool {
        self.database_path().exists()
    }

    /// Persist one snapshot and all its directory entries atomically: a single
    /// transaction, so a failure rolls back the whole thing and leaves no
    /// half-snapshot behind. Paths are interned: a path seen in any earlier
    /// snapshot reuses its `paths` row, so a repeat snapshot of the same tree
    /// adds only small integer rows.
    pub fn save_snapshot(&mut self, input: &NewSnapshot) -> Result<i64> {
        self.save_snapshot_with(input, &SnapshotExtras::default())
    }

    /// [`Storage::save_snapshot`] plus what schemas v4 and v5 record: the
    /// volume's size and free space, the snapshot's largest files, and how
    /// the tree was read. One transaction.
    pub fn save_snapshot_with(
        &mut self,
        input: &NewSnapshot,
        extras: &SnapshotExtras,
    ) -> Result<i64> {
        self.save_checkpoint(input, extras, None)
    }

    pub(crate) fn save_checkpoint(
        &mut self,
        input: &NewSnapshot,
        extras: &SnapshotExtras,
        checkpoint: Option<&Checkpoint<'_>>,
    ) -> Result<i64> {
        use crate::storage::models::u64_to_i64;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        tx.execute(
            "INSERT INTO snapshots \
                (created_at, root_path, total_size, file_count, dir_count, \
                 scan_duration_ms, skipped_count, size_kind, volume_total, volume_free, \
                 scan_method) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'apparent', ?8, ?9, ?10)",
            rusqlite::params![
                input.created_at_ms,
                input.root_path,
                u64_to_i64(input.total_size),
                u64_to_i64(input.file_count),
                u64_to_i64(input.dir_count),
                u64_to_i64(input.scan_duration_ms),
                u64_to_i64(input.skipped_count),
                extras.volume.map(|v| u64_to_i64(v.total)),
                extras.volume.map(|v| u64_to_i64(v.free)),
                extras.scan_method,
            ],
        )?;
        let id = tx.last_insert_rowid();

        {
            if let Some(&Checkpoint {
                batch,
                identities: ids,
                policy,
                open,
                full_at_ms,
            }) = checkpoint
            {
                if ids.len() != input.entries.len() || ids.is_empty() {
                    return Err(rusqlite::Error::InvalidQuery.into());
                }
                let root_id = input
                    .entries
                    .iter()
                    .position(|e| e.path == input.root_path)
                    .ok_or(rusqlite::Error::InvalidQuery)?;
                tx.execute("DELETE FROM journal_roots WHERE snapshot_id IN (SELECT id FROM snapshots WHERE root_path=?1)",[&input.root_path])?;
                tx.execute(
                    "INSERT INTO journal_roots
                       (snapshot_id,volume,journal,cursor,root_ref,policy,full_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    rusqlite::params![
                        id,
                        batch.volume,
                        batch.journal as i64,
                        batch.next,
                        ids[root_id] as i64,
                        checkpoint_policy(policy),
                        full_at_ms
                    ],
                )?;
                let mut save_open =
                    tx.prepare("INSERT INTO journal_open VALUES(?1,?2,?3,?4,?5)")?;
                for f in open {
                    save_open.execute((id, f.file as i64, f.parent as i64, f.usn, f.time_ms))?;
                }
            }
            let mut save_ref = tx.prepare("INSERT INTO journal_dirs VALUES(?1,?2,?3)")?;
            let mut find_path = tx.prepare("SELECT id FROM paths WHERE path = ?1")?;
            let mut insert_path =
                tx.prepare("INSERT INTO paths (path,parent_key) VALUES (?1,?2)")?;
            let mut insert_entry = tx.prepare(
                "INSERT INTO entries (snapshot_id, path_id, size, file_count, dir_count) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            // Repeated scans commonly visit directories in insertion order. Stream
            // existing keys until the first mismatch. Never infer an ID by position.
            let mut ordered = tx.prepare("SELECT id,path FROM paths WHERE id>=?1 ORDER BY id")?;
            let mut stream = if input.entries.len() >= 256 {
                let first = find_path
                    .query_row([&input.entries[0].path], |r| r.get::<_, i64>(0))
                    .optional()?;
                first.map(|id| ordered.query([id])).transpose()?
            } else {
                None
            };
            for (i, e) in input.entries.iter().enumerate() {
                let matched = match &mut stream {
                    Some(rows) => match rows.next()? {
                        Some(row) if row.get_ref(1)?.as_str().ok() == Some(e.path.as_str()) => {
                            Some(row.get::<_, i64>(0)?)
                        }
                        _ => None,
                    },
                    None => None,
                };
                let path_id = if let Some(existing) = matched {
                    existing
                } else {
                    stream = None;
                    match find_path
                        .query_row([&e.path], |r| r.get::<_, i64>(0))
                        .optional()?
                    {
                        Some(path_id) => path_id,
                        None => {
                            insert_path.execute((&e.path, migrations::parent_key(&e.path)))?;
                            tx.last_insert_rowid()
                        }
                    }
                };
                if let Some(checkpoint) = checkpoint {
                    save_ref.execute((id, checkpoint.identities[i] as i64, path_id))?;
                }
                insert_entry.execute(rusqlite::params![
                    id,
                    path_id,
                    u64_to_i64(e.size),
                    u64_to_i64(e.file_count),
                    u64_to_i64(e.dir_count),
                ])?;
            }

            let mut insert_file = tx.prepare(
                "INSERT OR REPLACE INTO large_files (snapshot_id, dir_id, name, size, modified_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for f in &extras.large_files {
                let dir_id = match find_path
                    .query_row([&f.dir], |r| r.get::<_, i64>(0))
                    .optional()?
                {
                    Some(dir_id) => dir_id,
                    None => {
                        insert_path.execute((&f.dir, migrations::parent_key(&f.dir)))?;
                        tx.last_insert_rowid()
                    }
                };
                insert_file.execute(rusqlite::params![
                    id,
                    dir_id,
                    f.name,
                    u64_to_i64(f.size),
                    f.modified_at_ms,
                ])?;
            }
        }

        tx.commit()?;
        Ok(id)
    }

    /// A stale baseline can never be combined with a newer walk or another root.
    pub fn baseline(
        &self,
        root: &str,
        policy: &str,
    ) -> Result<Option<crate::scanner::journal::Baseline>> {
        Ok(self
            .conn
            .query_row(
                "SELECT j.snapshot_id,j.volume,j.journal,j.cursor,j.root_ref,j.full_at
             FROM journal_roots j
            WHERE j.snapshot_id=(SELECT MAX(id) FROM snapshots WHERE root_path=?1)
             AND j.policy=?2",
                (root, checkpoint_policy(policy)),
                |r| {
                    Ok(crate::scanner::journal::Baseline {
                        snapshot: r.get(0)?,
                        volume: r.get(1)?,
                        journal: r.get::<_, i64>(2)? as u64,
                        cursor: r.get(3)?,
                        root_ref: r.get::<_, i64>(4)? as u64,
                        full_at_ms: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// The files a checkpoint keeps as changed and not closed yet.
    pub(crate) fn open_files(
        &self,
        snapshot: i64,
    ) -> Result<Vec<crate::scanner::journal::OpenFile>> {
        let mut q = self
            .conn
            .prepare("SELECT reference,parent,usn,time FROM journal_open WHERE snapshot_id=?1")?;
        let rows = q.query_map([snapshot], |r| {
            Ok(crate::scanner::journal::OpenFile {
                file: r.get::<_, i64>(0)? as u64,
                parent: r.get::<_, i64>(1)? as u64,
                usn: r.get(2)?,
                time_ms: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Copy a verified, unchanged generation within SQLite. The immutable
    /// entries still belong to the new snapshot. Never re-intern paths or
    /// deserialize a whole directory tree on the no-change path.
    pub(crate) fn copy_unchanged(
        &mut self,
        base: &crate::scanner::journal::Baseline,
        batch: &crate::scanner::journal::Batch,
        at: i64,
        elapsed: i64,
        space: Option<VolumeSpace>,
    ) -> Result<Option<i64>> {
        use crate::storage::models::u64_to_i64;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = tx.execute(
            "INSERT INTO snapshots
               (created_at, root_path, total_size, file_count, dir_count, scan_duration_ms,
                skipped_count, size_kind, volume_total, volume_free, scan_method)
             SELECT ?1, s.root_path, s.total_size, s.file_count, s.dir_count, ?2,
                    0, s.size_kind, ?3, ?4, s.scan_method
             FROM snapshots s JOIN journal_roots j ON s.id = j.snapshot_id
             WHERE s.id = ?5 AND j.cursor = ?6 AND j.journal = ?7
               AND j.volume = ?8 AND j.root_ref = ?9
               AND s.scan_method = 'index' AND s.skipped_count = 0
               AND s.id = (SELECT MAX(t.id) FROM snapshots t WHERE t.root_path = s.root_path)",
            rusqlite::params![
                at,
                elapsed,
                space.map(|v| u64_to_i64(v.total)),
                space.map(|v| u64_to_i64(v.free)),
                base.snapshot,
                batch.start,
                batch.journal as i64,
                batch.volume,
                base.root_ref as i64
            ],
        )?;
        if rows != 1 {
            return Ok(None);
        }
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO entries SELECT ?1, path_id, size, file_count, dir_count
             FROM entries WHERE snapshot_id = ?2",
            (id, base.snapshot),
        )?;
        tx.execute(
            "INSERT INTO large_files SELECT ?1, dir_id, name, size, modified_at
             FROM large_files WHERE snapshot_id = ?2",
            (id, base.snapshot),
        )?;
        tx.execute(
            "INSERT INTO journal_roots
               (snapshot_id, volume, journal, cursor, root_ref, policy, full_at)
             SELECT ?1, volume, journal, ?2, root_ref, policy, full_at
             FROM journal_roots WHERE snapshot_id = ?3",
            (id, batch.next, base.snapshot),
        )?;
        tx.execute(
            "INSERT INTO journal_dirs SELECT ?1, reference, path_id
             FROM journal_dirs WHERE snapshot_id = ?2",
            (id, base.snapshot),
        )?;
        tx.execute(
            "DELETE FROM journal_roots WHERE snapshot_id=?1",
            [base.snapshot],
        )?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// Whether a snapshot looked at files at all. Every snapshot taken since
    /// schema v4 keeps its largest files, so an empty list from it means
    /// "none big enough" (or only empty files), not "not recorded". Told from
    /// what the snapshot carries: a scan method (v5), volume figures (v4, on
    /// Windows), or any recorded file.
    pub fn snapshot_recorded_files(&self, snapshot_id: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT scan_method IS NOT NULL OR volume_total IS NOT NULL \
                 OR EXISTS (SELECT 1 FROM large_files WHERE snapshot_id = ?1) \
                 FROM snapshots WHERE id = ?1",
                [snapshot_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The largest files a snapshot recorded in `under` or below it, biggest
    /// first, at most `limit`. A scan keeps the largest files of the whole tree
    /// and of every directory of at least 100 MiB (see `scanner::largest`),
    /// so a small subtree outside those lists may have none.
    pub fn largest_files(
        &self,
        snapshot_id: i64,
        under: &str,
        limit: usize,
    ) -> Result<Vec<LargeFileRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.path, f.name, f.size, f.modified_at \
             FROM large_files f JOIN paths p ON p.id = f.dir_id \
             WHERE f.snapshot_id = ?1 \
             ORDER BY f.size DESC, p.path, f.name",
        )?;
        let rows = stmt.query_map([snapshot_id], |r| {
            Ok(LargeFileRecord {
                dir: r.get(0)?,
                name: r.get(1)?,
                size: crate::storage::models::i64_to_u64(r.get(2)?),
                modified_at_ms: r.get(3)?,
            })
        })?;
        let scope = Path::new(under);
        let mut out = Vec::new();
        for row in rows {
            let file = row?;
            if crate::pathutil::is_under(Path::new(&file.dir), scope) {
                out.push(file);
                if out.len() == limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// The volume's size and free space at each snapshot of `root` that
    /// recorded them (schema v4 onwards), oldest first; the newest `limit`.
    pub fn volume_series(&self, root: &str, limit: i64) -> Result<Vec<VolumePoint>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, volume_total, volume_free FROM snapshots \
             WHERE root_path = ?1 AND volume_total IS NOT NULL AND volume_free IS NOT NULL \
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![root, limit], |r| {
            Ok(VolumePoint {
                snapshot_id: r.get(0)?,
                created_at_ms: r.get(1)?,
                space: VolumeSpace {
                    total: crate::storage::models::i64_to_u64(r.get(2)?),
                    free: crate::storage::models::i64_to_u64(r.get(3)?),
                },
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    /// Number of stored snapshots.
    pub fn count_snapshots(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM snapshots", [], |r| r.get(0))?)
    }

    /// All snapshots, oldest first.
    pub fn list_snapshots(&self) -> Result<Vec<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots ORDER BY id ASC",
            snapshot_column_list()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], SnapshotRecord::from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every root that has a snapshot, as stored, in no particular order.
    pub fn root_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT root_path FROM snapshots")?;
        let roots = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(roots)
    }

    /// The first snapshot ever stored (by id). `None` if there are none.
    pub fn earliest_snapshot(&self) -> Result<Option<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots ORDER BY id ASC LIMIT 1",
            snapshot_column_list()
        );
        Ok(self
            .conn
            .query_row(&sql, [], SnapshotRecord::from_row)
            .optional()?)
    }

    /// The most recently stored snapshot. `None` if there are none.
    pub fn latest_snapshot(&self) -> Result<Option<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots ORDER BY id DESC LIMIT 1",
            snapshot_column_list()
        );
        Ok(self
            .conn
            .query_row(&sql, [], SnapshotRecord::from_row)
            .optional()?)
    }

    /// Of one root's snapshots with `created_at <= time_ms`, the one closest to
    /// `time_ms` (created_at DESC; ties broken by smallest id for determinism).
    /// Used by `--since`.
    pub fn get_snapshot_at_or_before(
        &self,
        root: &str,
        time_ms: i64,
    ) -> Result<Option<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots \
             WHERE root_path = ?1 AND created_at <= ?2 \
             ORDER BY created_at DESC, id ASC LIMIT 1",
            snapshot_column_list()
        );
        Ok(self
            .conn
            .query_row(
                &sql,
                rusqlite::params![root, time_ms],
                SnapshotRecord::from_row,
            )
            .optional()?)
    }

    /// The first snapshot of one root (by id).
    pub fn earliest_snapshot_for_root(&self, root: &str) -> Result<Option<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots WHERE root_path = ?1 ORDER BY id ASC LIMIT 1",
            snapshot_column_list()
        );
        Ok(self
            .conn
            .query_row(&sql, [root], SnapshotRecord::from_row)
            .optional()?)
    }

    /// One snapshot by id.
    pub fn get_snapshot(&self, id: i64) -> Result<Option<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots WHERE id = ?1",
            snapshot_column_list()
        );
        Ok(self
            .conn
            .query_row(&sql, [id], SnapshotRecord::from_row)
            .optional()?)
    }

    /// Snapshots of one tracked root, newest first. The `root` must match the
    /// stored `root_path` exactly (it is the scanner-normalized key).
    pub fn get_latest_snapshots_for_root(
        &self,
        root: &str,
        limit: i64,
    ) -> Result<Vec<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots WHERE root_path = ?1 ORDER BY id DESC LIMIT ?2",
            snapshot_column_list()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params![root, limit], SnapshotRecord::from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Stable keyset window. No OFFSET scan, even for very old snapshots.
    pub fn history_window(
        &self,
        root: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<SnapshotRecord>> {
        let sql = format!(
            "SELECT {} FROM snapshots WHERE root_path=?1 AND id<?2 ORDER BY id DESC LIMIT ?3",
            snapshot_column_list()
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let rows = statement.query_map(
            (root, before.unwrap_or(i64::MAX), limit.min(500) as i64),
            SnapshotRecord::from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Time series of one path across a root's snapshots read the same way
    /// as its newest one (see migration v5).
    ///
    /// A single query (no N+1 loop): every such snapshot yields a point, with `size = 0` when it does not contain the path. On Windows a
    /// directory renamed only in letter case keeps one continuous series: each
    /// snapshot uses the exact spelling when it has it, else another spelling
    /// of the same name (ASCII case, as `COLLATE NOCASE` compares). Returns
    /// `(snapshot_id, created_at_ms, size)` **ascending** by snapshot id (which
    /// is monotonic with time).
    pub fn get_history_series(
        &self,
        root: &str,
        path: &str,
        limit: i64,
    ) -> Result<Vec<(i64, i64, u64)>> {
        self.history_series(root, path, (i64::MIN, i64::MAX), limit)
    }

    /// Like [`Storage::get_history_series`], limited to the snapshots whose id
    /// lies in `first_id..=last_id`; `limit` keeps the newest of those.
    pub fn get_history_series_between(
        &self,
        root: &str,
        path: &str,
        first_id: i64,
        last_id: i64,
        limit: i64,
    ) -> Result<Vec<(i64, i64, u64)>> {
        self.history_series(root, path, (first_id, last_id), limit)
    }

    fn history_series(
        &self,
        root: &str,
        path: &str,
        (first_id, last_id): (i64, i64),
        limit: i64,
    ) -> Result<Vec<(i64, i64, u64)>> {
        let ids = self.path_ids_any_case(path)?;
        // The ids are integers from our own table, so listing them inline is
        // safe; the first is the exact spelling when it exists.
        let size = match ids.first() {
            None => "0".to_string(),
            Some(first) => {
                let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                format!(
                    "COALESCE((SELECT e.size FROM entries e \
                     WHERE e.snapshot_id = s.id AND e.path_id IN ({list}) \
                     ORDER BY e.path_id = {first} DESC LIMIT 1), 0)"
                )
            }
        };
        // Only snapshots read the same way as the newest one in range: the
        // two scan methods see different folders (see migration v5).
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.id, s.created_at, {size}
             FROM snapshots s
             WHERE s.root_path = ?1 AND s.id BETWEEN ?2 AND ?3
               AND COALESCE(s.scan_method, 'walk') = (
                 SELECT COALESCE(t.scan_method, 'walk') FROM snapshots t
                 WHERE t.root_path = ?1 AND t.id BETWEEN ?2 AND ?3
                 ORDER BY t.id DESC LIMIT 1)
             ORDER BY s.id DESC LIMIT ?4"
        ))?;
        let rows = stmt.query_map(rusqlite::params![root, first_id, last_id, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                crate::storage::models::i64_to_u64(r.get::<_, i64>(2)?),
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        // We fetched newest-first to apply LIMIT; return ascending for the trend.
        out.reverse();
        Ok(out)
    }

    /// Ids of the stored spellings of `path`: the exact one first (if stored),
    /// then, on Windows, any spelling that differs only in ASCII case.
    fn path_ids_any_case(&self, path: &str) -> Result<Vec<i64>> {
        let mut ids: Vec<i64> = self
            .conn
            .query_row("SELECT id FROM paths WHERE path = ?1", [path], |r| r.get(0))
            .optional()?
            .into_iter()
            .collect();
        for id in self.other_case_path_ids(path)? {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Windows folders are case-insensitive: ids of every stored spelling of
    /// `path` that differs only in letter case, any letters (the exact one
    /// included). SQLite's `NOCASE` folds ASCII only, so `Été` and `été`
    /// are matched here, in Rust.
    #[cfg(windows)]
    fn other_case_path_ids(&self, path: &str) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, path FROM paths WHERE path LIKE ?1 ESCAPE '!' ORDER BY id")?;
        let rows = stmt.query_map([any_case_pattern(path)], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut ids = Vec::new();
        for row in rows {
            let (id, stored) = row?;
            if same_name_any_case(&stored, path) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Elsewhere names are case-sensitive: no other spellings.
    #[cfg(not(windows))]
    fn other_case_path_ids(&self, _path: &str) -> Result<Vec<i64>> {
        Ok(Vec::new())
    }

    /// One directory entry by path (PK lookup). `None` when the directory was
    /// not present in that snapshot (added after / removed before).
    pub fn get_entry(&self, snapshot_id: i64, path: &str) -> Result<Option<EntryRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT p.path, e.size, e.file_count, e.dir_count \
                 FROM entries e JOIN paths p ON p.id = e.path_id \
                 WHERE e.snapshot_id = ?1 AND p.path = ?2",
                rusqlite::params![snapshot_id, path],
                EntryRecord::from_row,
            )
            .optional()?)
    }

    /// The **direct** children (exactly one level below `path`) of a snapshot.
    ///
    /// SQL `LIKE` narrows the scan to the subtree (escaped so `%`/`_`/`\` in
    /// names cannot leak), and the component-wise [`is_direct_child`] filter
    /// guarantees boundary correctness (`/a/bar` vs `/a/bar2`).
    pub fn get_direct_children(&self, snapshot_id: i64, path: &str) -> Result<Vec<EntryRecord>> {
        let pattern = subtree_like_pattern(path);
        let mut stmt = self.conn.prepare(
            "SELECT p.path, e.size, e.file_count, e.dir_count \
             FROM paths p INDEXED BY idx_paths_parent CROSS JOIN entries e \
             WHERE p.parent_key=?3 AND e.snapshot_id=?1 AND e.path_id=p.id \
                AND p.path LIKE ?2 ESCAPE '\\'",
        )?;
        let parent = Path::new(path);
        let rows = stmt.query_map(
            rusqlite::params![snapshot_id, pattern, migrations::directory_key(path)],
            EntryRecord::from_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            let entry = row?;
            // Defensive boundary check on top of the LIKE narrow.
            if is_direct_child(Path::new(&entry.path), parent) {
                out.push(entry);
            }
        }
        Ok(out)
    }

    /// Look up an entry treating the path as case-insensitive (NTFS folders are
    /// case-insensitive). Exact match first; on Windows then any spelling that
    /// differs only in letter case, non-ASCII letters too. If both miss,
    /// returns `None` — the directory is not present in that snapshot.
    pub fn get_entry_case_insensitive(
        &self,
        snapshot_id: i64,
        path: &str,
    ) -> Result<Option<EntryRecord>> {
        if let Some(entry) = self.get_entry(snapshot_id, path)? {
            return Ok(Some(entry));
        }
        #[cfg(windows)]
        {
            let mut stmt = self.conn.prepare(
                "SELECT p.path, e.size, e.file_count, e.dir_count \
                 FROM entries e JOIN paths p ON p.id = e.path_id \
                 WHERE e.snapshot_id = ?1 AND p.path LIKE ?2 ESCAPE '!'",
            )?;
            let rows = stmt.query_map(
                rusqlite::params![snapshot_id, any_case_pattern(path)],
                EntryRecord::from_row,
            )?;
            for row in rows {
                let entry = row?;
                if same_name_any_case(&entry.path, path) {
                    return Ok(Some(entry));
                }
            }
            Ok(None)
        }
        #[cfg(not(windows))]
        {
            Ok(None)
        }
    }

    /// Number of directory entries recorded for one snapshot.
    pub fn snapshot_entries_count(&self, snapshot_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM entries WHERE snapshot_id = ?1",
            [snapshot_id],
            |r| r.get(0),
        )?)
    }

    /// Delete snapshots (entries cascade via FK), then drop paths no remaining
    /// snapshot uses. Single transaction: any failure rolls back. Used by
    /// `diskdrift prune --apply`.
    pub fn delete_snapshots(&mut self, ids: &[i64]) -> Result<i64> {
        self.delete_snapshots_checked(ids, |_| Ok(()))
    }

    /// Like [`Self::delete_snapshots`], but first hands `still_valid` the
    /// snapshots as they are inside the same write transaction; when it
    /// returns an error, nothing is deleted. A decision made on an earlier
    /// read (a clean-up plan, a confirmation) is so checked against the very
    /// data it changes, with no other writer in between.
    pub fn delete_snapshots_checked(
        &mut self,
        ids: &[i64],
        still_valid: impl FnOnce(&[SnapshotRecord]) -> Result<()>,
    ) -> Result<i64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = {
            let sql = format!(
                "SELECT {} FROM snapshots ORDER BY id ASC",
                snapshot_column_list()
            );
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map([], SnapshotRecord::from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        still_valid(&current)?;
        let mut deleted: i64 = 0;
        for id in ids {
            deleted += tx.execute("DELETE FROM snapshots WHERE id = ?1", [*id])? as i64;
        }
        delete_orphan_paths(&tx)?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Number of distinct paths stored (shared by all snapshots).
    pub fn path_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM paths", [], |r| r.get(0))?)
    }

    /// Access to the raw connection — used by integration tests to inject
    /// failures (e.g. a trigger that aborts an insert).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Compact the database file with `VACUUM` (removes free pages created by
    /// deletes; needs roughly one copy of the DB as temporary space). Paths no
    /// snapshot uses (e.g. after snapshots were deleted outside `prune`) are
    /// dropped first.
    pub fn vacuum(&mut self) -> Result<()> {
        delete_orphan_paths(&self.conn)?;
        self.conn.execute_batch("VACUUM")?;
        Ok(())
    }
}

/// A `LIKE` pattern for `path` in any letter case, to narrow the candidates
/// that [`same_name_any_case`] then decides: SQLite's `LIKE` folds ASCII
/// case itself, and every other character becomes `_` (any one character).
/// `!` escapes `LIKE`'s own wildcards.
#[cfg(windows)]
fn any_case_pattern(path: &str) -> String {
    let mut pattern = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '%' | '_' | '!' => {
                pattern.push('!');
                pattern.push(c);
            }
            c if c.is_ascii() => pattern.push(c),
            _ => pattern.push('_'),
        }
    }
    pattern
}

/// The same name in any letter case, as Windows folders compare names.
#[cfg(windows)]
fn same_name_any_case(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// Remove `paths` rows that no `entries` or `large_files` row references. One
/// pass over each: SQLite builds each `NOT IN` set once.
fn delete_orphan_paths(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM paths WHERE id NOT IN (SELECT path_id FROM entries) \
         AND id NOT IN (SELECT dir_id FROM large_files)",
        [],
    )
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

/// Escape a string for use inside a `LIKE ... ESCAPE '\'` pattern.
fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Build the `LIKE ... ESCAPE '\'` pattern that narrows a query to `parent`
/// and nothing shallower. Every stored child key is `parent` joined with the
/// native separator and one name, so the pattern is `parent + sep + "%"` —
/// except when `parent` already ends with the separator (filesystem roots like
/// `/` or `C:\`), where the separator must not be repeated (`//%` matches
/// nothing).
fn subtree_like_pattern(parent: &str) -> String {
    let parent_esc = like_escape(parent);
    let sep = std::path::MAIN_SEPARATOR_STR;
    let boundary = if parent.ends_with(sep) {
        String::new()
    } else {
        like_escape(sep)
    };
    format!("{parent_esc}{boundary}%")
}

#[cfg(test)]
mod pattern_tests {
    use super::{like_escape, subtree_like_pattern};

    #[test]
    fn escapes_metacharacters_only() {
        assert_eq!(like_escape("a/b"), "a/b");
        assert_eq!(like_escape("a%_\\b"), "a\\%\\_\\\\b");
    }

    #[test]
    fn normal_parent_has_boundary_separator() {
        let pat = subtree_like_pattern("dir");
        assert!(pat.ends_with('%'));
        let literal = pat.trim_end_matches('%');
        let sep_pair = like_escape(std::path::MAIN_SEPARATOR_STR);
        assert!(
            literal.ends_with(&sep_pair),
            "pattern {pat} must bound the parent with the separator"
        );
    }

    #[test]
    fn root_parent_does_not_duplicate_separator() {
        // "/" ends with the platform separator on Unix → no boundary appended.
        #[cfg(not(windows))]
        assert_eq!(subtree_like_pattern("/"), "/%");
        // Windows drive roots likewise end with '\' → no duplicate separator.
        #[cfg(windows)]
        assert!(subtree_like_pattern(r"C:\").ends_with('%'));
    }
}
