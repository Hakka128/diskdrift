//! Reading the NTFS volume index must give what a walk gives. Windows only;
//! the comparison needs administrator rights (GitHub's Windows runners have
//! them) and is skipped without them.
#![cfg(windows)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use diskdrift::scanner::{
    scan, scan_with_index, ScanMethod, ScanMethodChoice, ScanOptions, ScanResult, VolumeIndex,
    DIR_LARGEST_MIN_BYTES,
};
use diskdrift::snapshot::service::SnapshotService;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

fn volume_of(path: &Path) -> String {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    format!(r"\\.\{}", &s[..2])
}

/// Whether this process may read the raw volume.
fn elevated(path: &Path) -> bool {
    fs::File::open(volume_of(path)).is_ok()
}

/// Make Windows write out what it caches for the volume, so the index on
/// disk shows the files this test just made.
fn flush_volume(path: &Path) {
    let vol = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(volume_of(path))
        .expect("open the volume for flushing");
    vol.sync_all().expect("flush the volume");
}

fn write(root: &Path, rel: &str, len: u64) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let f = fs::File::create(path).unwrap();
    f.set_len(len).unwrap();
}

/// A tree with the cases the two methods must agree on.
fn tree(root: &Path) {
    write(root, "big/huge.bin", DIR_LARGEST_MIN_BYTES + 1);
    for i in 1..=14u64 {
        write(root, &format!("big/small/s{i:02}.bin"), i * 10);
    }
    for i in 0..230u64 {
        write(root, &format!("many/d{}/f{i}.dat", i % 9), 1_000 + i);
    }
    write(root, "deep/a/b/c/d/e/f/g/h/leaf.txt", 77);
    write(root, "名前/文件 ünïcode.txt", 123);
    fs::create_dir_all(root.join("empty")).unwrap();
    write(root, "loose.txt", 5);
    // A second name for one file: both names count.
    fs::hard_link(root.join("loose.txt"), root.join("big/loose-link.txt")).unwrap();
    // Links are neither followed nor counted (when this account may make them).
    let _ = std::os::windows::fs::symlink_file(root.join("loose.txt"), root.join("sym.txt"));
    let _ = std::os::windows::fs::symlink_dir(root.join("big"), root.join("symdir"));
    let _ = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(root.join("junction"))
        .arg(root.join("many"))
        .output();
}

fn run(
    root: &Path,
    method: ScanMethodChoice,
    exclude: Option<PathBuf>,
    max_depth: Option<usize>,
) -> ScanResult {
    scan(
        &ScanOptions {
            root: root.to_path_buf(),
            exclude,
            max_depth,
            method,
        },
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{method:?} scan failed: {e}"))
}

type Dirs = BTreeMap<PathBuf, (u64, u64, u64)>;

fn dirs(r: &ScanResult) -> Dirs {
    r.entries
        .iter()
        .map(|e| {
            (
                e.path.clone(),
                (e.agg.total_size, e.agg.file_count, e.agg.dir_count),
            )
        })
        .collect()
}

fn files(r: &ScanResult) -> BTreeSet<(PathBuf, String, u64)> {
    r.largest_files
        .iter()
        .map(|f| (f.dir.clone(), f.name.clone(), f.size))
        .collect()
}

fn assert_same(walk: &ScanResult, index: &ScanResult) {
    assert_eq!(walk.method, ScanMethod::Walk);
    assert_eq!(index.method, ScanMethod::Index);
    assert_eq!(dirs(index), dirs(walk), "directories and their totals");
    assert_eq!(files(index), files(walk), "largest files");
    assert_eq!(index.summary.total_size, walk.summary.total_size);
    assert_eq!(index.summary.file_count, walk.summary.file_count);
    assert_eq!(index.summary.dir_count, walk.summary.dir_count);
    assert_eq!(index.entries.last().unwrap().path, index.root, "root last");
}

#[test]
fn the_index_reads_what_a_walk_reads() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    fs::create_dir_all(&root).unwrap();
    if !elevated(&root) {
        eprintln!("skipped: reading the volume index needs administrator rights");
        return;
    }
    tree(&root);
    flush_volume(&root);

    let walk = run(&root, ScanMethodChoice::Walk, None, None);
    let index = run(&root, ScanMethodChoice::Index, None, None);
    assert_same(&walk, &index);
    assert!(
        index.largest_files.iter().any(|f| f.name == "s06.bin"),
        "big's own list reaches into big/small"
    );
    assert!(
        index
            .largest_files
            .iter()
            .all(|f| f.modified_at_ms.is_some()),
        "modification times"
    );

    let exclude = Some(root.join("many"));
    assert_same(
        &run(&root, ScanMethodChoice::Walk, exclude.clone(), None),
        &run(&root, ScanMethodChoice::Index, exclude, None),
    );
    assert_same(
        &run(&root, ScanMethodChoice::Walk, None, Some(2)),
        &run(&root, ScanMethodChoice::Index, None, Some(2)),
    );
}

