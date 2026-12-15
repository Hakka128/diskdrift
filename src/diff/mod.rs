//! Diff engine: what changed between two snapshots at a given scope level.
//!
//! Pure domain logic — it knows the `Storage` (read-only) but nothing about
//! terminals or rendering (see `output::diff` for that).
//!
//! Attribution model (see `DESIGN-M2.md` §4): a diff lists only the **direct
//! children** of the scope directory. Diff (`diskdrift diff`) uses the tracked
//! root as scope → top-level attribution. Inspect (`diskdrift inspect <path>`)
//! uses the target as scope → next-level drill-down. This is what keeps the
//! tool a "what got big" debugger instead of a dump of every delta.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{DiskDriftError, Result};
use crate::pathutil::{is_direct_child, paths_equal};
use crate::since::{human_ago, DurationSecs};
use crate::storage::models::SnapshotRecord;
use crate::storage::Storage;

/// Whether a directory appeared, disappeared or merely changed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffState {
    /// Present in after, absent in before (treated as before = 0).
    Added,
    /// Present in before, absent in after (treated as after = 0).
    Removed,
    /// Present in both (may have grown or shrunk).
    Changed,
}

/// One directory's change between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
    /// Full normalized path (the storage key).
    pub path: String,
    pub before_size: u64,
    pub after_size: u64,
    /// `after - before`, always signed 128-bit → never overflows u64 pairs.
    pub delta: i128,
    pub state: DiffState,
}

/// The result of comparing two snapshots at a scope.
#[derive(Debug, Clone)]
pub struct SnapshotDiff {
    /// The scope directory (tracked root for `diskdrift diff`).
    pub root: String,
    pub before: SnapshotRecord,
    pub after: SnapshotRecord,
    pub total_before: u64,
    pub total_after: u64,
    pub total_delta: i128,
    /// Entries that grew, sorted by delta descending.
    pub grew: Vec<DiffEntry>,
    /// Entries that shrank, sorted by |delta| descending (delta ascending).
    pub shrank: Vec<DiffEntry>,
    /// Present only when `--since` selected the pair.
    pub since: Option<SinceInfo>,
}

/// How the two snapshots to compare are chosen.
#[derive(Debug, Clone, Copy)]
pub enum DiffSelection {
    /// Latest two snapshots of the most recently tracked root.
    Default,
    /// `--since` duration: latest snapshot vs. the snapshot just before the
    /// requested range (see [`SinceInfo`]).
    Since { duration: DurationSecs },
    /// Explicit ids (validated to share a root by [`select_pair`]).
    Explicit { from: i64, to: i64 },
}

/// What `--since` actually selected — exposed to domain/JSON so the user is
/// never silently shown a comparison of a different window than requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinceInfo {
    /// The requested window length in seconds (as parsed from `--since`).
    pub requested_seconds: i64,
    /// UTC ms: `latest.created_at - requested_seconds*1000` — the ideal window
    /// start we asked for.
    pub requested_target_ms: i64,
    /// UTC ms of the snapshot actually used as `before`.
    pub effective_before_ms: i64,
    /// True when no snapshot existed at/before the requested window and we fell
    /// back to the root's earliest snapshot.
    pub used_earliest: bool,
}

impl SinceInfo {
    /// Short human phrase, e.g. "30 days ago".
    pub fn requested_human(&self) -> String {
        human_ago(self.requested_seconds)
    }
}

/// The chosen pair plus any selection metadata.
#[derive(Debug, Clone)]
pub struct SelectedPair {
    pub before: SnapshotRecord,
    pub after: SnapshotRecord,
    pub since: Option<SinceInfo>,
}

/// Signed delta on `u64` sizes — never overflows (i128 arithmetic).
pub fn signed_delta(before: u64, after: u64) -> i128 {
    after as i128 - before as i128
}

fn compute_inner(
    storage: &Storage,
    before: &SnapshotRecord,
    after: &SnapshotRecord,
    scope: &str,
) -> Result<SnapshotDiff> {
    let merged = merge_children_deltas(storage, before.id, after.id, scope)?;

    let mut grew = Vec::new();
    let mut shrank = Vec::new();
    for e in merged {
        if e.delta > 0 {
            grew.push(e);
        } else if e.delta < 0 {
            shrank.push(e);
        }
        // zero deltas were already dropped by merge_children_deltas.
    }
    grew.sort_by(|x, y| y.delta.cmp(&x.delta).then_with(|| x.path.cmp(&y.path)));
    shrank.sort_by(|x, y| x.delta.cmp(&y.delta).then_with(|| x.path.cmp(&y.path)));

    let total_before = before.total_size_u64();
    let total_after = after.total_size_u64();
    Ok(SnapshotDiff {
        root: scope.to_string(),
        before: before.clone(),
        after: after.clone(),
        total_before,
        total_after,
        total_delta: signed_delta(total_before, total_after),
        grew,
        shrank,
        since: None,
    })
}

