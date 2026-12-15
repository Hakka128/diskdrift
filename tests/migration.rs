//! Migration hardening tests: real v1 and v2 upgrades, rerun safety, rollback on
//! failure, and rejection of newer-schema databases.

use std::path::PathBuf;

use diskdrift::config;
use diskdrift::storage::migrations::{latest_version, schema_version};
use diskdrift::storage::Storage;
use rusqlite::Connection;
use tempfile::TempDir;

const V1_SQL: &str = "\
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
";

fn db_path(data_dir: &std::path::Path) -> PathBuf {
    config::db_path(data_dir)
}

fn create_v1(data_dir: &std::path::Path) {
    let conn = Connection::open(db_path(data_dir)).unwrap();
    conn.execute_batch(V1_SQL).unwrap();
    conn.execute_batch(
        "INSERT INTO snapshots \
         (id, created_at, root_path, total_size, file_count, dir_count, scan_duration_ms, skipped_count, size_kind) \
         VALUES (1, 1700000000000, 'R', 4242, 7, 2, 88, 0, 'apparent')",
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO entries (snapshot_id, path, size, file_count, dir_count) \
         VALUES (1, 'R/a', 4242, 7, 0)",
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    drop(conn);
}

#[test]
fn old_paths_are_indexed_with_their_actual_parent() {
    let td = TempDir::new().unwrap();
    create_v1(td.path());
    let conn = Connection::open(db_path(td.path())).unwrap();
    let child = std::path::Path::new("R")
        .join("real")
        .to_string_lossy()
        .into_owned();
    conn.execute("UPDATE entries SET path = ?1", [&child])
        .unwrap();
    drop(conn);
    let storage = Storage::open(td.path()).unwrap();
    let indexed = storage.get_direct_children(1, "R").unwrap();
    assert_eq!(indexed.len(), 1);
    assert_eq!(indexed[0].path, child);
    assert_eq!(indexed[0].size, 4242);
    assert!(storage.baseline("R", "").unwrap().is_none());
}

#[test]
fn old_v1_database_upgrades_and_preserves_data() {
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    create_v1(&data_dir);

    // Opening via the current binary must upgrade v1 to the latest schema.
    let storage = Storage::open(&data_dir).unwrap();
    assert_eq!(
        schema_version(storage.connection()).unwrap(),
        latest_version()
    );

    // The meta table (v2) exists.
    let tables: Vec<String> = storage
        .connection()
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='meta'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(tables, vec!["meta".to_string()]);

    // Existing data still readable.
    let rec = storage.latest_snapshot().unwrap().unwrap();
    assert_eq!(rec.root_path, "R");
    assert_eq!(rec.total_size_u64(), 4242);
    assert_eq!(storage.snapshot_entries_count(1).unwrap(), 1);
    let entry = storage.get_entry(1, "R/a").unwrap().unwrap();
    assert_eq!(entry.size, 4242);
}

#[test]
fn migration_rerun_is_safe() {
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    create_v1(&data_dir);

    let _ = Storage::open(&data_dir).unwrap();
    let _ = Storage::open(&data_dir).unwrap(); // second open, idempotent
    let storage = Storage::open(&data_dir).unwrap();
    assert_eq!(
        schema_version(storage.connection()).unwrap(),
        latest_version()
    );
    assert_eq!(storage.count_snapshots().unwrap(), 1);
}

#[test]
fn migration_failure_leaves_original_database_untouched() {
    // A v0 database that already contains a `snapshots` table with the WRONG
    // shape: v1's CREATE TABLE snapshots will fail → migration aborts and
    // user_version must remain unchanged (each migration is one transaction).
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    {
        let conn = Connection::open(db_path(&data_dir)).unwrap();
        conn.execute_batch("CREATE TABLE snapshots (wrong INTEGER);")
            .unwrap();
        conn.pragma_update(None, "user_version", 0).unwrap();
    }

    let err = Storage::open(&data_dir).unwrap_err();
    assert!(err.to_string().contains("migration"), "err: {err}");

    // user_version was not advanced, table untouched.
    let conn = Connection::open(db_path(&data_dir)).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 0);
}

#[test]
fn newer_schema_is_rejected_without_modification() {
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    {
        let conn = Connection::open(db_path(&data_dir)).unwrap();
        conn.pragma_update(None, "user_version", 999).unwrap();
    }

    let err = Storage::open(&data_dir).unwrap_err();
    assert!(
        err.to_string().contains("newer version of DiskDrift"),
        "err: {err}"
    );

    // The database was not modified (version stays 999), and its journal
    // mode is still the rollback journal it was created with: refusing must
    // not switch it to WAL first.
    let conn = Connection::open(db_path(&data_dir)).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 999);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_lowercase(), "delete");
    assert!(!data_dir.join("diskdrift.db-wal").exists());
}

