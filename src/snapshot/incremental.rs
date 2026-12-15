//! A journal is an invalidation stream, never a source of file sizes.
//! Re-enumerate affected direct children. Any unproven condition returns
//! InvalidData, asking the caller for a normal full index.
//!
//! The journal also says nothing while a program keeps writing to a file it
//! holds open. Folders with such files are read again every time, sizes are
//! asked of the files themselves, and the largest files on record are
//! checked one by one. What could still slip through (a small file opened
//! before the journal's oldest record) ends with the next full read, at
//! most a day later (`FULL_READ_EVERY_MS` in the service).
use crate::error::Result;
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
        dirty.insert(pos);
    }
    Ok(dirty)
}

/// The folders whose recorded largest files no longer have the size on
/// record. Databases and disk images stay open for weeks, longer than the
/// journal remembers.
pub(super) fn resized(files: &[LargeFile], cancel: &AtomicBool) -> io::Result<HashSet<PathBuf>> {
    let mut dirs = HashSet::new();
    for f in files {
        check(cancel)?;
        let same = match journal::current_metadata(&f.dir.join(&f.name)) {
            Ok(now) => now.len() == f.size,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if !same {
            dirs.insert(f.dir.clone());
        }
    }
    Ok(dirs)
}

pub(super) fn recorded_files(store: &Storage, snapshot: i64, root: &str) -> Result<Vec<LargeFile>> {
    Ok(store
        .largest_files(snapshot, root, usize::MAX)?
        .into_iter()
        .map(|v| LargeFile {
            dir: v.dir.into(),
            name: v.name,
            size: v.size,
            modified_at_ms: v.modified_at_ms,
        })
        .collect())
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
        let meta = journal::current_metadata(&item.path())?;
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
    let mut dirty = affected(batch, &by_id)?;
    let mut open: HashMap<_, _> = store
        .open_files(base.snapshot)
        .map_err(io::Error::other)?
        .into_iter()
        .map(|f| (f.file, f))
        .collect();
    // Closed since: its last record is in this batch, and so is its folder.
    journal::follow(&mut open, &batch.changes);
    dirty.extend(open.values().filter_map(|f| by_id.get(&f.parent)));
    let mut direct = DirectFiles::delta(base.snapshot);
    let mut files = recorded_files(store, base.snapshot, key).map_err(io::Error::other)?;
    let resized = resized(&files, cancel)?;
    if !resized.is_empty() {
        let known = entries.iter().enumerate();
        dirty.extend(known.filter_map(|(i, e)| resized.contains(&e.path).then_some(i)));
    }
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
    fn an_open_file_is_read_again_and_ambiguous_identities_require_rebuild() {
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
                usn: 0,
                time_ms: 0,
            }],
            open: None,
        };
        assert_eq!(affected(&batch, &dirs).unwrap(), HashSet::from([0]));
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
        storage::{
            database::Checkpoint,
            models::{EntryToWrite, LargeFileToWrite, NewSnapshot, SnapshotExtras},
        },
    };
    use journal::{OpenFile, OpenList};
    use std::{fs::File, io::Write};

    const CLOSED: u32 = 0x8000_0000;
    const EXTENDED: u32 = 0x2;
    const CREATED: u32 = 0x100;

    /// One folder with a checkpoint as a full read leaves it.
    ///
    /// It keeps its own account of what each file holds. Asking a file opens
    /// and closes it, and that alone brings the folder's listing up to date:
    /// the very thing these tests must not do.
    struct Folder {
        _temp: tempfile::TempDir,
        root: PathBuf,
        id: u64,
        data: PathBuf,
        service: SnapshotService,
        next: i64,
        files: std::collections::BTreeMap<String, u64>,
    }

    impl Folder {
        fn new() -> Folder {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("root");
            std::fs::create_dir(&root).unwrap();
            let root = SnapshotService::resolve_root(&root).unwrap();
            let data = temp.path().join("data");
            Folder {
                id: journal::reference(&root).unwrap(),
                service: SnapshotService::new(data.clone()).unwrap(),
                _temp: temp,
                root,
                data,
                next: 5,
                files: Default::default(),
            }
        }

        /// With as many files of 8 KiB as a snapshot records, so that no
        /// smaller one, like the note, is on record.
        fn crowded() -> Folder {
            let mut d = Folder::new();
            d.write("note.txt", 3);
            for i in 0..LARGEST_FILES {
                d.write(&format!("photo {i}.jpeg"), 8 << 10);
            }
            d
        }

        fn write(&mut self, name: &str, bytes: usize) {
            std::fs::write(self.root.join(name), vec![b'x'; bytes]).unwrap();
            self.files.insert(name.into(), bytes as u64);
        }

        /// Open for writing and kept open by the caller, with its reference.
        fn open(&mut self, name: &str) -> (File, OpenFile) {
            let f = File::create(self.root.join(name)).unwrap();
            self.files.insert(name.into(), 0);
            let reference = self.reference(name);
            (f, reference)
        }

        fn grow(&mut self, name: &str, f: &mut File, kib: usize) {
            f.write_all(&vec![b'x'; kib << 10]).unwrap();
            *self.files.get_mut(name).unwrap() += (kib as u64) << 10;
        }

        fn total(&self) -> u64 {
            self.files.values().sum()
        }

        fn reference(&self, name: &str) -> OpenFile {
            OpenFile {
                file: journal::reference(&self.root.join(name)).unwrap(),
                parent: self.id,
                usn: 1,
                time_ms: chrono::Utc::now().timestamp_millis(),
            }
        }

        fn batch(&mut self, changes: &[(OpenFile, u32)]) -> Batch {
            let start = self.next;
            self.next += 10;
            Batch {
                volume: crate::scanner::volume_of(&self.root).unwrap(),
                journal: 42,
                start,
                next: self.next,
                changes: changes
                    .iter()
                    .map(|&(f, reason)| Change {
                        file: f.file,
                        parent: f.parent,
                        reason,
                        attributes: 0x20,
                        usn: start,
                        time_ms: f.time_ms,
                    })
                    .collect(),
                open: None,
            }
        }

        fn full_read(&mut self, open: &[OpenFile], full_at_ms: i64) {
            let total = self.total();
            let mut largest: Vec<_> = self.files.clone().into_iter().collect();
            largest.sort_by_key(|f| std::cmp::Reverse(f.1));
            largest.truncate(LARGEST_FILES);
            let path = self.root.to_string_lossy().into_owned();
            let batch = self.batch(&[]);
            let mut store = Storage::open(&self.data).unwrap();
            store
                .save_checkpoint(
                    &NewSnapshot {
                        created_at_ms: full_at_ms,
                        root_path: path.clone(),
                        total_size: total,
                        file_count: self.files.len() as u64,
                        dir_count: 0,
                        scan_duration_ms: 0,
                        skipped_count: 0,
                        entries: vec![EntryToWrite {
                            path: path.clone(),
                            size: total,
                            file_count: self.files.len() as u64,
                            dir_count: 0,
                        }],
                    },
                    &SnapshotExtras {
                        scan_method: Some("index".into()),
                        large_files: largest
                            .into_iter()
                            .map(|(name, size)| {
                                // To the second, as the volume index is read.
                                let file = self.root.join(&name).metadata().unwrap();
                                let modified_at_ms = FileItem::from_metadata(name.clone(), &file)
                                    .modified_ms
                                    .map(|ms| ms / 1000 * 1000);
                                LargeFileToWrite {
                                    dir: path.clone(),
                                    name,
                                    size,
                                    modified_at_ms,
                                }
                            })
                            .collect(),
                        ..Default::default()
                    },
                    Some(&Checkpoint {
                        batch: &batch,
                        identities: &[self.id],
                        policy: &self.data.to_string_lossy(),
                        open,
                        full_at_ms,
                    }),
                )
                .unwrap();
        }

        /// An incremental snapshot's total size, with these journal records.
        fn snapshot(&mut self, changes: &[(OpenFile, u32)]) -> u64 {
            let batch = self.batch(changes);
            let out = self
                .service
                .run_journal(&self.root, &batch, None, &AtomicBool::new(false))
                .unwrap();
            out.total_size
        }

        fn open_files(&self) -> Vec<u64> {
            let store = Storage::open(&self.data).unwrap();
            let last = store.latest_snapshot().unwrap().unwrap().id;
            let open = store.open_files(last).unwrap();
            open.iter().map(|f| f.file).collect()
        }
    }

    fn now() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    /// The journal logs the first write of an opening and nothing more until
    /// the file is closed: here the record came before the full read.
    #[test]
    fn a_file_that_grows_while_open_is_seen_growing() {
        let mut d = Folder::crowded();
        let (mut log, id) = d.open("app.log");
        d.grow("app.log", &mut log, 1);
        d.full_read(&[id], now());

        for _ in 0..2 {
            d.grow("app.log", &mut log, 2);
            assert_eq!(d.snapshot(&[]), d.total());
            assert_eq!(d.open_files(), [id.file], "still open");
        }

        d.grow("app.log", &mut log, 1);
        drop(log);
        assert_eq!(d.snapshot(&[(id, CLOSED | EXTENDED)]), d.total());
        assert!(d.open_files().is_empty(), "closed");
        assert_eq!(d.snapshot(&[]), d.total());
        assert!(
            d.service.unchanged_from().is_some(),
            "nothing to read again"
        );
    }

    /// Opened after the full read: its one record is in a later batch.
    #[test]
    fn a_file_opened_after_the_checkpoint_is_followed_until_it_closes() {
        let mut d = Folder::crowded();
        d.full_read(&[], now());
        let (mut download, id) = d.open("video.part");
        d.grow("video.part", &mut download, 1);
        assert_eq!(d.snapshot(&[(id, CREATED | EXTENDED)]), d.total());
        for _ in 0..2 {
            d.grow("video.part", &mut download, 2);
            assert_eq!(d.snapshot(&[]), d.total());
        }
    }

    /// A folder listing shows an open file at the size it had when it was
    /// last closed. The journal no longer knows that this one is open.
    #[test]
    fn a_neighbours_change_does_not_shrink_an_open_file() {
        let mut d = Folder::crowded();
        let (mut log, _) = d.open("app.log");
        d.grow("app.log", &mut log, 5);
        d.full_read(&[], now());
        d.write("note.txt", 6);
        let note = d.reference("note.txt");
        assert_eq!(d.snapshot(&[(note, CLOSED | EXTENDED)]), d.total());
    }

    /// A database opened weeks ago: its record has left the journal.
    #[test]
    fn a_recorded_largest_file_is_checked_without_any_record() {
        let mut d = Folder::new();
        let (mut db, _) = d.open("mail.db");
        d.grow("mail.db", &mut db, 2 << 10);
        d.full_read(&[], now());
        assert_eq!(d.snapshot(&[]), d.total());
        assert!(d.service.unchanged_from().is_some());
        d.grow("mail.db", &mut db, 1 << 10);
        assert_eq!(d.snapshot(&[]), 3 << 20);
    }

    /// One of the recorded files is gone: its folder changed, no more.
    #[test]
    fn a_deleted_largest_file_does_not_ask_for_a_full_read() {
        let mut d = Folder::new();
        d.write("a.bin", 5_000);
        d.write("b.bin", 3_000);
        let a = d.reference("a.bin");
        d.full_read(&[], now());
        std::fs::remove_file(d.root.join("a.bin")).unwrap();
        d.files.remove("a.bin");
        assert_eq!(d.snapshot(&[(a, CLOSED | 0x200)]), 3_000);
    }

    #[test]
    fn a_full_read_is_due_after_a_day() {
        let day = 24 * 60 * 60 * 1000;
        for (age, due) in [
            (0, false),
            (day - 60_000, false),
            (day, true),
            (-60_000, true),
        ] {
            let mut d = Folder::new();
            d.full_read(&[], now() - age);
            let base = d.service.journal_baseline(&d.root).unwrap();
            assert_eq!(base.is_none(), due, "{age} ms after the last one");
        }
        // Incremental snapshots in between do not put it off.
        let mut d = Folder::new();
        let at = now() - 1_000;
        d.full_read(&[], at);
        d.snapshot(&[]);
        d.write("a.txt", 1);
        let a = d.reference("a.txt");
        assert_eq!(d.snapshot(&[(a, CLOSED | CREATED)]), 1);
        let base = d.service.journal_baseline(&d.root).unwrap().unwrap();
        assert_eq!(base.full_at_ms, at);
    }

    #[test]
    fn open_files_outlast_the_journal_but_not_the_session() {
        let mut d = Folder::new();
        let root = d.root.to_string_lossy().into_owned();
        let file = |file, parent, time_ms| OpenFile {
            file,
            parent,
            usn: 10 * file as i64,
            time_ms,
        };
        let found = |files| Some(OpenList { from: 15, files });
        let known = file(1, d.id, now());
        d.full_read(&[known], now());
        let ids = [d.id];
        let list = |d: &Folder, b: &Batch| {
            let kept = d.service.still_open(&root, b, &ids, 99).unwrap();
            kept.map(|(open, at)| {
                let mut files: Vec<u64> = open.iter().map(|f| f.file).collect();
                files.sort_unstable();
                (files, at)
            })
        };
        // A full read whose journal no longer holds the record of file 1.
        let mut mark = d.batch(&[]);
        mark.open = found(vec![
            file(2, d.id, now()),
            file(3, d.id ^ 1, now()), // in another folder
        ]);
        let kept = d.service.still_open(&root, &mark, &ids, now()).unwrap();
        let mut files: Vec<u64> = kept.unwrap().0.iter().map(|f| f.file).collect();
        files.sort_unstable();
        assert_eq!(files, [1, 2]);
        // Open before Windows started: closed by now, whatever the journal says.
        mark.open = found(vec![file(4, d.id, 0)]);
        let kept = d.service.still_open(&root, &mark, &ids, now()).unwrap();
        assert_eq!(kept.unwrap().0, [known]);
        // The journal goes back to the record of file 1, and the search did
        // not find it open: it has been closed.
        mark.open = Some(OpenList {
            from: 0,
            files: vec![],
        });
        assert_eq!(list(&d, &mark), Some((vec![], 99)));
        // Another journal: nothing carries over.
        mark.journal += 1;
        mark.open = found(vec![]);
        assert_eq!(list(&d, &mark), Some((vec![], 99)));
        // A replay that does not take up where the checkpoint ended.
        mark.open = None;
        assert_eq!(list(&d, &mark), None);
    }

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
            open: None,
        };
        let mut store = Storage::init(&data).unwrap();
        let extras = SnapshotExtras {
            scan_method: Some("index".into()),
            ..Default::default()
        };
        let policy = data.to_string_lossy();
        store
            .save_checkpoint(
                &nd,
                &extras,
                Some(&Checkpoint {
                    batch: &b,
                    identities: &[id, sibling_id],
                    policy: &policy,
                    open: &[],
                    full_at_ms: 10,
                }),
            )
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
            usn: 0,
            time_ms: 0,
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
