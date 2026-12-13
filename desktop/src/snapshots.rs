//! The data behind the snapshots page: every snapshot of one root, what a
//! retention policy would clean up, and the two maintenance actions.
//!
//! Cleaning up goes through the library's planner and `PruneExecutor`, the
//! same path as `diskdrift prune --apply`, so its guarantees hold here too: it
//! only ever deletes DiskDrift's own snapshot rows, never a root's latest
//! snapshot, and never the user's files. On top of that, the page must have
//! shown exactly what gets deleted: [`clean_up`] refuses to run when the plan
//! no longer matches the ids the page previewed.
//!
//! A tracked root can also be removed: all of its snapshots go, under the same
//! rule (the page shows which ones first, and nothing is deleted if that list
//! changed), and never the last tracked root.

use std::path::Path;

use diskdrift::diff::signed_delta;
use diskdrift::error::{DiskDriftError, Result};
use diskdrift::json::JsonPruneReportV1;
use diskdrift::retention::{self, PruneExecutor, RetentionPolicy};
use diskdrift::storage::models::SnapshotRecord;
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::overview::{rfc3339_utc, summarize_roots};

/// Everything the snapshots page needs.
#[derive(Debug, Clone, Serialize)]
pub struct SnapshotList {
    pub root: String,
    /// This root's snapshots, newest first.
    pub items: Vec<SnapshotRow>,
    /// How many roots the database tracks. The clean-up covers all of them.
    pub root_count: usize,
    pub database_path: String,
    pub database_size_bytes: u64,
    pub cleanup: Cleanup,
}

/// One snapshot of the root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SnapshotRow {
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
    pub total_size_bytes: u64,
    /// Change from the previous snapshot of the same root read the same way
    /// (walk or volume index); `None` for the first one read that way.
    pub delta_from_previous_bytes: Option<i128>,
    /// The policy would delete this snapshot.
    pub will_remove: bool,
}

/// What the retention policy would do.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cleanup {
    /// Same document as `diskdrift prune --json`: a preview, nothing deleted.
    Preview { report: JsonPruneReportV1 },
    /// The three day counts do not form a policy
    /// (needs 1 <= recent < daily < weekly).
    InvalidPolicy,
}

/// The outcome of [`clean_up`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanUp {
    /// This many snapshots were deleted.
    Removed(i64),
    /// The plan no longer matches what the page previewed; nothing was deleted.
    Stale,
}

/// Database size before and after [`compact`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Compacted {
    pub before_bytes: u64,
    pub after_bytes: u64,
}

/// List `wanted_root`'s snapshots (the most recently snapshotted root when it
/// is `None` or no longer tracked) with the clean-up preview for `policy`.
/// `None` when there are no snapshots at all.
pub fn list(
    data_dir: &Path,
    wanted_root: Option<&str>,
    policy: RetentionPolicy,
    now_ms: i64,
) -> Result<Option<SnapshotList>> {
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(None);
    };
    let snapshots = storage.list_snapshots()?;
    let roots = summarize_roots(&snapshots);
    let selected = wanted_root
        .and_then(|wanted| roots.iter().find(|r| r.root == wanted))
        .or_else(|| roots.first());
    let Some(root) = selected.map(|r| r.root.clone()) else {
        return Ok(None);
    };

    let (cleanup, removed) = match retention::build_plan(&policy, &snapshots, now_ms) {
        Ok(plan) => {
            let removed = plan.remove_ids();
            let oldest_removed_ms = snapshots
                .iter()
                .filter(|s| removed.contains(&s.id))
                .map(|s| s.created_at_ms)
                .min();
            let report = JsonPruneReportV1::build(
                &plan,
                false,
                snapshots.len() as i64,
                storage.database_size(),
                oldest_removed_ms,
            );
            (Cleanup::Preview { report }, removed)
        }
        Err(DiskDriftError::BadPolicy(_)) => (Cleanup::InvalidPolicy, Vec::new()),
        Err(e) => return Err(e),
    };

    // Oldest first to take each delta against the previous snapshot read the
    // same way (walk or volume index: they count differently), then flip. The
    // first one read a way has none, as on the comparing pages.
    let mut items = Vec::new();
    let mut previous: std::collections::HashMap<&str, &SnapshotRecord> =
        std::collections::HashMap::new();
    for snapshot in snapshots.iter().filter(|s| s.root_path == root) {
        items.push(SnapshotRow {
            snapshot_id: snapshot.id,
            created_at: rfc3339_utc(snapshot.created_at_ms),
            total_size_bytes: snapshot.total_size_u64(),
            delta_from_previous_bytes: previous
                .get(snapshot.scan_method.as_str())
                .map(|prev| signed_delta(prev.total_size_u64(), snapshot.total_size_u64())),
            will_remove: removed.contains(&snapshot.id),
        });
        previous.insert(&snapshot.scan_method, snapshot);
    }
    items.reverse();

    Ok(Some(SnapshotList {
        root,
        items,
        root_count: roots.len(),
        database_path: storage.database_path().to_string_lossy().into_owned(),
        database_size_bytes: storage.database_size(),
        cleanup,
    }))
}

