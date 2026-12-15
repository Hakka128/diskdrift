//! A journal is an invalidation stream, never a source of file sizes.
//! Re-enumerate affected direct children. Any unproven condition returns
//! InvalidData, asking the caller for a normal full index.
use crate::index::{DirectFiles, FileItem};
use crate::scanner::{
    journal::{self, Batch},
    DirAgg, DirEntry, LargeFile, ScanMethod, ScanOptions, ScanResult, ScanSummary,
    DIR_LARGEST_MIN_BYTES, LARGEST_FILES,
};
use crate::storage::Storage;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
fn stale() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "full index required")
}
fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn affected(batch: &Batch, dirs: &HashMap<u64, usize>) -> io::Result<HashSet<usize>> {
    let mut open = HashSet::new();
    let mut dirty = HashSet::new();
    for change in &batch.changes {
        // A rename, directory topology change or new link can invalidate the
        // previous membership proof. Don't guess based on one half of a move.
        if change.reason & 0x10000 != 0 || dirs.contains_key(&change.file) {
            return Err(stale());
        }
        let Some(&pos) = dirs.get(&change.parent) else {
            continue;
        };
        if change.attributes & (0x10 | 0x400) != 0
            || change.reason & (0x1000 | 0x2000 | 0x100000) != 0
        {
            return Err(stale());
        }
        if change.reason & 0x80000000 != 0 {
            open.remove(&change.file);
        } else {
            open.insert(change.file);
        }
        dirty.insert(pos);
    }
    if !open.is_empty() {
        return Err(stale());
    }
    Ok(dirty)
}

fn load(store: &Storage, snapshot: i64) -> rusqlite::Result<(Vec<DirEntry>, Vec<u64>)> {
    let mut q = store.connection().prepare(
        "SELECT p.path,e.size,e.file_count,e.dir_count,j.reference
        FROM journal_dirs j JOIN entries e ON e.snapshot_id=j.snapshot_id AND e.path_id=j.path_id
        JOIN paths p ON p.id=j.path_id WHERE j.snapshot_id=?1",
    )?;
    let mut rows = q.query([snapshot])?;
    let mut dirs = Vec::new();
    let mut ids = Vec::new();
    while let Some(row) = rows.next()? {
        dirs.push(DirEntry {
            path: PathBuf::from(row.get::<_, String>(0)?),
            agg: DirAgg {
                total_size: crate::storage::models::i64_to_u64(row.get(1)?),
                file_count: crate::storage::models::i64_to_u64(row.get(2)?),
                dir_count: crate::storage::models::i64_to_u64(row.get(3)?),
                skipped: 0,
            },
        });
        ids.push(row.get::<_, i64>(4)? as u64);
    }
    Ok((dirs, ids))
}

fn read_direct(path: &Path, id: u64, cancel: &AtomicBool) -> io::Result<Vec<FileItem>> {
    // A case-only rename keeps the stored spelling and the file reference.
    // Keep both identity checks and reject a different canonical target.
    let canonical = crate::snapshot::SnapshotService::resolve_root(path).map_err(|_| stale())?;
    if journal::reference(path)? != id || !crate::pathutil::paths_equal(&canonical, path) {
        return Err(stale());
    }
    let mut files = vec![];
    for item in std::fs::read_dir(path)? {
        check(cancel)?;
        let item = item?;
        let meta = item.metadata()?;
        if meta.is_symlink() || meta.is_dir() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(stale());
            }
        }
        if !meta.is_file() {
            return Err(stale());
        }
        let mut f =
            FileItem::from_metadata(item.file_name().into_string().map_err(|_| stale())?, &meta);
        // MFT records have second precision in this application's index.
        f.modified_ms = f.modified_ms.map(|v| v / 1000 * 1000).filter(|&v| v > 0);
        files.push(f);
    }
    if journal::reference(path)? != id {
        return Err(stale());
    }
    crate::index::sort_by(&mut files, |a, b| {
        b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name))
    });
    Ok(files)
}

