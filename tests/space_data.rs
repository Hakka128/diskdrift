//! What schema v4 adds to a snapshot: the volume's size and free space, and
//! the largest files. Stored by a real scan, read back, and cleaned up with
//! the snapshot.

use std::fs;
use std::path::Path;

use diskdrift::scanner::LARGEST_FILES;
use diskdrift::snapshot::service::SnapshotService;
use diskdrift::storage::models::{
    EntryToWrite, LargeFileToWrite, NewSnapshot, SnapshotExtras, VolumeSpace,
};
use diskdrift::storage::Storage;
use tempfile::TempDir;

fn write(root: &Path, rel: &str, bytes: usize) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![7u8; bytes]).unwrap();
}

#[test]
fn a_snapshot_records_its_largest_files_and_the_volume() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    write(&root, "videos/film.mkv", 9_000);
    write(&root, "downloads/setup.iso", 7_000);
    write(&root, "downloads/notes.txt", 10);
    write(&root, "app/cache/blob.bin", 8_000);
    write(&root, "empty.txt", 0);

    let mut service = SnapshotService::new(td.path().join("data")).unwrap();
    let outcome = service.run_snapshot(&root, &mut |_| {}).unwrap();
    let root_key = outcome.root_path.to_string_lossy().into_owned();
    let storage = Storage::open(&td.path().join("data")).unwrap();

    let files = storage
        .largest_files(outcome.snapshot_id, &root_key, 10)
        .unwrap();
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["film.mkv", "blob.bin", "setup.iso", "notes.txt"],
        "no empty files"
    );
    assert!(files[0].dir.ends_with("videos"), "{:?}", files[0]);
    assert_eq!(files[0].size, 9_000);
    assert!(files[0].modified_at_ms.is_some());

    // Limited to a subtree, and to a count.
    let downloads = Path::new(&root_key).join("downloads");
    let under = storage
        .largest_files(outcome.snapshot_id, &downloads.to_string_lossy(), 10)
        .unwrap();
    let names: Vec<&str> = under.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["setup.iso", "notes.txt"]);
    assert_eq!(
        storage
            .largest_files(outcome.snapshot_id, &root_key, 2)
            .unwrap()
            .len(),
        2
    );

    let series = storage.volume_series(&root_key, 10).unwrap();
    if cfg!(windows) {
        assert_eq!(series.len(), 1);
        let space = series[0].space;
        assert!(space.total > 0 && space.free <= space.total, "{space:?}");
    } else {
        assert!(series.is_empty(), "no volume figures off Windows yet");
    }
}

#[test]
fn a_scan_keeps_only_the_largest_files() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    for i in 0..(LARGEST_FILES + 20) {
        write(&root, &format!("d{}/f{i}.bin", i % 7), i + 1);
    }
    let result = diskdrift::scanner::scan(
        &diskdrift::scanner::ScanOptions {
            root: root.clone(),
            exclude: None,
            max_depth: None,
        },
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(result.largest_files.len(), LARGEST_FILES);
    let sizes: Vec<u64> = result.largest_files.iter().map(|f| f.size).collect();
    assert_eq!(sizes[0], (LARGEST_FILES + 20) as u64);
    assert!(sizes.windows(2).all(|w| w[0] >= w[1]), "biggest first");
    assert_eq!(*sizes.last().unwrap(), 21, "the 20 smallest were dropped");
}

#[test]
fn deleting_a_snapshot_takes_its_files_and_keeps_shared_paths() {
    let td = TempDir::new().unwrap();
    let mut storage = Storage::init(td.path()).unwrap();
    let snapshot = |created_at_ms: i64| NewSnapshot {
        created_at_ms,
        root_path: "R".into(),
        total_size: 30,
        file_count: 2,
        dir_count: 1,
        scan_duration_ms: 1,
        skipped_count: 0,
        entries: vec![
            EntryToWrite {
                path: "R".into(),
                size: 30,
                file_count: 2,
                dir_count: 1,
            },
            EntryToWrite {
                path: "R/a".into(),
                size: 20,
                file_count: 1,
                dir_count: 0,
            },
        ],
    };
    let extras = |free: u64| SnapshotExtras {
        volume: Some(VolumeSpace { total: 100, free }),
        large_files: vec![LargeFileToWrite {
            dir: "R/a".into(),
            name: "x.bin".into(),
            size: 20,
            modified_at_ms: Some(5),
        }],
    };
    let old = storage
        .save_snapshot_with(&snapshot(1_000), &extras(60))
        .unwrap();
    let new = storage
        .save_snapshot_with(&snapshot(2_000), &extras(50))
        .unwrap();

    storage.delete_snapshots(&[old]).unwrap();
    assert!(storage.largest_files(old, "R", 10).unwrap().is_empty());
    let kept = storage.largest_files(new, "R", 10).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].dir, "R/a");
    let series = storage.volume_series("R", 10).unwrap();
    assert_eq!(series.len(), 1);
    assert_eq!(series[0].space.free, 50);
}
