//! The data behind the drill-down page: one directory, and what changed
//! directly inside it between the two compared snapshots.
//!
//! The report is the same `JsonInspectReportV1` document that
//! `diskdrift inspect <path> --json` prints; the page adds the directory's
//! size at every snapshot in between for its bar chart.

use std::path::Path;

use diskdrift::error::{DiskDriftError, Result};
use diskdrift::inspect::{self, InspectReport};
use diskdrift::json::{JsonInspectReportV1, JsonSinceV1};
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::choice::{self, Choice};
use crate::overview::{rfc3339_utc, summarize_roots};

/// The size chart shows at most this many snapshots (the newest ones).
pub const MAX_POINTS: usize = 14;

/// How far back the size series is read. Far more than the chart can show;
/// it only bounds the query on a root with a very long history.
const SERIES_LIMIT: i64 = 10_000;

/// Everything the drill-down page needs.
#[derive(Debug, Clone, Serialize)]
pub struct Drill {
    pub root: String,
    /// The directory shown. This is `root` when the directory asked for lies
    /// outside the root or exists in neither compared snapshot.
    pub path: String,
    /// `None` when the root has a single snapshot: nothing to compare yet.
    pub comparison: Option<DrillComparison>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DrillComparison {
    /// Same document as `diskdrift inspect <path> --json`.
    pub report: JsonInspectReportV1,
    /// Present when a time window chose the pair; absent for a hand-picked one.
    pub since: Option<JsonSinceV1>,
    /// The directory's size at each snapshot from `report.before` to
    /// `report.after`, oldest first. Capped to the newest [`MAX_POINTS`].
    pub sizes: Vec<SizePoint>,
    /// How many snapshots that span holds before capping.
    pub total_points: usize,
    /// The two snapshots were read different ways (a hand-picked pair).
    pub read_differently: bool,
}

/// The directory's size in one snapshot (0 when it did not exist then).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SizePoint {
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
    pub size_bytes: u64,
}

