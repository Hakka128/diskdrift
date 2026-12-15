//! Read-only directory views. Owned strings never cross the query boundary
//! until an actual result is requested. Only the old recursive lists persist.
pub mod recognition;
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub const TOP: usize = 16;
pub const CACHE_LIMIT: usize = 256 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Page {
    offset: usize,
    limit: usize,
}
impl Page {
    pub fn new(offset: usize, limit: Option<usize>) -> Result<Self, &'static str> {
        let limit = limit.unwrap_or(100);
        if !(1..=500).contains(&limit) {
            return Err("page size must be 1..500");
        }
        Ok(Self { offset, limit })
    }
    pub fn view<T>(self, items: &[T]) -> &[T] {
        let start = self.offset.min(items.len());
        &items[start..start.saturating_add(self.limit).min(items.len())]
    }
    pub fn next(self, len: usize) -> Option<usize> {
        self.offset.checked_add(self.limit).filter(|&n| n < len)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileItem {
    pub name: String,
    pub size: u64,
    pub modified_ms: Option<i64>,
}
impl FileItem {
    pub fn from_metadata(name: String, m: &std::fs::Metadata) -> Self {
        let modified_ms = m
            .modified()
            .ok()
            .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| d.as_millis().try_into().ok());
        Self {
            name,
            size: m.len(),
            modified_ms,
        }
    }
}

// Retain direct summaries across tray visits, leaving space within the
// combined cache budget for the active view and on-demand listings.
const DIRECT_LIMIT: usize = 96 << 20;

#[derive(Debug, Clone, Default)]
pub struct DirectFiles {
    // An independently owned slice lets a delta replace just one directory
    // and drop the old names without copying the rest of the index.
    rows: HashMap<PathBuf, Box<[FileItem]>>,
    payload: usize,
    base: Option<i64>,
    full: bool,
}

impl DirectFiles {
    pub(crate) fn delta(snapshot: i64) -> Self {
        Self {
            base: Some(snapshot),
            ..Self::default()
        }
    }

    pub fn get(&self, path: &Path) -> Option<&[FileItem]> {
        self.rows.get(path).map(Box::as_ref)
    }

    // Conservative allowance for bucket storage, control bytes and slack.
    const BUCKET: usize = 96;
    pub fn bytes(&self) -> usize {
        self.rows.capacity() * Self::BUCKET + self.payload
    }

    fn cost(path: &PathBuf, files: &[FileItem]) -> usize {
        path.capacity()
            + std::mem::size_of_val(files)
            + files.iter().map(|f| f.name.capacity()).sum::<usize>()
    }

    pub(crate) fn is_full(&self) -> bool {
        self.full
    }

    pub(crate) fn add(&mut self, path: &Path, files: impl IntoIterator<Item = FileItem>) {
        if !self.full {
            self.insert(path.to_owned(), files.into_iter().take(TOP).collect());
        }
    }

    fn insert(&mut self, path: PathBuf, files: Box<[FileItem]>) {
        // Remove even when the replacement is empty or too large. Returning a
        // cache miss is safe, showing a removed file in a new snapshot is not.
        if let Some((old_path, old_files)) = self.rows.remove_entry(&path) {
            self.payload -= Self::cost(&old_path, &old_files);
        }
        let cost = Self::cost(&path, &files);
        let capacity = self.rows.capacity();
        let next = if self.rows.len() == capacity {
            capacity.saturating_mul(2).max(4)
        } else {
            capacity
        };
        if self.payload + cost + next * Self::BUCKET > DIRECT_LIMIT {
            self.full = true;
            return;
        }
        self.payload += cost;
        self.rows.insert(path, files);
    }

    /// Publish only after committing the new snapshot. If a delta itself
    /// overflowed we cannot tell which dirty paths were omitted, so discard
    /// the old generation entirely. A cold start needs no previous cache.
    pub fn with_previous(mut self, previous: Option<(i64, Self)>) -> Self {
        let base = self.base.take();
        let Some((_, mut prior)) = previous.filter(|(id, _)| !self.full && base == Some(*id))
        else {
            return self;
        };
        for (path, files) in self.rows {
            prior.insert(path, files);
        }
        prior
    }
}

/// A single bounded pool shared by sort, index and recognition work.
pub fn workers() -> usize {
    static WORKERS: OnceLock<usize> = OnceLock::new();
    *WORKERS.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .saturating_sub(1)
            .clamp(1, 8)
    })
}
pub fn parallel<R: Send>(op: impl FnOnce() -> R + Send) -> R {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let n = workers();
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("diskdrift-{i}"))
            .build()
            .ok()
    });
    match pool {
        Some(p) => p.install(op),
        None => op(),
    }
}

/// Use only with a total ordering, including deterministic tie-breaks.
pub fn sort_by<T: Send>(items: &mut [T], cmp: impl Fn(&T, &T) -> std::cmp::Ordering + Sync + Send) {
    if items.len() >= 32768 {
        parallel(|| items.par_sort_unstable_by(cmp));
    } else {
        items.sort_unstable_by(cmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> FileItem {
        FileItem {
            name: name.to_owned(),
            size: 1,
            modified_ms: None,
        }
    }

    #[test]
    fn delta_keeps_only_untouched_rows_from_the_exact_base() {
        let (a, b, c) = (Path::new("a"), Path::new("b"), Path::new("c"));
        let mut old = DirectFiles::default();
        old.add(a, [item("old")]);
        old.add(b, [item("stable")]);
        old.add(c, [item("removed")]);
        let mut delta = DirectFiles::delta(10);
        delta.add(a, [item("new")]);
        delta.add(c, []);
        assert!(delta
            .clone()
            .with_previous(Some((9, old.clone())))
            .get(b)
            .is_none());
        assert!(DirectFiles::default()
            .with_previous(Some((10, old.clone())))
            .get(b)
            .is_none());
        let stable = old.get(b).unwrap().as_ptr();
        let merged = delta.with_previous(Some((10, old)));
        assert_eq!(merged.get(a).unwrap()[0].name, "new");
        assert_eq!(merged.get(b).unwrap().as_ptr(), stable);
        assert!(merged.get(c).unwrap().is_empty());
        let mut second = DirectFiles::delta(11);
        second.add(a, [item("new")]);
        let bytes = merged.bytes();
        let next = second.with_previous(Some((11, merged)));
        assert_eq!(next.bytes(), bytes);
        assert_eq!(next.get(b).unwrap().as_ptr(), stable);
    }

    #[test]
    fn incomplete_delta_does_not_keep_stale_names() {
        let mut old = DirectFiles::default();
        old.add(Path::new("a"), [item("stale")]);
        let mut delta = DirectFiles::delta(10);
        // Simulate an almost-full batch without allocating the entire budget.
        delta.payload = DIRECT_LIMIT - 1;
        delta.add(Path::new("a"), [item("changed")]);
        assert!(delta.is_full());
        assert!(delta
            .with_previous(Some((10, old)))
            .get(Path::new("a"))
            .is_none());
    }
}
