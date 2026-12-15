use diskdrift::{
    index::{DirectFiles, Page},
    scanner::{scan, ScanMethodChoice, ScanOptions},
};
use std::fs;

#[test]
fn page_is_a_borrowed_bounded_view() {
    let xs = [10, 20, 30, 40];
    let p = Page::new(1, Some(2)).unwrap();
    assert_eq!(p.view(&xs), &[20, 30]);
    assert!(std::ptr::eq(p.view(&xs), &xs[1..3]));
    assert!(Page::new(usize::MAX, None).unwrap().view(&xs).is_empty());
    assert!(Page::new(0, Some(501)).is_err());
    assert!(Page::new(0, Some(0)).is_err());
}

#[test]
fn direct_and_recursive_rankings_are_distinct() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/big"), [1; 1000]).unwrap();
    for n in 0..25 {
        fs::write(root.join(format!("f{n}")), vec![1; n]).unwrap();
    }
    let result = scan(
        &ScanOptions {
            root: root.into(),
            exclude: None,
            max_depth: None,
            method: ScanMethodChoice::Walk,
        },
        &mut |_| {},
    )
    .unwrap();
    let view: &DirectFiles = &result.direct;
    let list = view.get(root).unwrap();
    assert_eq!(list.len(), 16);
    assert_eq!(list[0].size, 24);
    assert_eq!(list[15].size, 9);
    assert_eq!(result.largest_files[0].name, "big");
    assert_eq!(result.summary.total_size, 1300);
}

#[test]
fn repeated_paths_are_verified_before_reusing_ids() {
    use diskdrift::storage::{
        models::{EntryToWrite, NewSnapshot, SnapshotExtras},
        Storage,
    };
    let tmp = tempfile::tempdir().unwrap();
    let mut store = Storage::init(tmp.path()).unwrap();
    let mut input = NewSnapshot {
        root_path: "test".into(),
        created_at_ms: 10,
        total_size: 0,
        file_count: 0,
        dir_count: 300,
        scan_duration_ms: 0,
        skipped_count: 0,
        entries: (0..300)
            .map(|i| EntryToWrite {
                path: format!("d{i}"),
                size: i,
                file_count: 0,
                dir_count: 0,
            })
            .collect(),
    };
    let extras = SnapshotExtras::default();
    store.save_snapshot_with(&input, &extras).unwrap();
    input.entries.swap(190, 191);
    input.entries[193].path = "new".into();
    input.created_at_ms += 1;
    let id = store.save_snapshot_with(&input, &extras).unwrap();
    for entry in &input.entries {
        assert_eq!(
            store.get_entry(id, &entry.path).unwrap().unwrap().size,
            entry.size
        );
    }
    assert!(store.get_entry(id, "d193").unwrap().is_none());
    let first = store.history_window("test", None, 1).unwrap();
    let second = store.history_window("test", Some(first[0].id), 1).unwrap();
    assert_eq!((first[0].id, second[0].id), (2, 1));
    assert!(store
        .history_window("test", Some(second[0].id), 1)
        .unwrap()
        .is_empty());
}