/// Build the drill-down for `wanted_path` inside `wanted_root` (the most
/// recently snapshotted root when that is `None` or no longer tracked).
/// `None` when there are no snapshots at all.
pub fn build(
    data_dir: &Path,
    wanted_root: Option<&str>,
    wanted_path: Option<&str>,
    choice: Choice,
) -> Result<Option<Drill>> {
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(None);
    };
    let roots = summarize_roots(&storage.list_snapshots()?);
    let selected = wanted_root
        .and_then(|wanted| roots.iter().find(|r| r.root == wanted))
        .or_else(|| roots.first());
    let Some(root) = selected.map(|r| r.root.clone()) else {
        return Ok(None);
    };

    let Some(pair) = choice::select(&storage, &root, choice)? else {
        return Ok(Some(Drill {
            path: root.clone(),
            root,
            comparison: None,
        }));
    };

    let inspect_at = |path: &str| -> Result<InspectReport> {
        inspect::inspect(&storage, &pair.before, &pair.after, &root, Path::new(path))
    };
    let report = match wanted_path {
        Some(path) => match inspect_at(path) {
            Ok(report) => report,
            // Another root's directory, or one that both snapshots lack (the
            // comparison changed under the page): show the root instead.
            Err(DiskDriftError::PathOutsideRoot { .. } | DiskDriftError::PathNotInSnapshots(_)) => {
                inspect_at(&root)?
            }
            Err(e) => return Err(e),
        },
        None => inspect_at(&root)?,
    };

    // Limit to the compared range in the query itself: filtering the newest
    // rows afterwards left the chart empty for two old snapshots on a root
    // with a very long history.
    let mut sizes: Vec<SizePoint> = storage
        .get_history_series_between(
            &root,
            &report.target,
            pair.before.id,
            pair.after.id,
            SERIES_LIMIT,
        )?
        .into_iter()
        .map(|(snapshot_id, created_at_ms, size_bytes)| SizePoint {
            snapshot_id,
            created_at: rfc3339_utc(created_at_ms),
            size_bytes,
        })
        .collect();
    let total_points = sizes.len();
    if total_points > MAX_POINTS {
        sizes.drain(..total_points - MAX_POINTS);
    }

    let since = pair.since.map(|info| JsonSinceV1 {
        requested_seconds: info.requested_seconds,
        requested_target: rfc3339_utc(info.requested_target_ms),
        effective_before: rfc3339_utc(info.effective_before_ms),
        used_earliest: info.used_earliest,
    });

    Ok(Some(Drill {
        path: report.target.clone(),
        root,
        comparison: Some(DrillComparison {
            report: JsonInspectReportV1::build(&report),
            since,
            sizes,
            total_points,
            read_differently: pair.before.scan_method != pair.after.scan_method,
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::json::JsonStateV1;
    use diskdrift::since::DurationSecs;
    use diskdrift::storage::models::{EntryToWrite, NewSnapshot};
    use tempfile::TempDir;

    const DAY_MS: i64 = 86_400_000;
    const T0: i64 = 1_796_115_600_000;
    const WEEK: DurationSecs = DurationSecs(7 * 86_400);

    /// A real directory to stand in for the tracked root, in the spelling the
    /// scanner would store (canonical, without the Windows `\\?\` prefix).
    fn root_of(td: &TempDir) -> String {
        let canonical = std::fs::canonicalize(td.path()).unwrap();
        let text = canonical.to_string_lossy().into_owned();
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
    }

    fn join(base: &str, name: &str) -> String {
        Path::new(base).join(name).to_string_lossy().into_owned()
    }

    /// Save a snapshot from `(path relative to root, size)` pairs; `""` is the
    /// root itself.
    fn save(storage: &mut Storage, root: &str, created_at_ms: i64, dirs: &[(&str, u64)]) -> i64 {
        let entries: Vec<EntryToWrite> = dirs
            .iter()
            .map(|(relative, size)| EntryToWrite {
                path: if relative.is_empty() {
                    root.to_string()
                } else {
                    join(root, relative)
                },
                size: *size,
                file_count: 1,
                dir_count: 0,
            })
            .collect();
        let total = dirs
            .iter()
            .find(|(relative, _)| relative.is_empty())
            .map(|(_, size)| *size)
            .unwrap_or(0);
        storage
            .save_snapshot(&NewSnapshot {
                created_at_ms,
                root_path: root.to_string(),
                total_size: total,
                file_count: 1,
                dir_count: dirs.len() as u64,
                scan_duration_ms: 1,
                skipped_count: 0,
                entries,
            })
            .unwrap()
    }

    /// Three daily snapshots of a root with one interesting directory, `app`:
    /// `app/cache` grows, `app/logs` is removed, `app/new` appears, and loose
    /// files directly in `app` grow by 5.
    fn seeded() -> (TempDir, TempDir, String) {
        let data = TempDir::new().unwrap();
        let tree = TempDir::new().unwrap();
        let root = root_of(&tree);
        let app = "app";
        let cache = join(app, "cache");
        let logs = join(app, "logs");
        let new = join(app, "new");
        let mut storage = Storage::init(data.path()).unwrap();
        // app = cache + logs + 10 of loose files.
        save(
            &mut storage,
            &root,
            T0,
            &[("", 500), (app, 150), (&cache, 100), (&logs, 40)],
        );
        save(
            &mut storage,
            &root,
            T0 + DAY_MS,
            &[("", 560), (app, 210), (&cache, 160), (&logs, 40)],
        );
        // app = cache 300 + new 25 + 15 of loose files; logs is gone.
        save(
            &mut storage,
            &root,
            T0 + 2 * DAY_MS,
            &[("", 700), (app, 340), (&cache, 300), (&new, 25)],
        );
        (data, tree, root)
    }

    #[test]
    fn no_database_means_nothing_to_show() {
        let td = TempDir::new().unwrap();
        assert!(build(td.path(), None, None, WEEK.into()).unwrap().is_none());
    }

    #[test]
    fn single_snapshot_shows_the_root_without_a_comparison() {
        let data = TempDir::new().unwrap();
        let tree = TempDir::new().unwrap();
        let root = root_of(&tree);
        let mut storage = Storage::init(data.path()).unwrap();
        save(&mut storage, &root, T0, &[("", 10), ("a", 10)]);

        let wanted = join(&root, "a");
        let drill = build(data.path(), None, Some(&wanted), WEEK.into())
            .unwrap()
            .unwrap();
        assert_eq!(drill.root, root);
        assert_eq!(drill.path, root);
        assert!(drill.comparison.is_none());
    }

    #[test]
    fn drills_into_a_directory_and_accounts_for_every_byte() {
        let (data, _tree, root) = seeded();
        let app = join(&root, "app");

        let drill = build(data.path(), None, Some(&app), WEEK.into())
            .unwrap()
            .unwrap();
        assert_eq!(drill.path, app);
        let cmp = drill.comparison.expect("there is a comparison");
        let report = &cmp.report;
        assert_eq!(report.path, app);
        assert_eq!(report.root, root);
        assert_eq!(
            (report.before.snapshot_id, report.after.snapshot_id),
            (1, 3)
        );
        assert_eq!(report.target_before_bytes, 150);
        assert_eq!(report.target_after_bytes, 340);
        assert_eq!(report.target_delta_bytes, 190);

        let rows: Vec<_> = report
            .contributors
            .iter()
            .map(|e| (e.path.clone(), e.delta_bytes, e.state))
            .collect();
        assert_eq!(
            rows,
            vec![
                (join(&app, "cache"), 200, JsonStateV1::Changed),
                (join(&app, "logs"), -40, JsonStateV1::Removed),
                (join(&app, "new"), 25, JsonStateV1::Added),
            ]
        );
        // Loose files directly in the directory: 10 → 15.
        assert_eq!(report.other_bytes, 5);
        let children: i128 = report.contributors.iter().map(|e| e.delta_bytes).sum();
        assert_eq!(children + report.other_bytes, report.target_delta_bytes);

        // The window is longer than the history: it starts at the earliest.
        assert!(cmp.since.expect("a window chose the pair").used_earliest);

        let sizes: Vec<_> = cmp
            .sizes
            .iter()
            .map(|p| (p.snapshot_id, p.size_bytes))
            .collect();
        assert_eq!(sizes, vec![(1, 150), (2, 210), (3, 340)]);
        assert_eq!(cmp.total_points, 3);
    }

    #[test]
    fn the_root_itself_is_the_default_directory() {
        let (data, _tree, root) = seeded();
        let drill = build(data.path(), None, None, WEEK.into())
            .unwrap()
            .unwrap();
        assert_eq!(drill.path, root);
        let cmp = drill.comparison.unwrap();
        assert_eq!(cmp.report.target_delta_bytes, 200);
        let names: Vec<_> = cmp
            .report
            .contributors
            .iter()
            .map(|e| e.path.clone())
            .collect();
        assert_eq!(names, vec![join(&root, "app")]);
        // 500 - 150 = 350 of loose files before, 700 - 340 = 360 after.
        assert_eq!(cmp.report.other_bytes, 10);
    }

    #[test]
    fn a_directory_missing_from_both_snapshots_falls_back_to_the_root() {
        let (data, tree, root) = seeded();
        let elsewhere = TempDir::new().unwrap();
        for wanted in [join(&root, "never-existed"), root_of(&elsewhere)] {
            let drill = build(data.path(), None, Some(&wanted), WEEK.into())
                .unwrap()
                .unwrap();
            assert_eq!(drill.path, root, "asked for {wanted}");
            assert!(drill.comparison.is_some());
        }
        drop(tree);
    }

    #[test]
    fn a_removed_directory_can_still_be_inspected() {
        let (data, _tree, root) = seeded();
        let logs = join(&join(&root, "app"), "logs");
        let drill = build(data.path(), None, Some(&logs), WEEK.into())
            .unwrap()
            .unwrap();
        assert_eq!(drill.path, logs);
        let cmp = drill.comparison.unwrap();
        assert_eq!(cmp.report.target_before_bytes, 40);
        assert_eq!(cmp.report.target_after_bytes, 0);
        let sizes: Vec<_> = cmp.sizes.iter().map(|p| p.size_bytes).collect();
        assert_eq!(sizes, vec![40, 40, 0]);
    }

    #[test]
    fn a_hand_picked_pair_bounds_the_report_and_the_sizes() {
        let (data, _tree, root) = seeded();
        let app = join(&root, "app");
        let choice = Choice {
            window: WEEK,
            pair: Some((2, 3)),
        };
        let drill = build(data.path(), None, Some(&app), choice)
            .unwrap()
            .unwrap();
        let cmp = drill.comparison.unwrap();
        assert!(cmp.since.is_none());
        assert_eq!(
            (cmp.report.before.snapshot_id, cmp.report.after.snapshot_id),
            (2, 3)
        );
        assert_eq!(cmp.report.target_delta_bytes, 130);
        let ids: Vec<_> = cmp.sizes.iter().map(|p| p.snapshot_id).collect();
        assert_eq!(ids, vec![2, 3]);
    }

    #[test]
    fn two_old_snapshots_of_a_long_history_still_get_their_chart() {
        let data = TempDir::new().unwrap();
        let tree = TempDir::new().unwrap();
        let root = root_of(&tree);
        let mut storage = Storage::init(data.path()).unwrap();
        save(&mut storage, &root, T0, &[("", 100), ("a", 40)]);
        save(&mut storage, &root, T0 + DAY_MS, &[("", 120), ("a", 60)]);
        // 10,000 later snapshots: more than the size series reads at once.
        storage
            .connection()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000) \
                 INSERT INTO snapshots \
                 (created_at, root_path, total_size, file_count, dir_count, scan_duration_ms) \
                 SELECT ?1 + i * 60000, ?2, 120, 1, 0, 1 FROM n",
                (T0 + 2 * DAY_MS, &root),
            )
            .unwrap();

        let wanted = join(&root, "a");
        let choice = Choice {
            window: WEEK,
            pair: Some((1, 2)),
        };
        let drill = build(data.path(), None, Some(&wanted), choice)
            .unwrap()
            .unwrap();
        let cmp = drill.comparison.unwrap();
        let sizes: Vec<_> = cmp
            .sizes
            .iter()
            .map(|p| (p.snapshot_id, p.size_bytes))
            .collect();
        assert_eq!(sizes, vec![(1, 40), (2, 60)]);
        assert_eq!(cmp.total_points, 2);
    }

    #[test]
    fn sizes_are_capped_to_the_newest_points() {
        let data = TempDir::new().unwrap();
        let tree = TempDir::new().unwrap();
        let root = root_of(&tree);
        let mut storage = Storage::init(data.path()).unwrap();
        for i in 0..20u64 {
            save(
                &mut storage,
                &root,
                T0 + i as i64 * 3_600_000,
                &[("", 100 + i), ("a", 50 + i)],
            );
        }
        let wanted = join(&root, "a");
        let drill = build(data.path(), None, Some(&wanted), WEEK.into())
            .unwrap()
            .unwrap();
        let cmp = drill.comparison.unwrap();
        assert_eq!(cmp.total_points, 20);
        assert_eq!(cmp.sizes.len(), MAX_POINTS);
        assert_eq!(cmp.sizes.first().unwrap().snapshot_id, 7);
        assert_eq!(cmp.sizes.last().unwrap().snapshot_id, 20);
    }
}