/// Compose two snapshots into a diff (no `--since` metadata).
pub fn compute(
    storage: &Storage,
    before: &SnapshotRecord,
    after: &SnapshotRecord,
    scope: &str,
) -> Result<SnapshotDiff> {
    compute_inner(storage, before, after, scope)
}

/// Compose a diff from a [`SelectedPair`], stamping `since` metadata when the
/// pair was chosen by `--since`.
pub fn compute_pair(storage: &Storage, pair: &SelectedPair, scope: &str) -> Result<SnapshotDiff> {
    let mut d = compute_inner(storage, &pair.before, &pair.after, scope)?;
    d.since = pair.since;
    Ok(d)
}

/// Merge the **direct children** of `scope` across two snapshots into per-directory
/// deltas (zero deltas dropped), sorted by |delta| descending (ties by path).
/// Shared by the diff engine (which re-groups grew/shrank) and by inspect.
pub fn merge_children_deltas(
    storage: &Storage,
    before_id: i64,
    after_id: i64,
    scope: &str,
) -> Result<Vec<DiffEntry>> {
    let before = storage.get_direct_children(before_id, scope)?;
    let after = storage.get_direct_children(after_id, scope)?;

    Ok(children_deltas(&before, &after, scope))
}

/// Compare already fetched rows without reading the current generation twice.
pub fn children_deltas(
    before: &[crate::storage::models::EntryRecord],
    after: &[crate::storage::models::EntryRecord],
    scope: &str,
) -> Vec<DiffEntry> {
    // path → (before_size·present, after_size·present).
    let mut sizes: BTreeMap<String, (Option<u64>, Option<u64>)> = BTreeMap::new();
    for e in before {
        sizes.insert(e.path.clone(), (Some(e.size), None));
    }
    for e in after {
        match sizes.entry(e.path.clone()) {
            std::collections::btree_map::Entry::Occupied(mut occ) => occ.get_mut().1 = Some(e.size),
            std::collections::btree_map::Entry::Vacant(vac) => {
                vac.insert((None, Some(e.size)));
            }
        }
    }
    pair_case_renames(&mut sizes);

    let scope_path = Path::new(scope);
    let mut out = Vec::with_capacity(sizes.len());
    for (path, (b, a)) in sizes {
        // The storage query already guarantees direct children; this guard is
        // a second line of defence against boundary regressions.
        if !is_direct_child(Path::new(&path), scope_path) {
            continue;
        }
        let before_size = b.unwrap_or(0);
        let after_size = a.unwrap_or(0);
        let delta = signed_delta(before_size, after_size);
        if delta == 0 {
            continue;
        }
        let state = if b.is_none() {
            DiffState::Added
        } else if a.is_none() {
            DiffState::Removed
        } else {
            DiffState::Changed
        };
        out.push(DiffEntry {
            path,
            before_size,
            after_size,
            delta,
            state,
        });
    }

    out.sort_by(|x, y| {
        let ay = y.delta.abs();
        let ax = x.delta.abs();
        // more-impactful first; deterministic tie-break by path
        ay.cmp(&ax).then_with(|| x.path.cmp(&y.path))
    });
    out
}

/// Windows folders are case-insensitive, so a directory renamed only in letter
/// case (`Cache` → `cache`) is stored under both spellings. Pair a spelling
/// that only the older snapshot has with its twin that only the newer one has,
/// so the rename reads as one directory (under the newer spelling) instead of
/// an equal loss and gain. Names present in both snapshots under one spelling
/// are left alone: distinct names in a case-sensitive folder are not merged.
#[cfg(windows)]
fn pair_case_renames(sizes: &mut BTreeMap<String, (Option<u64>, Option<u64>)>) {
    let mut gone: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut new = Vec::new();
    for (path, (b, a)) in sizes.iter() {
        match (b, a) {
            (Some(_), None) => gone
                .entry(path.to_lowercase())
                .or_default()
                .push(path.clone()),
            (None, Some(_)) => new.push(path.clone()),
            _ => {}
        }
    }
    for new_path in new {
        let Some(old_path) = gone.get_mut(&new_path.to_lowercase()).and_then(Vec::pop) else {
            continue;
        };
        if let Some((old_size, _)) = sizes.remove(&old_path) {
            if let Some(entry) = sizes.get_mut(&new_path) {
                entry.0 = old_size;
            }
        }
    }
}

#[cfg(not(windows))]
fn pair_case_renames(_sizes: &mut BTreeMap<String, (Option<u64>, Option<u64>)>) {}

/// Choose and validate the `(before, after)` snapshot pair.
///
/// - `Default`: the most recent snapshot's root, then its two latest snapshots
///   (older first). Errors on no snapshot or fewer than two for that root.
/// - `Since { duration }`: the latest snapshot as `after`; `before` is the
///   snapshot with `created_at <= after - duration` closest to that target; if
///   none exists, the root's earliest snapshot is used and `used_earliest` set.
/// - `Explicit`: both ids must exist; different roots are rejected.
pub fn select_pair(storage: &Storage, selection: DiffSelection) -> Result<SelectedPair> {
    match selection {
        DiffSelection::Explicit { from, to } => {
            let (before, after) = explicit_pair(storage, from, to)?;
            Ok(SelectedPair {
                before,
                after,
                since: None,
            })
        }
        DiffSelection::Default | DiffSelection::Since { .. } => {
            let latest = storage
                .latest_snapshot()?
                .ok_or(DiskDriftError::NoSnapshots)?;
            select_pair_for_root(storage, &latest.root_path, selection)
        }
    }
}

