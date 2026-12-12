//! Snapshots read differently (directory walk vs. NTFS volume index) are not
//! compared: the index also counts folders a walk cannot open, so a pair
//! across methods would report their size as growth.

use diskdrift::diff::{select_pair_for_root, DiffSelection};
use diskdrift::error::DiskDriftError;
use diskdrift::since::DurationSecs;
use diskdrift::storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras};
use diskdrift::storage::Storage;
use tempfile::TempDir;

const T0: i64 = 1_796_115_600_000;
const DAY_MS: i64 = 86_400_000;
const WEEK: DurationSecs = DurationSecs(7 * 86_400);

fn save(storage: &mut Storage, day: i64, method: Option<&str>, size: u64) -> i64 {
    storage
        .save_snapshot_with(
            &NewSnapshot {
                created_at_ms: T0 + day * DAY_MS,
                root_path: "R".into(),
                total_size: size,
                file_count: 1,
                dir_count: 0,
                scan_duration_ms: 1,
                skipped_count: 0,
                entries: vec![EntryToWrite {
                    path: "R".into(),
                    size,
                    file_count: 1,
                    dir_count: 0,
                }],
            },
            &SnapshotExtras {
                scan_method: method.map(str::to_string),
                ..SnapshotExtras::default()
            },
        )
        .unwrap()
}

fn ids(storage: &Storage, selection: DiffSelection) -> Result<(i64, i64), DiskDriftError> {
    select_pair_for_root(storage, "R", selection).map(|p| (p.before.id, p.after.id))
}

#[test]
fn a_switch_of_method_starts_the_comparison_over() {
    let td = TempDir::new().unwrap();
    let mut storage = Storage::init(td.path()).unwrap();
    // Two walks (one from before schema v5), then the first index read,
    // which also sees 11 units of folders the walks could not open.
    let w1 = save(&mut storage, 0, None, 100);
    let w2 = save(&mut storage, 1, Some("walk"), 101);
    let i1 = save(&mut storage, 2, Some("index"), 112);

    let since = DiffSelection::Since { duration: WEEK };
    assert!(matches!(
        ids(&storage, DiffSelection::Default),
        Err(DiskDriftError::ScanMethodChanged { .. })
    ));
    assert!(matches!(
        ids(&storage, since),
        Err(DiskDriftError::ScanMethodChanged { .. })
    ));
    // A pair picked by hand is still compared.
    assert_eq!(
        ids(&storage, DiffSelection::Explicit { from: w1, to: i1 }).unwrap(),
        (w1, i1)
    );
    // The history shows the latest method's snapshots only...
    let series = storage.get_history_series("R", "R", 10).unwrap();
    assert_eq!(series.iter().map(|p| p.0).collect::<Vec<_>>(), [i1]);
    // ...and a range that ends on a walk shows the walks.
    let walks = storage
        .get_history_series_between("R", "R", w1, w2, 10)
        .unwrap();
    assert_eq!(
        walks.iter().map(|p| (p.0, p.2)).collect::<Vec<_>>(),
        [(w1, 100), (w2, 101)]
    );

    // From the second index read on, the index reads are compared.
    let i2 = save(&mut storage, 3, Some("index"), 113);
    assert_eq!(ids(&storage, DiffSelection::Default).unwrap(), (i1, i2));
    let pair = select_pair_for_root(&storage, "R", since).unwrap();
    assert_eq!((pair.before.id, pair.after.id), (i1, i2));
    assert!(pair.since.unwrap().used_earliest, "the walks are not used");
    let series = storage.get_history_series("R", "R", 10).unwrap();
    assert_eq!(series.iter().map(|p| p.0).collect::<Vec<_>>(), [i1, i2]);

    // A walk again (say the index could not be read): back to the walks.
    let w3 = save(&mut storage, 4, Some("walk"), 102);
    assert_eq!(ids(&storage, DiffSelection::Default).unwrap(), (w2, w3));
}

#[test]
fn a_single_snapshot_still_has_nothing_earlier() {
    let td = TempDir::new().unwrap();
    let mut storage = Storage::init(td.path()).unwrap();
    save(&mut storage, 0, Some("index"), 1);
    assert!(matches!(
        ids(&storage, DiffSelection::Since { duration: WEEK }),
        Err(DiskDriftError::NoEarlierSnapshot { .. })
    ));
    assert!(matches!(
        ids(&storage, DiffSelection::Default),
        Err(DiskDriftError::NotEnoughSnapshots { count: 1, .. })
    ));
}
