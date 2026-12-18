//! The space usage page: what takes the room in a tracked directory, or in a
//! directory below it, now; how each part changed over the last week or
//! month; and the largest files.
//!
//! "Now" is the root's latest snapshot. The parts are the shown directory's
//! direct children (plus the files lying directly in it); the change of each
//! comes from the same comparison the overview makes for a time window. The
//! files are the largest the snapshot recorded below the shown directory
//! (schema v4 onwards; the 10 largest of every directory of 100 MiB or more,
//! and the 200 largest overall).

use std::collections::HashMap;
use std::path::Path;

use diskdrift::diff::{self, DiffSelection};
use diskdrift::error::Result;
use diskdrift::pathutil::{is_under, paths_equal};
use diskdrift::since::DurationSecs;
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::overview::rfc3339_utc;

/// Everything the space usage page shows.
#[derive(Debug, Clone, Serialize)]
pub struct SpacePage {
    pub root: String,
    /// The directory shown: the root or one below it.
    pub dir: String,
    /// From the root down to `dir`, for the breadcrumb.
    pub trail: Vec<TrailStep>,
    /// The snapshot shown: the root's latest.
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
    /// The shown directory's size.
    pub total_bytes: u64,
    /// How many files it holds, at any depth.
    pub file_count: u64,
    /// The window the changes cover; 0 when changes were not asked for.
    pub window_days: u32,
    /// The snapshot the changes are measured from; `None` when changes were
    /// not asked for or the root has a single snapshot.
    pub compared_with: Option<ComparedWith>,
    /// The direct children, biggest first.
    pub children: Vec<SpaceChild>,
    /// Files lying directly in the shown directory, outside its children.
    pub loose_files_bytes: u64,
    /// The largest files under the shown directory, biggest first.
    pub largest_files: Vec<FileDoc>,
    /// The snapshot recorded its largest files (not the case before schema
    /// v4). When it did, an empty `largest_files` with files in `file_count`
    /// means none was big enough to be kept, not that there are none.
    pub files_recorded: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrailStep {
    /// The root's full path for the first step, a directory's name after.
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComparedWith {
    pub snapshot_id: i64,
    /// RFC3339 UTC.
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpaceChild {
    pub path: String,
    pub size_bytes: u64,
    /// Change since `compared_with`: the whole size for a directory that is
    /// new since then. `None` without a comparison.
    pub change_bytes: Option<i128>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileDoc {
    pub name: String,
    /// The directory holding it.
    pub dir: String,
    pub size_bytes: u64,
    /// RFC3339 UTC, when the file system reported it.
    pub modified_at: Option<String>,
}

/// From `root` down to `dir` (which must be `root` or below it).
pub(crate) fn trail(root: &str, dir: &str) -> Vec<TrailStep> {
    let mut steps = Vec::new();
    let mut at = Some(Path::new(dir));
    while let Some(path) = at {
        if paths_equal(path, Path::new(root)) {
            break;
        }
        steps.push(TrailStep {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            path: path.to_string_lossy().into_owned(),
        });
        at = path.parent();
    }
    steps.push(TrailStep {
        name: root.to_string(),
        path: root.to_string(),
    });
    steps.reverse();
    steps
}

/// Build the page for `wanted_root` (or, when it is `None` or not tracked,
/// the most recently snapshotted root) showing `wanted_dir` (the root when
/// it is `None`, outside the root, or not in its latest snapshot), with
/// changes over `window_days` (0: none) and at most `file_limit` files.
/// `None` without any snapshot.
pub fn build(
    data_dir: &Path,
    wanted_root: Option<&str>,
    wanted_dir: Option<&str>,
    window_days: u32,
    file_limit: usize,
) -> Result<Option<SpacePage>> {
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(None);
    };
    let snapshots = storage.list_snapshots()?;
    let Some(newest) = snapshots.iter().max_by_key(|s| s.id) else {
        return Ok(None);
    };
    let root = match wanted_root {
        Some(wanted) if snapshots.iter().any(|s| s.root_path == wanted) => wanted.to_string(),
        _ => newest.root_path.clone(),
    };
    let latest = snapshots
        .iter()
        .filter(|s| s.root_path == root)
        .max_by_key(|s| s.id)
        .expect("the root has a snapshot");

    // The directory shown: one the latest snapshot has, at or below the root.
    let shown = wanted_dir
        .filter(|dir| is_under(Path::new(dir), Path::new(&root)))
        .and_then(|dir| {
            storage
                .get_entry(latest.id, dir)
                .ok()
                .flatten()
                .map(|e| (dir, e.size))
        });
    let (dir, total_bytes) = match shown {
        Some((dir, size)) => (dir.to_string(), size),
        None => (root.clone(), latest.total_size_u64()),
    };
    let file_count = storage
        .get_entry(latest.id, &dir)?
        .map_or_else(|| latest.file_count_u64(), |entry| entry.file_count);

    let mut children = storage.get_direct_children(latest.id, &dir)?;
    diskdrift::index::sort_by(&mut children, |a, b| {
        b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path))
    });
    let in_children: u64 = children.iter().map(|c| c.size).sum();
    let loose_files_bytes = total_bytes.saturating_sub(in_children);

    // Changes: the overview's comparison for the same window, ending at the
    // latest snapshot. A root with one snapshot has nothing to compare.
    let mut compared_with = None;
    let mut changes: HashMap<String, i128> = HashMap::new();
    if window_days > 0 {
        let selection = DiffSelection::Since {
            duration: DurationSecs(i64::from(window_days) * 86_400),
        };
        if let Ok(pair) = diff::select_pair_for_root(&storage, &root, selection) {
            if pair.before.id != pair.after.id && pair.after.id == latest.id {
                for entry in diff::children_deltas(
                    &storage.get_direct_children(pair.before.id, &dir)?,
                    &children,
                    &dir,
                ) {
                    changes.insert(entry.path, entry.delta);
                }
                compared_with = Some(ComparedWith {
                    snapshot_id: pair.before.id,
                    created_at: rfc3339_utc(pair.before.created_at_ms),
                });
            }
        }
    }

    let largest_files: Vec<FileDoc> = storage
        .largest_files(latest.id, &dir, file_limit)?
        .into_iter()
        .map(|f| FileDoc {
            name: f.name,
            dir: f.dir,
            size_bytes: f.size,
            modified_at: f.modified_at_ms.map(rfc3339_utc),
        })
        .collect();
    let files_recorded = !largest_files.is_empty() || storage.snapshot_recorded_files(latest.id)?;

    Ok(Some(SpacePage {
        snapshot_id: latest.id,
        created_at: rfc3339_utc(latest.created_at_ms),
        total_bytes,
        window_days,
        children: children
            .into_iter()
            .map(|c| SpaceChild {
                change_bytes: compared_with
                    .as_ref()
                    .map(|_| changes.get(&c.path).copied().unwrap_or(0)),
                path: c.path,
                size_bytes: c.size,
            })
            .collect(),
        compared_with,
        loose_files_bytes,
        largest_files,
        files_recorded,
        file_count,
        trail: trail(&root, &dir),
        dir,
        root,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::storage::models::{EntryToWrite, LargeFileToWrite, NewSnapshot, SnapshotExtras};
    use tempfile::TempDir;

    /// 2026-12-01T09:00:00Z.
    const NOW: i64 = 1_796_115_600_000;
    const DAY_MS: i64 = 86_400_000;

    fn join(base: &str, name: &str) -> String {
        Path::new(base).join(name).to_string_lossy().into_owned()
    }

    /// A snapshot of `root` with `(child, size)` directories and `loose` bytes
    /// of files directly in it, plus the files `files` as its largest.
    fn save(
        storage: &mut Storage,
        root: &str,
        at: i64,
        children: &[(&str, u64)],
        loose: u64,
        files: &[(&str, &str, u64)],
    ) -> i64 {
        let total = children.iter().map(|c| c.1).sum::<u64>() + loose;
        let mut entries = vec![EntryToWrite {
            path: root.to_string(),
            size: total,
            file_count: 1,
            dir_count: children.len() as u64,
        }];
        entries.extend(children.iter().map(|(name, size)| EntryToWrite {
            path: join(root, name),
            size: *size,
            file_count: 1,
            dir_count: 0,
        }));
        storage
            .save_snapshot_with(
                &NewSnapshot {
                    created_at_ms: at,
                    root_path: root.to_string(),
                    total_size: total,
                    file_count: 1,
                    dir_count: children.len() as u64,
                    scan_duration_ms: 1,
                    skipped_count: 0,
                    entries,
                },
                &SnapshotExtras {
                    volume: None,
                    large_files: files
                        .iter()
                        .map(|(dir, name, size)| LargeFileToWrite {
                            dir: join(root, dir),
                            name: name.to_string(),
                            size: *size,
                            modified_at_ms: Some(at),
                        })
                        .collect(),
                    scan_method: None,
                },
            )
            .unwrap()
    }

    #[test]
    fn no_database_means_nothing_to_show() {
        let data = TempDir::new().unwrap();
        assert!(build(data.path(), None, None, 7, 50).unwrap().is_none());
    }

    #[test]
    fn the_latest_snapshot_split_into_its_parts_with_their_change() {
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        let root = r"C:\Users\you";
        save(
            &mut storage,
            root,
            NOW - 8 * DAY_MS,
            &[("AppData", 100), ("Videos", 40), ("Old", 5)],
            3,
            &[],
        );
        let latest = save(
            &mut storage,
            root,
            NOW,
            &[("AppData", 130), ("Videos", 40), ("New", 20)],
            7,
            &[("AppData", "disk.vhdx", 90), ("Videos", "film.mkv", 30)],
        );
        drop(storage);

        let page = build(data.path(), Some(root), None, 7, 50)
            .unwrap()
            .unwrap();
        assert_eq!(page.snapshot_id, latest);
        assert_eq!(page.total_bytes, 197);
        assert_eq!(page.loose_files_bytes, 7);
        let parts: Vec<(String, u64, Option<i128>)> = page
            .children
            .iter()
            .map(|c| (c.path.clone(), c.size_bytes, c.change_bytes))
            .collect();
        assert_eq!(
            parts,
            vec![
                (join(root, "AppData"), 130, Some(30)),
                (join(root, "Videos"), 40, Some(0)),
                (join(root, "New"), 20, Some(20)),
            ]
        );
        assert!(page.compared_with.is_some());
        assert!(page.files_recorded);
        let names: Vec<&str> = page.largest_files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["disk.vhdx", "film.mkv"]);
        assert_eq!(page.largest_files[0].dir, join(root, "AppData"));

        // Not coloured: no comparison, no changes.
        let plain = build(data.path(), Some(root), None, 0, 1).unwrap().unwrap();
        assert!(plain.compared_with.is_none());
        assert!(plain.children.iter().all(|c| c.change_bytes.is_none()));
        assert_eq!(plain.largest_files.len(), 1);
    }

    #[test]
    fn a_directory_below_the_root_with_its_trail_files_and_changes() {
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        let root = r"C:\Users\you";
        // Nested entries: AppData holds Local and Roaming plus 5 loose bytes.
        let tree = |local: u64| {
            vec![
                ("AppData", local + 20),
                ("AppData\\Local", local),
                ("AppData\\Roaming", 15),
                ("Videos", 40),
            ]
        };
        save(&mut storage, root, NOW - 8 * DAY_MS, &tree(60), 0, &[]);
        save(
            &mut storage,
            root,
            NOW,
            &tree(80),
            0,
            &[
                ("AppData\\Local", "ext4.vhdx", 70),
                ("AppData\\Roaming", "cache.bin", 9),
                ("Videos", "film.mkv", 30),
            ],
        );
        drop(storage);

        let appdata = join(root, "AppData");
        let page = build(data.path(), Some(root), Some(&appdata), 7, 50)
            .unwrap()
            .unwrap();
        assert_eq!(page.dir, appdata);
        let trail: Vec<(&str, &str)> = page
            .trail
            .iter()
            .map(|t| (t.name.as_str(), t.path.as_str()))
            .collect();
        assert_eq!(trail, [(root, root), ("AppData", appdata.as_str())]);
        assert_eq!(page.total_bytes, 100);
        assert_eq!(page.loose_files_bytes, 5);
        let parts: Vec<(String, u64, Option<i128>)> = page
            .children
            .iter()
            .map(|c| (c.path.clone(), c.size_bytes, c.change_bytes))
            .collect();
        assert_eq!(
            parts,
            vec![
                (join(&appdata, "Local"), 80, Some(20)),
                (join(&appdata, "Roaming"), 15, Some(0)),
            ]
        );
        let names: Vec<&str> = page.largest_files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["ext4.vhdx", "cache.bin"],
            "only files below AppData"
        );

        // A directory outside the root, or not in the snapshot: the root.
        for wrong in [r"D:\elsewhere".to_string(), join(root, "Gone")] {
            let page = build(data.path(), Some(root), Some(&wrong), 7, 50)
                .unwrap()
                .unwrap();
            assert_eq!(page.dir, root);
            assert_eq!(page.trail.len(), 1);
        }
    }

    #[test]
    fn a_single_snapshot_and_an_untracked_root() {
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        save(
            &mut storage,
            r"D:\Media",
            NOW - DAY_MS,
            &[("Films", 50)],
            0,
            &[],
        );
        save(&mut storage, r"D:\Projects", NOW, &[("app", 10)], 0, &[]);
        drop(storage);

        // An untracked root falls back to the most recently snapshotted one.
        let page = build(data.path(), Some(r"Z:\gone"), None, 7, 50)
            .unwrap()
            .unwrap();
        assert_eq!(page.root, r"D:\Projects");
        assert!(
            page.compared_with.is_none(),
            "one snapshot: nothing to compare"
        );
        assert_eq!(page.children[0].change_bytes, None);
        assert!(!page.files_recorded);
    }
}
