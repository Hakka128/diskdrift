//! The data behind the Overview page.
//!
//! One call builds everything the page shows — database status, the tracked
//! roots, and the comparison for the selected root over the requested window —
//! straight from the library's read API. Nothing here renders text or parses
//! CLI output: the comparison is the same `JsonDiffReportV1` document that
//! `diskdrift diff --json` prints.

use std::path::Path;

use chrono::{DateTime, Utc};
use diskdrift::config;
use diskdrift::diff;
use diskdrift::error::Result;
use diskdrift::json::{JsonDiffReportV1, JsonStatusReportV1};
use diskdrift::snapshot::service::StatusReport;

use crate::choice::{self, Choice};
use diskdrift::storage::models::SnapshotRecord;
use diskdrift::storage::Storage;
use serde::Serialize;

/// The per-snapshot chart shows at most this many steps (the newest ones).
pub const MAX_STEPS: usize = 14;

/// Everything the Overview page needs, in one document.
#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    /// Same document as `diskdrift status --json`.
    pub status: JsonStatusReportV1,
    /// Every tracked root, most recently snapshotted first.
    pub roots: Vec<RootSummary>,
    /// The selected root; `None` when there are no snapshots at all.
    pub current: Option<RootOverview>,
}

/// One tracked root, for the root switcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootSummary {
    pub root: String,
    pub snapshot_count: u64,
    pub latest: SnapshotDetail,
}

/// The selected root and what changed in it.
#[derive(Debug, Clone, Serialize)]
pub struct RootOverview {
    pub root: String,
    pub snapshot_count: u64,
    pub latest: SnapshotDetail,
    /// `None` when there is nothing to compare yet: a single snapshot, or a
    /// single one read the way the latest was (see `method_changed`).
    pub comparison: Option<Comparison>,
    /// The latest snapshot is the first read this way ("walk" or "index")
    /// after earlier ones read the other way, so it is not compared with them.
    pub method_changed: bool,
    /// How the latest snapshot was read: "walk" or "index".
    pub latest_method: String,
}

/// What changed in the selected root over the requested window.
#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    /// Same document as `diskdrift diff --json` for this root. `diff.since`,
    /// present when a time window chose the pair, tells whether the recorded
    /// history is shorter than the window (`used_earliest`); it is absent for
    /// a hand-picked pair.
    pub diff: JsonDiffReportV1,
    /// The change each snapshot brought compared with the one before it,
    /// oldest first, for the snapshots after `diff.before` up to `diff.after`.
    /// Capped to the newest [`MAX_STEPS`].
    pub steps: Vec<Step>,
    /// How many steps the window holds before capping.
    pub total_steps: usize,
    /// The two snapshots were read different ways (walk, volume index): a
    /// hand-picked pair; their difference includes how each counts.
    pub read_differently: bool,
}

/// One snapshot and its change from the previous snapshot of the same root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
    pub size_bytes: u64,
    pub delta_bytes: i128,
}

/// One snapshot row, with the scan facts the page footer shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SnapshotDetail {
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
    pub total_size_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub scan_duration_ms: u64,
    pub skipped_count: u64,
}

/// Build the overview for `wanted_root` (or, when it is `None` or no longer
/// tracked, the most recently snapshotted root) for the chosen comparison: a
/// time window, or a hand-picked pair of snapshots.
///
/// Read-only in spirit: like `diskdrift status`, it never creates a database
/// that does not exist yet.
pub fn build(
    data_dir: &Path,
    wanted_root: Option<&str>,
    choice: impl Into<Choice>,
) -> Result<Overview> {
    let choice = choice.into();
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        let status = StatusReport {
            initialized: false,
            data_dir: data_dir.to_path_buf(),
            db_path: config::db_path(data_dir),
            db_size: 0,
            snapshot_count: 0,
            earliest: None,
            latest: None,
        };
        return Ok(Overview {
            status: JsonStatusReportV1::build(&status),
            roots: Vec::new(),
            current: None,
        });
    };

    // Oldest first (ascending id).
    let snapshots = storage.list_snapshots()?;
    let status = StatusReport {
        initialized: true,
        data_dir: data_dir.to_path_buf(),
        db_path: storage.database_path(),
        db_size: storage.database_size(),
        snapshot_count: snapshots.len() as i64,
        earliest: snapshots.first().cloned(),
        latest: snapshots.last().cloned(),
    };
    let roots = summarize_roots(&snapshots);

    let selected = wanted_root
        .and_then(|wanted| roots.iter().find(|r| r.root == wanted))
        .or_else(|| roots.first());
    let current = match selected {
        Some(summary) => {
            let (method_changed, latest_method) = method_change(&snapshots, &summary.root);
            Some(RootOverview {
                root: summary.root.clone(),
                snapshot_count: summary.snapshot_count,
                latest: summary.latest.clone(),
                comparison: compare(&storage, &snapshots, &summary.root, choice)?,
                method_changed,
                latest_method,
            })
        }
        None => None,
    };

    Ok(Overview {
        status: JsonStatusReportV1::build(&status),
        roots,
        current,
    })
}