/// Delete the snapshots `policy` no longer keeps, but only if they are
/// exactly `previewed`, the ids the page showed the user.
pub fn clean_up(
    data_dir: &Path,
    policy: RetentionPolicy,
    previewed: &[i64],
    now_ms: i64,
) -> Result<CleanUp> {
    let Some(mut storage) = Storage::open_if_exists(data_dir)? else {
        return Err(DiskDriftError::NotInitialized);
    };
    let snapshots = storage.list_snapshots()?;
    let plan = retention::build_plan(&policy, &snapshots, now_ms)?;

    let mut previewed = previewed.to_vec();
    previewed.sort_unstable();
    previewed.dedup();
    if plan.remove_ids() != previewed {
        return Ok(CleanUp::Stale);
    }
    let summary = PruneExecutor::apply(&mut storage, &plan)?;
    Ok(CleanUp::Removed(summary.snapshots_removed))
}

/// Shrink the database file (`VACUUM`), as `diskdrift compact` does.
/// What the page shows before a root stops being tracked.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RootRemoval {
    pub root: String,
    /// Its snapshots, oldest first: exactly what removing it deletes.
    pub snapshot_ids: Vec<i64>,
    /// About how much of the database file they take, by their share of the
    /// recorded directories.
    pub approx_bytes: u64,
    /// No other root is tracked, so this one cannot be removed.
    pub only_root: bool,
}

/// How a removal went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveRoot {
    /// This many snapshots were deleted.
    Removed(i64),
    /// The root's snapshots are not the ones the page showed; nothing deleted.
    Stale,
    /// It is the last tracked root; nothing deleted.
    OnlyRoot,
}

/// What removing `root` would delete. `None` when it has no snapshots.
pub fn root_removal(data_dir: &Path, root: &str) -> Result<Option<RootRemoval>> {
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(None);
    };
    let snapshots = storage.list_snapshots()?;
    let mut snapshot_ids = Vec::new();
    let mut entries_here: u128 = 0;
    let mut entries_all: u128 = 0;
    let mut other_root = false;
    for snapshot in &snapshots {
        let entries = u128::try_from(storage.snapshot_entries_count(snapshot.id)?).unwrap_or(0);
        entries_all += entries;
        if snapshot.root_path == root {
            snapshot_ids.push(snapshot.id);
            entries_here += entries;
        } else {
            other_root = true;
        }
    }
    if snapshot_ids.is_empty() {
        return Ok(None);
    }
    snapshot_ids.sort_unstable();
    let size = u128::from(storage.database_size());
    let approx = (size * entries_here).checked_div(entries_all).unwrap_or(0);
    Ok(Some(RootRemoval {
        root: root.to_string(),
        snapshot_ids,
        approx_bytes: u64::try_from(approx).unwrap_or(u64::MAX),
        only_root: !other_root,
    }))
}

