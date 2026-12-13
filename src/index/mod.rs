//! Read-only directory views. Owned strings never cross the query boundary
//! until an actual result is requested. Only the old recursive lists persist.
pub mod recognition;
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::HashMap,
    ops::Range,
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

#[derive(Debug, Clone, Default)]
pub struct DirectFiles {
    ranges: HashMap<PathBuf, Range<usize>>,
    files: Vec<FileItem>,
    strings: usize,
}
impl DirectFiles {
    pub fn get(&self, path: &Path) -> Option<&[FileItem]> {
        self.files.get(self.ranges.get(path)?.clone())
    }
    pub fn bytes(&self) -> usize {
        self.ranges.capacity() * 96
            + self.strings
            + self.files.capacity() * std::mem::size_of::<FileItem>()
    }
    pub(crate) fn add(&mut self, path: &Path, files: impl IntoIterator<Item = FileItem>) {
        // Reserve space for other views. A missing range is a cache miss, not an empty directory.
        if self.bytes() >= 96 << 20 {
            return;
        }
        let start = self.files.len();
        for f in files.into_iter().take(TOP) {
            self.strings += f.name.capacity();
            self.files.push(f);
        }
        let path = path.to_owned();
        self.strings += path.capacity();
        self.ranges.insert(path, start..self.files.len());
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