/// Whether `root`'s latest snapshot is the only one read its way while
/// earlier ones exist, and that way.
fn method_change(snapshots: &[SnapshotRecord], root: &str) -> (bool, String) {
    let of_root: Vec<&SnapshotRecord> = snapshots.iter().filter(|s| s.root_path == root).collect();
    let Some(latest) = of_root.last() else {
        return (false, "walk".to_string());
    };
    let same = of_root
        .iter()
        .filter(|s| s.scan_method == latest.scan_method)
        .count();
    (of_root.len() > 1 && same == 1, latest.scan_method.clone())
}

fn compare(
    storage: &Storage,
    snapshots: &[SnapshotRecord],
    root: &str,
    choice: Choice,
) -> Result<Option<Comparison>> {
    // A single snapshot of this root: not an error, just nothing to compare.
    let Some(pair) = choice::select(storage, root, choice)? else {
        return Ok(None);
    };
    let diff = diff::compute_pair(storage, &pair, root)?;

    let mut steps = steps_between(snapshots, root, pair.before.id, pair.after.id);
    let total_steps = steps.len();
    if total_steps > MAX_STEPS {
        steps.drain(..total_steps - MAX_STEPS);
    }

    Ok(Some(Comparison {
        diff: JsonDiffReportV1::build(&diff),
        steps,
        total_steps,
        read_differently: pair.before.scan_method != pair.after.scan_method,
    }))
}

/// Group snapshots (ascending id) by root; most recently snapshotted first.
pub(crate) fn summarize_roots(snapshots: &[SnapshotRecord]) -> Vec<RootSummary> {
    let mut roots: Vec<RootSummary> = Vec::new();
    for snapshot in snapshots {
        match roots.iter_mut().find(|r| r.root == snapshot.root_path) {
            Some(existing) => {
                existing.snapshot_count += 1;
                // Ascending input: the last one seen is the root's latest.
                existing.latest = detail(snapshot);
            }
            None => roots.push(RootSummary {
                root: snapshot.root_path.clone(),
                snapshot_count: 1,
                latest: detail(snapshot),
            }),
        }
    }
    roots.sort_by_key(|r| std::cmp::Reverse(r.latest.snapshot_id));
    roots
}

/// One step per snapshot of `root` in `(before_id, after_id]`, oldest first,
/// among the snapshots read the way `after_id` was: each step against the
/// previous one read the same way, as the total is.
fn steps_between(
    snapshots: &[SnapshotRecord],
    root: &str,
    before_id: i64,
    after_id: i64,
) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut previous: Option<&SnapshotRecord> = None;
    let method = snapshots
        .iter()
        .find(|s| s.id == after_id)
        .map(|s| s.scan_method.as_str());
    let in_window = snapshots.iter().filter(|s| {
        s.root_path == root
            && s.id >= before_id
            && s.id <= after_id
            && Some(s.scan_method.as_str()) == method
    });
    for snapshot in in_window {
        if let Some(prev) = previous {
            steps.push(Step {
                snapshot_id: snapshot.id,
                created_at: rfc3339_utc(snapshot.created_at_ms),
                size_bytes: snapshot.total_size_u64(),
                delta_bytes: diff::signed_delta(prev.total_size_u64(), snapshot.total_size_u64()),
            });
        }
        previous = Some(snapshot);
    }
    steps
}

fn detail(snapshot: &SnapshotRecord) -> SnapshotDetail {
    SnapshotDetail {
        snapshot_id: snapshot.id,
        created_at: rfc3339_utc(snapshot.created_at_ms),
        total_size_bytes: snapshot.total_size_u64(),
        file_count: snapshot.file_count_u64(),
        dir_count: snapshot.dir_count_u64(),
        scan_duration_ms: snapshot.scan_duration_ms_u64(),
        skipped_count: snapshot.skipped_count_u64(),
    }
}