pub(super) fn apply(
    store: &Storage,
    opts: &ScanOptions,
    batch: &Batch,
    cancel: &AtomicBool,
) -> io::Result<ScanResult> {
    let started = Instant::now();
    check(cancel)?;
    let root = &opts.root;
    let key = root.to_str().ok_or_else(stale)?;
    let base = store
        .baseline(key, &store.data_dir().to_string_lossy())
        .map_err(io::Error::other)?
        .ok_or_else(stale)?;
    if base.volume != batch.volume
        || base.journal != batch.journal
        || base.cursor != batch.start
        || batch.next < batch.start
        || journal::reference(root)? != base.root_ref
        || crate::scanner::volume_of(root)? != base.volume
    {
        return Err(stale());
    }
    let old = store
        .get_snapshot(base.snapshot)
        .map_err(io::Error::other)?
        .ok_or_else(stale)?;
    let (mut entries, identities) = load(store, base.snapshot).map_err(io::Error::other)?;
    if entries.len() as i64
        != store
            .snapshot_entries_count(base.snapshot)
            .map_err(io::Error::other)?
        || entries.is_empty()
    {
        return Err(stale());
    }
    let by_id: HashMap<_, _> = identities
        .iter()
        .copied()
        .enumerate()
        .map(|(a, b)| (b, a))
        .collect();
    let root_i = *by_id.get(&base.root_ref).ok_or_else(stale)?;
    if entries[root_i].path != *root || old.skipped_count != 0 {
        return Err(stale());
    }
    let dirty = affected(batch, &by_id)?;
    let mut direct = DirectFiles::delta(base.snapshot);
    let mut files = store
        .largest_files(base.snapshot, key, usize::MAX)
        .map_err(io::Error::other)?
        .into_iter()
        .map(|v| LargeFile {
            dir: v.dir.into(),
            name: v.name,
            size: v.size,
            modified_at_ms: v.modified_at_ms,
        })
        .collect::<Vec<_>>();
    if !dirty.is_empty() {
        // A partial list is sufficient only if we can certify the old cutoffs.
        let complete =
            files.iter().try_fold(0u64, |n, f| n.checked_add(f.size)) == Some(old.total_size_u64());
        let paths: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.clone(), i))
            .collect();
        let mut originals = HashMap::new();
        for &i in &dirty {
            let e = &entries[i];
            if !e.path.starts_with(root)
                || opts
                    .exclude
                    .as_deref()
                    .is_some_and(|x| e.path.starts_with(x))
            {
                return Err(stale());
            }
            originals.insert(i, (e.agg.total_size, e.agg.file_count));
        }
        for e in &entries {
            if let Some(t) = e
                .path
                .parent()
                .and_then(|p| paths.get(p))
                .and_then(|i| originals.get_mut(i))
            {
                t.0 = t.0.checked_sub(e.agg.total_size).ok_or_else(stale)?;
                t.1 = t.1.checked_sub(e.agg.file_count).ok_or_else(stale)?;
            }
        }
        let cutoff = files.iter().map(|f| f.size).min().unwrap_or(0);
        if !complete && files.len() < LARGEST_FILES {
            return Err(stale());
        }
        // Ten retained samples under each ranked ancestor certify its
        // cutoff when only smaller, unranked entries have changed.
        let mut protected = HashSet::new();
        if !complete {
            let mut counts = HashMap::new();
            for f in &files {
                for p in f.dir.ancestors().take_while(|p| p.starts_with(root)) {
                    let n = counts.entry(p).or_insert(0usize);
                    *n += 1;
                    if *n == crate::scanner::DIR_LARGEST_FILES {
                        protected.insert(p.to_owned());
                    }
                }
            }
        }
        for (&i, &(old_size, old_count)) in &originals {
            check(cancel)?;
            let dir = entries[i].path.clone();
            let names = read_direct(&dir, identities[i], cancel)?;
            let new_size = names
                .iter()
                .try_fold(0u64, |n, f| n.checked_add(f.size))
                .ok_or_else(stale)?;
            let mut parent = Some(dir.as_path());
            while let Some(p) = parent {
                let slot = *paths.get(p).ok_or_else(stale)?;
                let agg = &mut entries[slot].agg;
                let size = agg
                    .total_size
                    .checked_sub(old_size)
                    .and_then(|n| n.checked_add(new_size))
                    .ok_or_else(stale)?;
                if !complete {
                    let ranked = agg.total_size >= DIR_LARGEST_MIN_BYTES;
                    if ranked != (size >= DIR_LARGEST_MIN_BYTES)
                        || (ranked && !protected.contains(p))
                    {
                        return Err(stale());
                    }
                }
                agg.total_size = size;
                agg.file_count = agg
                    .file_count
                    .checked_sub(old_count)
                    .and_then(|n| n.checked_add(names.len() as u64))
                    .ok_or_else(stale)?;
                if p == root {
                    break;
                }
                parent = p.parent();
            }
            if complete {
                files.retain(|f| f.dir != dir);
                files.extend(names.iter().filter(|f| f.size > 0).map(|f| LargeFile {
                    dir: dir.clone(),
                    name: f.name.clone(),
                    size: f.size,
                    modified_at_ms: f.modified_ms,
                }));
            } else {
                let known: HashMap<_, _> = files
                    .iter()
                    .filter(|f| f.dir == dir)
                    .map(|f| (f.name.as_str(), (f.size, f.modified_at_ms)))
                    .collect();
                let mut retained = 0;
                for f in &names {
                    if let Some(expected) = known.get(f.name.as_str()) {
                        if *expected != (f.size, f.modified_ms) {
                            return Err(stale());
                        }
                        retained += 1;
                    } else if f.size >= cutoff {
                        return Err(stale());
                    }
                }
                if retained != known.len() {
                    return Err(stale());
                }
            }
            direct.add(&dir, names.into_iter().filter(|f| f.size > 0));
        }
        if complete && files.len() > LARGEST_FILES {
            return Err(stale());
        }
        files.sort_by_key(|f| std::cmp::Reverse(f.size));
    }
    check(cancel)?;
    let agg = &entries[root_i].agg;
    let summary = ScanSummary {
        total_size: agg.total_size,
        file_count: agg.file_count,
        dir_count: agg.dir_count,
        skipped_count: 0,
        elapsed: started.elapsed(),
    };
    Ok(ScanResult {
        root: root.clone(),
        entries,
        summary,
        warnings: vec![],
        largest_files: files,
        method: ScanMethod::Index,
        direct,
        identities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::journal::Change;
    #[test]
    fn missing_close_and_ambiguous_identities_require_rebuild() {
        let dirs = HashMap::from([(10, 0)]);
        let mut batch = Batch {
            volume: "v".into(),
            journal: 1,
            start: 0,
            next: 1,
            changes: vec![Change {
                file: 21,
                parent: 10,
                reason: 1,
                attributes: 0,
            }],
        };
        assert!(affected(&batch, &dirs).is_err());
        batch.changes[0].reason = 0x80000001;
        assert_eq!(affected(&batch, &dirs).unwrap(), HashSet::from([0]));
        for unsafe_reason in [0x1000, 0x2000, 0x10000, 0x100000] {
            batch.changes[0].reason = 0x8000_0000 | unsafe_reason;
            assert!(affected(&batch, &dirs).is_err());
        }
        batch.changes[0].reason = 0x8000_0001;
        batch.changes[0].attributes = 16;
        assert!(affected(&batch, &dirs).is_err());
    }
}

#[cfg(all(test, windows))]
mod integration {
    use super::*;
    use crate::{
        scanner::journal::Change,
        snapshot::SnapshotService,
        storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras},
    };
    #[test]
    fn case_only_root_rename_allows_a_direct_reread_of_the_stored_path() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("Original");
        std::fs::create_dir(&old).unwrap();
        let stored = SnapshotService::resolve_root(&old).unwrap();
        let id = journal::reference(&stored).unwrap();
        let new = temp.path().join("original");
        std::fs::rename(&old, &new).unwrap();
        if !old.exists() {
            return;
        } // case-sensitive directory
        std::fs::write(new.join("current.txt"), b"abc").unwrap();
        let entries = read_direct(&stored, id, &AtomicBool::new(false)).unwrap();
        assert_eq!(entries[0].name, "current.txt");
        assert!(read_direct(&stored, id ^ 1, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn checkpoint_survives_restart_and_drift_requires_a_full_read() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("db");
        let root = SnapshotService::resolve_root(d.path()).unwrap();
        let id = journal::reference(&root).unwrap();
        let name = root.to_string_lossy().to_string();
        let untouched = root.join("untouched");
        std::fs::create_dir(&untouched).unwrap();
        let sibling_id = journal::reference(&untouched).unwrap();
        let nd = NewSnapshot {
            created_at_ms: 10,
            root_path: name.clone(),
            total_size: 0,
            file_count: 0,
            dir_count: 1,
            scan_duration_ms: 0,
            skipped_count: 0,
            entries: vec![
                EntryToWrite {
                    path: name.clone(),
                    size: 0,
                    file_count: 0,
                    dir_count: 1,
                },
                EntryToWrite {
                    path: untouched.to_string_lossy().into_owned(),
                    size: 0,
                    file_count: 0,
                    dir_count: 0,
                },
            ],
        };
        let mut b = Batch {
            volume: crate::scanner::volume_of(&root).unwrap(),
            journal: u64::MAX - 3,
            start: 5,
            next: 5,
            changes: vec![],
        };
        let mut store = Storage::init(&data).unwrap();
        let extras = SnapshotExtras {
            scan_method: Some("index".into()),
            ..Default::default()
        };
        let policy = data.to_string_lossy();
        store
            .save_checkpoint(&nd, &extras, Some((&b, &[id, sibling_id], &policy)))
            .unwrap();
        drop(store);
        let cancel = AtomicBool::new(false);
        let mut service = SnapshotService::new(data.clone()).unwrap();
        let empty = service.run_journal(&root, &b, None, &cancel).unwrap();
        assert_eq!(empty.file_count, 0);
        assert_eq!(service.unchanged_from(), Some(1));
        std::fs::write(root.join("test.txt"), b"abc").unwrap();
        b.changes.push(Change {
            file: 12345,
            parent: id,
            reason: 0x80000100,
            attributes: 0,
        });
        b.next = 11;
        let out = service.run_journal(&root, &b, None, &cancel).unwrap();
        assert_eq!((out.file_count, out.total_size), (1, 3));
        assert_eq!(service.unchanged_from(), None);
        let mut prior = DirectFiles::default();
        prior.add(&untouched, []);
        let direct = service
            .take_direct()
            .unwrap()
            .with_previous(Some((empty.snapshot_id, prior)));
        assert_eq!(direct.get(&root).unwrap()[0].name, "test.txt");
        assert_eq!(direct.get(&untouched), Some([].as_slice()));
        assert!(service.run_journal(&root, &b, None, &cancel).is_err());
        b.start = 11;
        assert!(service
            .run_journal(&root, &b, None, &AtomicBool::new(true))
            .is_err());
        drop(service);
        let db = Storage::open(&data).unwrap();
        assert_eq!(db.count_snapshots().unwrap(), 3);
        assert_eq!(db.baseline(&name, &policy).unwrap().unwrap().cursor, 11);
        db.connection()
            .execute("UPDATE journal_roots SET policy=?1", [policy.as_ref()])
            .unwrap();
        assert!(
            db.baseline(&name, &policy).unwrap().is_none(),
            "discard old decoder checkpoints"
        );
        assert_eq!(db.count_snapshots().unwrap(), 3);
    }
}