#[test]
fn processes_opening_an_old_database_at_once_both_succeed() {
    // Two openers both read "v2" while a third connection holds the write
    // lock; once it is released, one upgrades to v3 and the other must see
    // that instead of re-running the v3 script ("table paths already exists").
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    {
        let conn = Connection::open(db_path(&data_dir)).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch(V1_SQL).unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        conn.execute_batch(
            "INSERT INTO snapshots (id, created_at, root_path, total_size, file_count, dir_count, scan_duration_ms) \
             VALUES (1, 1700000000000, 'R', 5, 1, 0, 1); \
             INSERT INTO entries (snapshot_id, path, size, file_count, dir_count) VALUES (1, 'R', 5, 1, 0);",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
    }

    let locker = Connection::open(db_path(&data_dir)).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let openers: Vec<_> = (0..2)
        .map(|_| {
            let dir = data_dir.clone();
            std::thread::spawn(move || Storage::open(&dir).map(drop).map_err(|e| e.to_string()))
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(500));
    locker.execute_batch("COMMIT").unwrap();

    for opener in openers {
        opener.join().unwrap().expect("both openers succeed");
    }
    let storage = Storage::open(&data_dir).unwrap();
    assert_eq!(
        schema_version(storage.connection()).unwrap(),
        latest_version()
    );
    assert_eq!(storage.count_snapshots().unwrap(), 1);
    assert_eq!(storage.get_entry(1, "R").unwrap().unwrap().size, 5);
}

#[test]
fn fresh_database_reaches_latest_version() {
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    let storage = Storage::init(&data_dir).unwrap();
    assert_eq!(latest_version(), 7);
    assert_eq!(
        schema_version(storage.connection()).unwrap(),
        latest_version()
    );
}

#[test]
fn upgraded_snapshots_have_no_volume_or_files_and_new_ones_do() {
    use diskdrift::storage::models::{
        EntryToWrite, LargeFileToWrite, NewSnapshot, SnapshotExtras, VolumeSpace,
    };
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    create_v1(&data_dir);

    let mut storage = Storage::open(&data_dir).unwrap();
    assert!(storage.volume_series("R", 10).unwrap().is_empty());
    assert!(storage.largest_files(1, "R", 10).unwrap().is_empty());
    assert_eq!(
        storage.get_snapshot(1).unwrap().unwrap().scan_method,
        "walk",
        "snapshots from before v5 were all walks"
    );

    let id = storage
        .save_snapshot_with(
            &NewSnapshot {
                created_at_ms: 1_700_000_100_000,
                root_path: "R".into(),
                total_size: 10,
                file_count: 1,
                dir_count: 0,
                scan_duration_ms: 1,
                skipped_count: 0,
                entries: vec![EntryToWrite {
                    path: "R".into(),
                    size: 10,
                    file_count: 1,
                    dir_count: 0,
                }],
            },
            &SnapshotExtras {
                volume: Some(VolumeSpace {
                    total: 1000,
                    free: 400,
                }),
                large_files: vec![LargeFileToWrite {
                    dir: "R".into(),
                    name: "big.bin".into(),
                    size: 10,
                    modified_at_ms: None,
                }],
                scan_method: Some("index".into()),
            },
        )
        .unwrap();
    assert_eq!(
        storage.get_snapshot(id).unwrap().unwrap().scan_method,
        "index"
    );
    let series = storage.volume_series("R", 10).unwrap();
    assert_eq!(
        series.len(),
        1,
        "the upgraded snapshot has no volume figures"
    );
    assert_eq!(series[0].snapshot_id, id);
    assert_eq!(series[0].space.free, 400);
    assert_eq!(
        storage.largest_files(id, "R", 10).unwrap()[0].name,
        "big.bin"
    );
}

/// Native-separator child key, matching how the scanner stores paths.
fn child(parent: &str, name: &str) -> String {
    std::path::Path::new(parent)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn v2_database_with_shared_paths_is_rebuilt_on_interned_paths() {
    let td = TempDir::new().unwrap();
    let data_dir = td.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let (a, b, c) = (child("R", "a"), child("R", "b"), child("R", "c"));
    {
        // A v2 database: the v1 schema plus the meta table, two snapshots of
        // root R. Snapshot 2 repeats R, a, b and adds c.
        let conn = Connection::open(db_path(&data_dir)).unwrap();
        conn.execute_batch(V1_SQL).unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        for (id, created_at) in [(1, 1_700_000_000_000_i64), (2, 1_700_000_060_000)] {
            conn.execute(
                "INSERT INTO snapshots \
                 (id, created_at, root_path, total_size, file_count, dir_count, scan_duration_ms) \
                 VALUES (?1, ?2, 'R', 0, 0, 0, 1)",
                rusqlite::params![id, created_at],
            )
            .unwrap();
        }
        let rows = [
            (1, "R", 300),
            (1, a.as_str(), 100),
            (1, b.as_str(), 200),
            (2, "R", 1000),
            (2, a.as_str(), 150),
            (2, b.as_str(), 200),
            (2, c.as_str(), 650),
        ];
        for (snapshot_id, path, size) in rows {
            conn.execute(
                "INSERT INTO entries (snapshot_id, path, size, file_count, dir_count) \
                 VALUES (?1, ?2, ?3, 1, 0)",
                rusqlite::params![snapshot_id, path, size],
            )
            .unwrap();
        }
        conn.pragma_update(None, "user_version", 2).unwrap();
    }

    let storage = Storage::open(&data_dir).unwrap();
    assert_eq!(
        schema_version(storage.connection()).unwrap(),
        latest_version()
    );

    // Each distinct path is stored once; per-snapshot row counts are kept.
    assert_eq!(storage.path_count().unwrap(), 4);
    assert_eq!(storage.snapshot_entries_count(1).unwrap(), 3);
    assert_eq!(storage.snapshot_entries_count(2).unwrap(), 4);

    // The old path index went away with the old table.
    let old_index: i64 = storage
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_entries_path'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old_index, 0);

    // Every read path returns the migrated data.
    assert_eq!(storage.get_entry(2, &c).unwrap().unwrap().size, 650);
    assert!(storage.get_entry(1, &c).unwrap().is_none());
    let mut kids: Vec<(String, u64)> = storage
        .get_direct_children(2, "R")
        .unwrap()
        .into_iter()
        .map(|e| (e.path, e.size))
        .collect();
    kids.sort();
    assert_eq!(
        kids,
        vec![(a.clone(), 150), (b.clone(), 200), (c.clone(), 650)]
    );
    let series = storage.get_history_series("R", &c, 10).unwrap();
    assert_eq!(
        series,
        vec![(1, 1_700_000_000_000, 0), (2, 1_700_000_060_000, 650)]
    );
}
