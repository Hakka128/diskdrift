//! Which two snapshots a page compares.
//!
//! Every comparing page (overview, drill-down) takes the same choice: a time
//! window that ends at the root's latest snapshot, or two snapshots the user
//! picked by hand on the snapshots page. A hand-picked pair can go stale — one
//! of the two may have been pruned, or the user switched to another root — and
//! then the window is used instead, which the caller can tell from the
//! `since` info being present again.

use diskdrift::diff::{self, DiffSelection, SelectedPair};
use diskdrift::error::{DiskDriftError, Result};
use diskdrift::since::DurationSecs;
use diskdrift::storage::Storage;

/// The comparison a page asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// The window to compare over; also the fallback for a stale `pair`.
    pub window: DurationSecs,
    /// Two snapshot ids picked by hand, in any order.
    pub pair: Option<(i64, i64)>,
}

impl Choice {
    pub fn window(window: DurationSecs) -> Self {
        Self { window, pair: None }
    }
}

impl From<DurationSecs> for Choice {
    fn from(window: DurationSecs) -> Self {
        Self::window(window)
    }
}

/// Resolve `choice` for `root`. `None` means there is nothing to compare
/// yet: the root has a single snapshot, or a single one read the way its
/// latest was (walk or volume index).
pub fn select(storage: &Storage, root: &str, choice: Choice) -> Result<Option<SelectedPair>> {
    if let Some((a, b)) = choice.pair {
        if a != b {
            let explicit = DiffSelection::Explicit {
                from: a.min(b),
                to: a.max(b),
            };
            match diff::select_pair_for_root(storage, root, explicit) {
                Ok(pair) => return Ok(Some(pair)),
                // Pruned, or it belongs to another root: use the window.
                Err(DiskDriftError::SnapshotNotFound(_) | DiskDriftError::CrossRootDiff) => {}
                Err(e) => return Err(e),
            }
        }
    }

    let since = DiffSelection::Since {
        duration: choice.window,
    };
    match diff::select_pair_for_root(storage, root, since) {
        Ok(pair) => Ok(Some(pair)),
        // Nothing earlier, or nothing earlier read the same way.
        Err(
            DiskDriftError::NoEarlierSnapshot { .. } | DiskDriftError::ScanMethodChanged { .. },
        ) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::storage::models::NewSnapshot;
    use tempfile::TempDir;

    const DAY_MS: i64 = 86_400_000;
    const T0: i64 = 1_796_115_600_000;
    const WEEK: DurationSecs = DurationSecs(7 * 86_400);

    fn save(storage: &mut Storage, root: &str, created_at_ms: i64) -> i64 {
        storage
            .save_snapshot(&NewSnapshot {
                created_at_ms,
                root_path: root.to_string(),
                total_size: 1,
                file_count: 0,
                dir_count: 0,
                scan_duration_ms: 0,
                skipped_count: 0,
                entries: vec![],
            })
            .unwrap()
    }

    /// R: #1 (day 0), #2 (day 1), #4 (day 3); other root: #3 (day 2).
    fn seeded() -> (TempDir, Storage) {
        let td = TempDir::new().unwrap();
        let mut storage = Storage::init(td.path()).unwrap();
        save(&mut storage, "R", T0);
        save(&mut storage, "R", T0 + DAY_MS);
        save(&mut storage, "other", T0 + 2 * DAY_MS);
        save(&mut storage, "R", T0 + 3 * DAY_MS);
        (td, storage)
    }

    fn ids(pair: &SelectedPair) -> (i64, i64) {
        (pair.before.id, pair.after.id)
    }

    #[test]
    fn a_window_compares_against_the_latest_snapshot() {
        let (_td, storage) = seeded();
        let pair = select(&storage, "R", Choice::window(DurationSecs(2 * 86_400)))
            .unwrap()
            .unwrap();
        assert_eq!(ids(&pair), (2, 4));
        assert!(pair.since.is_some());
    }

    #[test]
    fn a_hand_picked_pair_is_used_in_id_order() {
        let (_td, storage) = seeded();
        let choice = Choice {
            window: WEEK,
            pair: Some((2, 1)),
        };
        let pair = select(&storage, "R", choice).unwrap().unwrap();
        assert_eq!(ids(&pair), (1, 2));
        assert!(pair.since.is_none(), "an explicit pair carries no window");
    }

    #[test]
    fn a_stale_pair_falls_back_to_the_window() {
        let (_td, storage) = seeded();
        for stale in [(1, 99), (1, 3), (2, 2)] {
            let choice = Choice {
                window: WEEK,
                pair: Some(stale),
            };
            let pair = select(&storage, "R", choice).unwrap().unwrap();
            assert_eq!(ids(&pair), (1, 4), "pair {stale:?}");
            assert!(pair.since.is_some(), "pair {stale:?}");
        }
    }

    #[test]
    fn a_single_snapshot_has_nothing_to_compare() {
        let (_td, storage) = seeded();
        assert!(select(&storage, "other", Choice::window(WEEK))
            .unwrap()
            .is_none());
        let stale = Choice {
            window: WEEK,
            pair: Some((1, 2)),
        };
        assert!(select(&storage, "other", stale).unwrap().is_none());
    }
}