/// Like [`select_pair`], but for one tracked root instead of the most
/// recently snapshotted one. `root` must be the stored `root_path` spelling
/// (as listed by [`Storage::list_snapshots`]).
///
/// `Default` and `Since` only pair snapshots read the same way (walk or
/// volume index) as the latest one: the index also counts folders a walk
/// cannot open, so a pair across methods would show their size as growth.
/// When no earlier snapshot was read that way, they return
/// [`DiskDriftError::ScanMethodChanged`].
///
/// - `Default`: the two latest snapshots of `root`.
/// - `Since { duration }`: `root`'s latest snapshot as `after`, with the same
///   at-or-before / earliest-fallback rule as [`select_pair`].
/// - `Explicit`: both ids must exist and belong to `root` (any methods).
pub fn select_pair_for_root(
    storage: &Storage,
    root: &str,
    selection: DiffSelection,
) -> Result<SelectedPair> {
    match selection {
        DiffSelection::Explicit { from, to } => {
            let (before, after) = explicit_pair(storage, from, to)?;
            if !paths_equal(Path::new(&after.root_path), Path::new(root)) {
                return Err(DiskDriftError::CrossRootDiff);
            }
            Ok(SelectedPair {
                before,
                after,
                since: None,
            })
        }
        DiffSelection::Default => {
            // Newest first.
            let all = storage.get_latest_snapshots_for_root(root, i64::MAX)?;
            let same = same_method(&all);
            if same.len() < 2 {
                if all.len() >= 2 {
                    return Err(DiskDriftError::ScanMethodChanged {
                        root: root.to_string(),
                    });
                }
                return Err(DiskDriftError::NotEnoughSnapshots {
                    root: root.to_string(),
                    count: all.len() as u64,
                });
            }
            Ok(SelectedPair {
                before: same[1].clone(),
                after: same[0].clone(),
                since: None,
            })
        }
        DiffSelection::Since { duration } => {
            let all = storage.get_latest_snapshots_for_root(root, i64::MAX)?;
            let same = same_method(&all);
            let latest = (*same.first().ok_or(DiskDriftError::NoSnapshots)?).clone();
            let root = root.to_string();
            let requested_target_ms = latest.created_at_ms.saturating_sub(duration.as_ms());

            // Strictly at-or-before the target, the closest to it; ties break
            // toward the smallest id (deterministic). Else the earliest.
            let chosen = same
                .iter()
                .filter(|s| s.created_at_ms <= requested_target_ms)
                .max_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms).then(b.id.cmp(&a.id)))
                .or_else(|| same.iter().min_by_key(|s| s.id))
                .map(|s| (*s).clone())
                .ok_or(DiskDriftError::NoSnapshots)?;
            let used_earliest = chosen.created_at_ms > requested_target_ms;

            let since = SinceInfo {
                requested_seconds: duration.0,
                requested_target_ms,
                effective_before_ms: chosen.created_at_ms,
                used_earliest,
            };
            // `after` must be strictly newer than `before` for a meaningful
            // window; if the same snapshot is both (single snapshot), error.
            if chosen.id >= latest.id {
                if all.len() > same.len() {
                    return Err(DiskDriftError::ScanMethodChanged { root });
                }
                return Err(DiskDriftError::NoEarlierSnapshot {
                    root,
                    requested: since.requested_human(),
                });
            }
            Ok(SelectedPair {
                before: chosen,
                after: latest,
                since: Some(since),
            })
        }
    }
}

/// Of `snapshots` (newest first), those read the same way as the newest.
fn same_method(snapshots: &[SnapshotRecord]) -> Vec<&SnapshotRecord> {
    let Some(newest) = snapshots.first() else {
        return Vec::new();
    };
    snapshots
        .iter()
        .filter(|s| s.scan_method == newest.scan_method)
        .collect()
}

/// Load an explicit `(from, to)` pair, rejecting ids from different roots.
fn explicit_pair(
    storage: &Storage,
    from: i64,
    to: i64,
) -> Result<(SnapshotRecord, SnapshotRecord)> {
    let before = storage
        .get_snapshot(from)?
        .ok_or(DiskDriftError::SnapshotNotFound(from))?;
    let after = storage
        .get_snapshot(to)?
        .ok_or(DiskDriftError::SnapshotNotFound(to))?;
    if !paths_equal(Path::new(&before.root_path), Path::new(&after.root_path)) {
        return Err(DiskDriftError::CrossRootDiff);
    }
    Ok((before, after))
}