/// Same convention as the library's JSON API: RFC3339 in UTC.
pub(crate) fn rfc3339_utc(ms: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ms) {
        Some(dt) => dt.to_rfc3339(),
        None => "1970-01-01T00:00:00Z".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::json::JsonStateV1;
    use diskdrift::since::DurationSecs;
    use diskdrift::storage::models::{EntryToWrite, NewSnapshot};
    use tempfile::TempDir;

    const HOUR_MS: i64 = 3_600_000;
    const DAY_MS: i64 = 24 * HOUR_MS;
    /// 2026-12-01T09:00:00Z.
    const T0: i64 = 1_796_115_600_000;

    const DAY: DurationSecs = DurationSecs(86_400);
    const WEEK: DurationSecs = DurationSecs(7 * 86_400);

    fn child(root: &str, name: &str) -> String {
        Path::new(root).join(name).to_string_lossy().into_owned()
    }

    /// Save a snapshot of `root` whose direct children have the given sizes.
    fn save(
        storage: &mut Storage,
        root: &str,
        created_at_ms: i64,
        children: &[(&str, u64)],
    ) -> i64 {
        let total: u64 = children.iter().map(|(_, size)| size).sum();
        let mut entries = vec![EntryToWrite {
            path: root.to_string(),
            size: total,
            file_count: children.len() as u64,
            dir_count: children.len() as u64,
        }];
        entries.extend(children.iter().map(|(name, size)| EntryToWrite {
            path: child(root, name),
            size: *size,
            file_count: 1,
            dir_count: 0,
        }));
        storage
            .save_snapshot(&NewSnapshot {
                created_at_ms,
                root_path: root.to_string(),
                total_size: total,
                file_count: children.len() as u64,
                dir_count: children.len() as u64,
                scan_duration_ms: 1_234,
                skipped_count: 2,
                entries,
            })
            .unwrap()
    }

    fn comparison(overview: &Overview) -> &Comparison {
        overview
            .current
            .as_ref()
            .expect("a root is selected")
            .comparison
            .as_ref()
            .expect("there is something to compare")
    }

    #[test]
    fn missing_database_is_reported_and_never_created() {
        let td = TempDir::new().unwrap();
        let overview = build(td.path(), None, WEEK).unwrap();
        assert!(!overview.status.initialized);
        assert_eq!(overview.status.snapshot_count, 0);
        assert!(overview.roots.is_empty());
        assert!(overview.current.is_none());
        assert!(!config::db_path(td.path()).exists());
    }

    #[test]
    fn database_without_snapshots_has_no_current_root() {
        let td = TempDir::new().unwrap();
        Storage::init(td.path()).unwrap();
        let overview = build(td.path(), None, WEEK).unwrap();
        assert!(overview.status.initialized);
        assert_eq!(overview.status.snapshot_count, 0);
        assert!(overview.roots.is_empty());
        assert!(overview.current.is_none());
    }

    #[test]
    fn single_snapshot_has_details_but_nothing_to_compare() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R", T0, &[("a", 100), ("b", 50)]);

        let overview = build(td.path(), None, WEEK).unwrap();
        let current = overview.current.expect("a root is selected");
        assert_eq!(current.root, "R");
        assert_eq!(current.snapshot_count, 1);
        assert!(current.comparison.is_none());
        assert_eq!(
            current.latest,
            SnapshotDetail {
                snapshot_id: 1,
                created_at: "2026-12-01T09:00:00+00:00".to_string(),
                total_size_bytes: 150,
                file_count: 2,
                dir_count: 2,
                scan_duration_ms: 1_234,
                skipped_count: 2,
            }
        );
        assert_eq!(overview.status.snapshot_count, 1);
        assert!(!current.method_changed);
        assert_eq!(current.latest_method, "walk");
    }

    #[test]
    fn the_first_index_read_after_walks_is_not_compared() {
        use diskdrift::storage::models::SnapshotExtras;
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R", T0, &[("a", 100)]);
        save(&mut storage, "R", T0 + DAY_MS, &[("a", 110)]);
        let index_read = |storage: &mut Storage, at: i64, size: u64| {
            storage
                .save_snapshot_with(
                    &NewSnapshot {
                        created_at_ms: at,
                        root_path: "R".into(),
                        total_size: size,
                        file_count: 1,
                        dir_count: 1,
                        scan_duration_ms: 4_900,
                        skipped_count: 0,
                        entries: vec![EntryToWrite {
                            path: "R".into(),
                            size,
                            file_count: 1,
                            dir_count: 1,
                        }],
                    },
                    &SnapshotExtras {
                        scan_method: Some("index".into()),
                        ..SnapshotExtras::default()
                    },
                )
                .unwrap()
        };
        index_read(&mut storage, T0 + 2 * DAY_MS, 125);

        let current = build(td.path(), None, WEEK).unwrap().current.unwrap();
        assert!(current.comparison.is_none(), "not compared with the walks");
        assert!(current.method_changed);
        assert_eq!(current.latest_method, "index");

        index_read(&mut storage, T0 + 3 * DAY_MS, 130);
        let current = build(td.path(), None, WEEK).unwrap().current.unwrap();
        assert!(!current.method_changed);
        let diff = &current.comparison.expect("two index reads").diff;
        assert_eq!(diff.delta_bytes, 5);
    }

    #[test]
    fn window_selects_the_pair_and_lists_each_step() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        // Daily snapshots; `a` grows by 10 a day, `b` is removed on day 3,
        // `c` appears on day 4.
        save(&mut storage, "R", T0, &[("a", 100), ("b", 40)]); // #1
        save(&mut storage, "R", T0 + DAY_MS, &[("a", 110), ("b", 40)]); // #2
        save(&mut storage, "R", T0 + 2 * DAY_MS, &[("a", 120), ("b", 40)]); // #3
        save(&mut storage, "R", T0 + 3 * DAY_MS, &[("a", 130)]); // #4
        save(&mut storage, "R", T0 + 4 * DAY_MS, &[("a", 140), ("c", 5)]); // #5

        // Two days back from #5 lands exactly on #3.
        let overview = build(td.path(), None, DurationSecs(2 * 86_400)).unwrap();
        let cmp = comparison(&overview);
        assert_eq!(cmp.diff.root, "R");
        assert_eq!(cmp.diff.before.snapshot_id, 3);
        assert_eq!(cmp.diff.after.snapshot_id, 5);
        assert_eq!(cmp.diff.total_before_bytes, 160);
        assert_eq!(cmp.diff.total_after_bytes, 145);
        assert_eq!(cmp.diff.delta_bytes, -15);
        assert!(!cmp.diff.since.as_ref().unwrap().used_earliest);

        let grew: Vec<_> = cmp
            .diff
            .grew
            .iter()
            .map(|e| (e.path.clone(), e.delta_bytes, e.state))
            .collect();
        assert_eq!(
            grew,
            vec![
                (child("R", "a"), 20, JsonStateV1::Changed),
                (child("R", "c"), 5, JsonStateV1::Added),
            ]
        );
        let shrank: Vec<_> = cmp
            .diff
            .shrank
            .iter()
            .map(|e| (e.path.clone(), e.delta_bytes, e.state))
            .collect();
        assert_eq!(shrank, vec![(child("R", "b"), -40, JsonStateV1::Removed)]);

        // One step per snapshot after `before`, each against its predecessor.
        assert_eq!(cmp.total_steps, 2);
        let steps: Vec<_> = cmp
            .steps
            .iter()
            .map(|s| (s.snapshot_id, s.size_bytes, s.delta_bytes))
            .collect();
        assert_eq!(steps, vec![(4, 130, -30), (5, 145, 15)]);
        // The steps add up to the window's total change.
        let sum: i128 = cmp.steps.iter().map(|s| s.delta_bytes).sum();
        assert_eq!(sum, cmp.diff.delta_bytes);
    }

    #[test]
    fn history_shorter_than_the_window_is_flagged() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R", T0, &[("a", 100)]);
        save(&mut storage, "R", T0 + HOUR_MS, &[("a", 300)]);

        let overview = build(td.path(), None, WEEK).unwrap();
        let cmp = comparison(&overview);
        assert_eq!(cmp.diff.before.snapshot_id, 1);
        assert_eq!(cmp.diff.after.snapshot_id, 2);
        let since = cmp.diff.since.as_ref().expect("since info present");
        assert!(since.used_earliest);
        assert_eq!(since.requested_seconds, 7 * 86_400);
        assert_eq!(cmp.steps.len(), 1);
        assert_eq!(cmp.steps[0].delta_bytes, 200);
    }

    #[test]
    fn steps_are_capped_to_the_newest_ones() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        // 20 hourly snapshots growing by 1 each: 19 steps inside a 1-day window.
        for i in 0..20u64 {
            save(
                &mut storage,
                "R",
                T0 + i as i64 * HOUR_MS,
                &[("a", 100 + i)],
            );
        }

        let overview = build(td.path(), None, DAY).unwrap();
        let cmp = comparison(&overview);
        assert_eq!(cmp.diff.before.snapshot_id, 1);
        assert_eq!(cmp.diff.after.snapshot_id, 20);
        assert_eq!(cmp.total_steps, 19);
        assert_eq!(cmp.steps.len(), MAX_STEPS);
        assert_eq!(cmp.steps.first().unwrap().snapshot_id, 7);
        assert_eq!(cmp.steps.last().unwrap().snapshot_id, 20);
        assert!(cmp.steps.iter().all(|s| s.delta_bytes == 1));
    }

    #[test]
    fn roots_are_listed_newest_first_and_never_mixed() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R1", T0, &[("a", 100)]); // #1
        save(&mut storage, "R2", T0 + HOUR_MS, &[("x", 7)]); // #2
        save(&mut storage, "R1", T0 + 2 * HOUR_MS, &[("a", 150)]); // #3
        save(&mut storage, "R2", T0 + 3 * HOUR_MS, &[("x", 9)]); // #4

        // Default: the most recently snapshotted root.
        let overview = build(td.path(), None, WEEK).unwrap();
        let listed: Vec<_> = overview
            .roots
            .iter()
            .map(|r| (r.root.as_str(), r.snapshot_count, r.latest.snapshot_id))
            .collect();
        assert_eq!(listed, vec![("R2", 2, 4), ("R1", 2, 3)]);
        assert_eq!(overview.status.snapshot_count, 4);
        let cmp = comparison(&overview);
        assert_eq!(cmp.diff.root, "R2");
        assert_eq!(
            (cmp.diff.before.snapshot_id, cmp.diff.after.snapshot_id),
            (2, 4)
        );
        assert_eq!(cmp.diff.delta_bytes, 2);

        // Asking for the other root compares it against itself only.
        let overview = build(td.path(), Some("R1"), WEEK).unwrap();
        let current = overview.current.as_ref().unwrap();
        assert_eq!(current.root, "R1");
        assert_eq!(current.latest.snapshot_id, 3);
        let cmp = comparison(&overview);
        assert_eq!(
            (cmp.diff.before.snapshot_id, cmp.diff.after.snapshot_id),
            (1, 3)
        );
        assert_eq!(cmp.diff.delta_bytes, 50);
        let steps: Vec<_> = cmp.steps.iter().map(|s| s.snapshot_id).collect();
        assert_eq!(steps, vec![3]);
    }

    /// A snapshot of `root` of `size` bytes, read `method`.
    fn save_read(
        storage: &mut Storage,
        root: &str,
        created_at_ms: i64,
        size: u64,
        method: &str,
    ) -> i64 {
        storage
            .save_snapshot_with(
                &NewSnapshot {
                    created_at_ms,
                    root_path: root.to_string(),
                    total_size: size,
                    file_count: 1,
                    dir_count: 0,
                    scan_duration_ms: 1,
                    skipped_count: 0,
                    entries: vec![EntryToWrite {
                        path: root.to_string(),
                        size,
                        file_count: 1,
                        dir_count: 0,
                    }],
                },
                &diskdrift::storage::models::SnapshotExtras {
                    scan_method: Some(method.to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
    }

    #[test]
    fn steps_chain_only_snapshots_read_the_same_way() {
        // Audit 05: walk 100, index 175, walk 101.
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        let day = 24 * HOUR_MS;
        let walk = save_read(&mut storage, "R", T0, 100, "walk");
        let index = save_read(&mut storage, "R", T0 + 8 * day, 175, "index");
        save_read(&mut storage, "R", T0 + 9 * day, 101, "walk");
        drop(storage);

        let overview = build(td.path(), Some("R"), DurationSecs(30 * 86_400)).unwrap();
        let c = comparison(&overview);
        assert_eq!(c.diff.delta_bytes, 1);
        let steps: Vec<i128> = c.steps.iter().map(|s| s.delta_bytes).collect();
        assert_eq!(steps, vec![1], "not +75 then -74");
        assert!(!c.read_differently);

        // Picked by hand across the two ways: compared, and said so.
        let picked = Choice {
            window: DurationSecs(30 * 86_400),
            pair: Some((walk, index)),
        };
        let overview = build(td.path(), Some("R"), picked).unwrap();
        let c = comparison(&overview);
        assert_eq!(c.diff.delta_bytes, 75);
        assert!(c.read_differently);
    }

    #[test]
    fn unknown_wanted_root_falls_back_to_the_latest() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R1", T0, &[("a", 100)]);
        save(&mut storage, "R2", T0 + HOUR_MS, &[("x", 7)]);

        let overview = build(td.path(), Some("gone"), WEEK).unwrap();
        assert_eq!(overview.current.unwrap().root, "R2");
    }
}