/// Delete every snapshot of `root`, provided they are exactly `previewed`
/// and another root stays tracked: checked inside the deleting transaction,
/// so nothing written in between can be caught.
pub fn remove_root(data_dir: &Path, root: &str, previewed: &[i64]) -> Result<RemoveRoot> {
    let Some(mut storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(RemoveRoot::Stale);
    };
    let mut previewed = previewed.to_vec();
    previewed.sort_unstable();
    previewed.dedup();
    let verdict = std::cell::Cell::new(None);
    let result = storage.delete_snapshots_checked(&previewed, |current| {
        let ids: Vec<i64> = current
            .iter()
            .filter(|s| s.root_path == root)
            .map(|s| s.id)
            .collect();
        let refusal = if ids.is_empty() || ids != previewed {
            Some(RemoveRoot::Stale)
        } else if current.iter().all(|s| s.root_path == root) {
            Some(RemoveRoot::OnlyRoot)
        } else {
            None
        };
        match refusal {
            Some(refusal) => {
                verdict.set(Some(refusal));
                Err(DiskDriftError::Cancelled)
            }
            None => Ok(()),
        }
    });
    match (result, verdict.take()) {
        (_, Some(refusal)) => Ok(refusal),
        (Ok(removed), None) => Ok(RemoveRoot::Removed(removed)),
        (Err(e), None) => Err(e),
    }
}

