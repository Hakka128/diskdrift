//! The replay page reads a single level of a snapshot series. It never walks
//! the live filesystem, even when the selected path no longer exists.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use diskdrift::error::Result;
use diskdrift::pathutil::is_under;
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::{overview::rfc3339_utc, space};

// One snapshot overlaps adjacent pages, so even a change at a boundary
// can be replayed. Never send a whole drive's directory tree to the webview.
const FRAMES: usize = 120;
const CHILDREN: usize = 256;

#[derive(Serialize)]
pub struct Page {
    root: String,
    dir: String,
    trail: Vec<space::TrailStep>,
    methods: BTreeMap<String, usize>,
    method: String,
    page: usize,
    pages: usize,
    frames: Vec<Frame>,
    children: Vec<Series>,
    grouped: usize,
}

#[derive(Serialize)]
struct Frame {
    id: i64,
    created_at: String,
    total: Option<u64>,
    free: Option<u64>,
    skipped: i64,
    loose: u64,
    other: u64,
}

#[derive(Serialize)]
struct Series {
    path: String,
    // None means no record, including an unreadable path. An empty folder
    // has Some(0) and must not appear to have disappeared.
    sizes: Vec<Option<u64>>,
}

pub fn build(
    data: &Path,
    wanted_root: Option<&str>,
    wanted_dir: Option<&str>,
    wanted_method: Option<&str>,
    page: usize,
) -> Result<Option<Page>> {
    let Some(db) = Storage::open_if_exists(data)? else {
        return Ok(None);
    };
    // Pin a single read view across the metadata and indexed child queries.
    let _read = db.connection().unchecked_transaction()?;
    let mut snapshots = db.list_snapshots()?;
    let Some(latest) = snapshots.last() else {
        return Ok(None);
    };
    let root = wanted_root
        .filter(|r| snapshots.iter().any(|s| s.root_path == *r))
        .unwrap_or(&latest.root_path)
        .to_owned();
    snapshots.retain(|s| s.root_path == root);
    let mut methods = BTreeMap::new();
    for s in &snapshots {
        *methods.entry(s.scan_method.clone()).or_default() += 1;
    }
    // A walk and an index scan can have different coverage. As on the
    // Overview page, automatic comparisons stay within one method.
    let method = wanted_method
        .filter(|m| methods.contains_key(*m))
        .unwrap_or(&snapshots.last().expect("tracked root").scan_method)
        .to_owned();
    snapshots.retain(|s| s.scan_method == method);
    snapshots.sort_by_key(|s| (s.created_at_ms, s.id));
    let pages = (snapshots.len() - 1).div_ceil(FRAMES - 1).max(1);
    let page = page.min(pages - 1);
    let end = snapshots.len() - page * (FRAMES - 1);
    let window = &snapshots[end.saturating_sub(FRAMES)..end];
    let dir = wanted_dir
        .filter(|d| is_under(Path::new(d), Path::new(&root)))
        .unwrap_or(&root)
        .to_owned();
    let free: HashMap<_, _> = db
        .volume_series(&root, -1)?
        .into_iter()
        .map(|p| (p.snapshot_id, p.space.free))
        .collect();
    let mut frames = Vec::with_capacity(window.len());
    let mut peaks = HashMap::<String, u64>::new();
    for s in window {
        let total = if dir == root {
            Some(s.total_size_u64())
        } else {
            db.get_entry(s.id, &dir)?.map(|entry| entry.size)
        };
        let mut other = 0u64;
        if total.is_some() {
            for entry in db.get_direct_children(s.id, &dir)? {
                other = other.saturating_add(entry.size);
                let peak = peaks.entry(entry.path).or_default();
                *peak = (*peak).max(entry.size);
            }
        }
        frames.push(Frame {
            id: s.id,
            created_at: rfc3339_utc(s.created_at_ms),
            total,
            free: free.get(&s.id).copied(),
            skipped: s.skipped_count,
            loose: total.unwrap_or(0).saturating_sub(other),
            other,
        });
    }

    // Rank by the largest historical size, never just the last frame.
    // A second indexed pass bounds memory even for broad, transient trees.
    let mut ranked: Vec<_> = peaks.into_iter().collect();
    let grouped = ranked.len().saturating_sub(CHILDREN);
    ranked.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut children: Vec<_> = ranked
        .into_iter()
        .take(CHILDREN)
        .map(|(path, _)| Series {
            path,
            sizes: vec![None; window.len()],
        })
        .collect();
    let mut lookup: HashMap<_, _> = children
        .iter_mut()
        .map(|c| (c.path.as_str(), &mut c.sizes))
        .collect();
    for (i, frame) in frames.iter_mut().enumerate() {
        if frame.total.is_none() {
            continue;
        }
        for child in db.get_direct_children(frame.id, &dir)? {
            if let Some(sizes) = lookup.get_mut(child.path.as_str()) {
                sizes[i] = Some(child.size);
                frame.other = frame.other.saturating_sub(child.size);
            }
        }
    }
    Ok(Some(Page {
        trail: space::trail(&root, &dir),
        root,
        dir,
        methods,
        method,
        page,
        pages,
        frames,
        children,
        grouped,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras};

    fn save(db: &mut Storage, root: &str, at: i64, method: &str, dirs: &[(&str, u64)]) -> i64 {
        let size = dirs.iter().map(|(_, n)| n).sum::<u64>() + 3;
        let entry = |path: String, size| EntryToWrite {
            path,
            size,
            file_count: 1,
            dir_count: 0,
        };
        let mut entries = vec![entry(root.to_owned(), size)];
        entries.extend(dirs.iter().map(|(name, n)| {
            entry(
                Path::new(root).join(name).to_string_lossy().into_owned(),
                *n,
            )
        }));
        db.save_snapshot_with(
            &NewSnapshot {
                created_at_ms: at,
                root_path: root.to_owned(),
                total_size: size,
                file_count: 1,
                dir_count: dirs.len() as u64,
                scan_duration_ms: 1,
                skipped_count: 0,
                entries,
            },
            &SnapshotExtras {
                scan_method: Some(method.to_owned()),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn history_keeps_missing_distinct_from_zero_and_never_crosses_roots_or_methods() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(build(dir, None, None, None, 0).unwrap().is_none());
        let mut db = Storage::init(dir).unwrap();
        let first = save(&mut db, "work", 5, "index", &[("temp", 30), ("empty", 0)]);
        save(&mut db, "elsewhere", 6, "index", &[("temp", 888)]);
        save(&mut db, "work", 7, "walk", &[("temp", 300)]);
        let last = save(&mut db, "work", 8, "index", &[("export", 10), ("empty", 0)]);
        let page = build(dir, Some("work"), None, None, 0).unwrap().unwrap();
        assert_eq!(
            page.frames.iter().map(|f| f.id).collect::<Vec<_>>(),
            [first, last]
        );
        assert_eq!(page.frames[1].loose, 3);
        let row = |name: &str| {
            page.children
                .iter()
                .find(|c| Path::new(&c.path).ends_with(name))
                .unwrap()
        };
        assert_eq!(row("temp").sizes, [Some(30), None]);
        assert_eq!(row("empty").sizes, [Some(0), Some(0)]);
        assert_eq!(row("export").sizes, [None, Some(10)]);
        let nested = build(dir, Some("work"), Some(&row("temp").path), None, 0)
            .unwrap()
            .unwrap();
        assert_eq!(nested.trail.len(), 2);
        assert_eq!(nested.frames[0].total, Some(30));
        assert_eq!(nested.frames[0].loose, 30);
        assert_eq!(nested.frames[1].total, None);
        let walk = build(dir, Some("work"), Some("elsewhere"), Some("walk"), 0)
            .unwrap()
            .unwrap();
        assert_eq!(walk.dir, "work");
        assert_eq!(walk.frames.len(), 1);
        assert_eq!(walk.frames[0].total, Some(303));
    }

    #[test]
    fn bounded_history_preserves_totals_and_has_an_older_page() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Storage::init(tmp.path()).unwrap();
        let first = save(&mut db, "r", 0, "walk", &[("old", 2)]);
        for k in 1..FRAMES {
            save(&mut db, "r", k as i64, "walk", &[("dir", 4)]);
        }
        let names: Vec<_> = (0..CHILDREN + 12).map(|n| format!("folder{n}")).collect();
        let rows: Vec<_> = names.iter().map(|n| (n.as_str(), 10)).collect();
        save(&mut db, "r", FRAMES as i64, "walk", &rows);
        let page = build(tmp.path(), None, None, None, 0).unwrap().unwrap();
        assert_eq!(page.frames.len(), FRAMES);
        assert_eq!(page.children.len(), CHILDREN);
        assert!(page.pages > 1);
        for (i, f) in page.frames.iter().enumerate() {
            let visible: u64 = page.children.iter().filter_map(|c| c.sizes[i]).sum();
            assert_eq!(f.total, Some(visible + f.loose + f.other));
        }
        let older = build(tmp.path(), None, None, None, 1).unwrap().unwrap();
        assert_eq!(older.frames[0].id, first);
    }
}