/// What the desktop app's elevated helper does (read a volume, save it), and
/// what the app then does with ordinary rights (load it, scan a root).
#[test]
fn an_index_saved_to_a_file_scans_like_a_walk() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    fs::create_dir_all(&root).unwrap();
    if !elevated(&root) {
        eprintln!("skipped: reading the volume index needs administrator rights");
        return;
    }
    tree(&root);
    flush_volume(&root);

    let file = td.path().join("volume.ddix");
    let read = VolumeIndex::read_volume(&root).unwrap();
    read.save(&file).unwrap();
    assert!(!td.path().join("volume.ddix.partial").exists());
    let index = VolumeIndex::load(&file).unwrap();
    assert_eq!(index.volume(), read.volume());
    assert_eq!(
        index.volume(),
        diskdrift::scanner::volume_of(&root).unwrap()
    );

    let opts = |exclude: Option<PathBuf>| ScanOptions {
        root: root.clone(),
        exclude,
        max_depth: None,
        method: ScanMethodChoice::Walk,
    };
    let from_index = scan_with_index(&opts(None), &index, None).unwrap();
    assert_same(&run(&root, ScanMethodChoice::Walk, None, None), &from_index);
    assert!(from_index.summary.elapsed >= index.read_duration());
    let exclude = Some(root.join("many"));
    assert_same(
        &run(&root, ScanMethodChoice::Walk, exclude.clone(), None),
        &scan_with_index(&opts(exclude), &index, None).unwrap(),
    );

    // A directory made after the volume was read is not in the index.
    let late = root.join("late");
    fs::create_dir_all(&late).unwrap();
    let late_opts = ScanOptions {
        root: late.clone(),
        ..opts(None)
    };
    assert!(scan_with_index(&late_opts, &index, None).is_err());

    // Through the snapshot service, as the app takes it.
    let mut service = SnapshotService::new(td.path().join("data")).unwrap();
    let outcome = service
        .run_snapshot_with_index(&root, &index, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(outcome.method, ScanMethod::Index);
    assert_eq!(outcome.total_size, from_index.summary.total_size);
}

#[test]
fn without_administrator_rights_auto_walks() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    write(&root, "a.txt", 3);
    if elevated(&root) || std::env::var_os(diskdrift::scanner::SCAN_METHOD_ENV).is_some() {
        eprintln!("skipped: this test is about a normal (not elevated) account");
        return;
    }
    let err = scan(
        &ScanOptions {
            root: root.clone(),
            exclude: None,
            max_depth: None,
            method: ScanMethodChoice::Index,
        },
        &mut |_| {},
    );
    assert!(err.is_err(), "the index cannot be read without rights");
    let auto = run(&root, ScanMethodChoice::Auto, None, None);
    assert_eq!(auto.method, ScanMethod::Walk);
    assert_eq!(auto.summary.total_size, 3);
}