pub fn compact(data_dir: &Path) -> Result<Compacted> {
    let Some(mut storage) = Storage::open_if_exists(data_dir)? else {
        return Err(DiskDriftError::NotInitialized);
    };
    let path = storage.database_path();
    let before_bytes = storage.database_size();
    storage.vacuum()?;
    // Closing the connection checkpoints the write-ahead log, which is what
    // finally truncates the file; measure after that.
    drop(storage);
    let after_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(Compacted {
        before_bytes,
        after_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras};
    use tempfile::TempDir;

    const HOUR_MS: i64 = 3_600_000;
    const DAY_MS: i64 = 24 * HOUR_MS;
    /// 2026-12-01T09:00:00Z.
    const NOW: i64 = 1_796_115_600_000;

    fn policy(recent_days: u32, daily_days: u32, weekly_days: u32) -> RetentionPolicy {
        RetentionPolicy {
            recent_days,
            daily_days,
            weekly_days,
        }
    }

    fn save(storage: &mut Storage, root: &str, created_at_ms: i64, size: u64) -> i64 {
        storage
            .save_snapshot(&NewSnapshot {
                created_at_ms,
                root_path: root.to_string(),
                total_size: size,
                file_count: 1,
                dir_count: 1,
                scan_duration_ms: 1,
                skipped_count: 0,
                entries: vec![EntryToWrite {
                    path: root.to_string(),
                    size,
                    file_count: 1,
                    dir_count: 0,
                }],
            })
            .unwrap()
    }

    /// R: two snapshots on the same day ten days ago (#1, #2: the daily tier
    /// keeps only the later), one two days ago (#3) and one now (#5).
    /// Another root has a single snapshot (#4).
    fn seeded() -> TempDir {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R", NOW - 10 * DAY_MS, 100);
        save(&mut storage, "R", NOW - 10 * DAY_MS + HOUR_MS, 130);
        save(&mut storage, "R", NOW - 2 * DAY_MS, 120);
        save(&mut storage, "other", NOW - DAY_MS, 7);
        save(&mut storage, "R", NOW, 150);
        td
    }

    fn report(list: &SnapshotList) -> &JsonPruneReportV1 {
        match &list.cleanup {
            Cleanup::Preview { report } => report,
            Cleanup::InvalidPolicy => panic!("expected a preview"),
        }
    }

    #[test]
    fn nothing_to_list_without_a_database_or_snapshots() {
        let td = TempDir::new().unwrap();
        assert!(list(td.path(), None, RetentionPolicy::default(), NOW)
            .unwrap()
            .is_none());
        Storage::init(td.path()).unwrap();
        assert!(list(td.path(), None, RetentionPolicy::default(), NOW)
            .unwrap()
            .is_none());
    }

    #[test]
    fn lists_one_root_newest_first_with_deltas_and_the_preview() {
        let td = seeded();
        let list = list(td.path(), Some("R"), RetentionPolicy::default(), NOW)
            .unwrap()
            .unwrap();
        assert_eq!(list.root, "R");
        assert_eq!(list.root_count, 2);

        let rows: Vec<_> = list
            .items
            .iter()
            .map(|r| {
                (
                    r.snapshot_id,
                    r.total_size_bytes,
                    r.delta_from_previous_bytes,
                    r.will_remove,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (5, 150, Some(30), false),
                (3, 120, Some(-10), false),
                (2, 130, Some(30), false),
                // Lost its day to #2.
                (1, 100, None, true),
            ]
        );

        let report = report(&list);
        assert!(!report.applied);
        assert_eq!(report.snapshots_before, 5);
        assert_eq!(report.snapshots_remove, 1);
        assert_eq!(report.snapshots_keep, 4);
    }

    #[test]
    fn no_change_is_shown_against_a_snapshot_read_another_way() {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        let mut read = |at: i64, size: u64, method: &str| {
            storage
                .save_snapshot_with(
                    &NewSnapshot {
                        created_at_ms: at,
                        root_path: "D".to_string(),
                        total_size: size,
                        file_count: 1,
                        dir_count: 1,
                        scan_duration_ms: 1,
                        skipped_count: 0,
                        entries: vec![EntryToWrite {
                            path: "D".to_string(),
                            size,
                            file_count: 1,
                            dir_count: 0,
                        }],
                    },
                    &SnapshotExtras {
                        scan_method: Some(method.to_string()),
                        ..SnapshotExtras::default()
                    },
                )
                .unwrap();
        };
        read(NOW - 3 * DAY_MS, 100, "walk");
        read(NOW - 2 * DAY_MS, 80, "index");
        read(NOW - DAY_MS, 90, "index");
        read(NOW, 101, "walk");
        drop(storage);

        let list = list(td.path(), Some("D"), policy(7, 30, 365), NOW)
            .unwrap()
            .unwrap();
        let deltas: Vec<Option<i128>> = list
            .items
            .iter()
            .map(|r| r.delta_from_previous_bytes)
            .collect();
        // Newest first: each against the previous one read the same way; the
        // first index read has nothing to compare with.
        assert_eq!(deltas, vec![Some(1), Some(10), None, None]);
    }

    #[test]
    fn the_default_root_is_the_most_recently_snapshotted_one() {
        let td = seeded();
        let list = list(td.path(), None, RetentionPolicy::default(), NOW)
            .unwrap()
            .unwrap();
        assert_eq!(list.root, "R");
        let other = super::list(td.path(), Some("other"), RetentionPolicy::default(), NOW)
            .unwrap()
            .unwrap();
        let ids: Vec<_> = other.items.iter().map(|r| r.snapshot_id).collect();
        assert_eq!(ids, vec![4]);
    }

    #[test]
    fn an_invalid_policy_is_reported_not_raised() {
        let td = seeded();
        let list = list(td.path(), None, policy(0, 30, 365), NOW)
            .unwrap()
            .unwrap();
        assert!(matches!(list.cleanup, Cleanup::InvalidPolicy));
        assert!(list.items.iter().all(|r| !r.will_remove));
        assert_eq!(list.items.len(), 4);
    }

    #[test]
    fn clean_up_deletes_exactly_what_was_previewed() {
        let td = seeded();
        let outcome = clean_up(td.path(), RetentionPolicy::default(), &[1], NOW).unwrap();
        assert_eq!(outcome, CleanUp::Removed(1));

        let storage = Storage::open(td.path()).unwrap();
        let left: Vec<_> = storage
            .list_snapshots()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(left, vec![2, 3, 4, 5]);
    }

    #[test]
    fn clean_up_refuses_when_the_preview_is_out_of_date() {
        let td = seeded();
        // The page previewed nothing, something else, or more than the plan.
        for previewed in [&[][..], &[2][..], &[1, 3][..]] {
            let outcome = clean_up(td.path(), RetentionPolicy::default(), previewed, NOW).unwrap();
            assert_eq!(outcome, CleanUp::Stale, "previewed {previewed:?}");
        }
        // Time moved on: with every old snapshot now beyond the window, the
        // plan would delete more than the page showed.
        let much_later = NOW + 400 * DAY_MS;
        let outcome = clean_up(td.path(), RetentionPolicy::default(), &[1], much_later).unwrap();
        assert_eq!(outcome, CleanUp::Stale);

        let storage = Storage::open(td.path()).unwrap();
        assert_eq!(storage.count_snapshots().unwrap(), 5, "nothing was deleted");
    }

    #[test]
    fn clean_up_never_removes_a_roots_latest_snapshot() {
        let td = seeded();
        // Far in the future every snapshot is beyond the window; the planner
        // still keeps each root's latest (#5 for R, #4 for the other root).
        let much_later = NOW + 400 * DAY_MS;
        let list = list(td.path(), Some("R"), RetentionPolicy::default(), much_later)
            .unwrap()
            .unwrap();
        let doomed: Vec<_> = list
            .items
            .iter()
            .filter(|r| r.will_remove)
            .map(|r| r.snapshot_id)
            .collect();
        assert_eq!(doomed, vec![3, 2, 1]);

        let outcome = clean_up(
            td.path(),
            RetentionPolicy::default(),
            &[1, 2, 3],
            much_later,
        )
        .unwrap();
        assert_eq!(outcome, CleanUp::Removed(3));
        let storage = Storage::open(td.path()).unwrap();
        let left: Vec<_> = storage
            .list_snapshots()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(left, vec![4, 5]);
    }

    #[test]
    fn clean_up_and_compact_need_an_existing_database() {
        let td = TempDir::new().unwrap();
        assert!(clean_up(td.path(), RetentionPolicy::default(), &[], NOW).is_err());
        assert!(compact(td.path()).is_err());
        assert!(!diskdrift::config::db_path(td.path()).exists());
    }

    #[test]
    fn a_root_removal_lists_its_snapshots_and_its_share_of_the_database() {
        let td = seeded();
        let removal = root_removal(td.path(), "R").unwrap().unwrap();
        assert_eq!(removal.snapshot_ids, vec![1, 2, 3, 5]);
        assert!(!removal.only_root);
        // Four of the five snapshots, one recorded directory each.
        let size = Storage::open(td.path()).unwrap().database_size();
        assert_eq!(removal.approx_bytes, size * 4 / 5);
        assert_eq!(root_removal(td.path(), "nowhere").unwrap(), None);
    }

    #[test]
    fn removing_a_root_deletes_its_snapshots_only() {
        let td = seeded();
        assert_eq!(
            remove_root(td.path(), "R", &[5, 3, 2, 1]).unwrap(),
            RemoveRoot::Removed(4)
        );
        let left = Storage::open(td.path()).unwrap().list_snapshots().unwrap();
        assert_eq!(left.iter().map(|s| s.id).collect::<Vec<_>>(), vec![4]);
        assert_eq!(left[0].root_path, "other");
    }

    #[test]
    fn removing_a_root_refuses_a_changed_list_and_the_last_root() {
        let td = seeded();
        // A snapshot taken since the page asked: nothing is deleted.
        assert_eq!(
            remove_root(td.path(), "R", &[1, 2, 3]).unwrap(),
            RemoveRoot::Stale
        );
        assert_eq!(
            Storage::open(td.path())
                .unwrap()
                .list_snapshots()
                .unwrap()
                .len(),
            5
        );

        assert_eq!(
            remove_root(td.path(), "other", &[4]).unwrap(),
            RemoveRoot::Removed(1)
        );
        let removal = root_removal(td.path(), "R").unwrap().unwrap();
        assert!(removal.only_root);
        assert_eq!(
            remove_root(td.path(), "R", &removal.snapshot_ids).unwrap(),
            RemoveRoot::OnlyRoot
        );
        assert_eq!(
            Storage::open(td.path())
                .unwrap()
                .list_snapshots()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn compact_reports_sizes_and_keeps_the_data() {
        let td = seeded();
        let compacted = compact(td.path()).unwrap();
        assert!(compacted.before_bytes > 0);
        assert!(compacted.after_bytes > 0);
        assert!(compacted.after_bytes <= compacted.before_bytes);
        let storage = Storage::open(td.path()).unwrap();
        assert_eq!(storage.count_snapshots().unwrap(), 5);
    }
}
