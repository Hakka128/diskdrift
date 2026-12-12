//! The largest files of a scan, kept while walking.
//!
//! A scan visits every file but stores only directory aggregates. To answer
//! "which files are biggest" it also keeps the [`LARGEST_FILES`] largest
//! files it met, and the [`DIR_LARGEST_FILES`] largest below every directory
//! of at least [`DIR_LARGEST_MIN_BYTES`], so a directory deep in the tree
//! still has its own list. Each list is a bounded min-heap: a file is examined
//! further (its name, its directory, its modification time) only when it
//! beats the smallest one kept so far, so the cost stays negligible on trees
//! with millions of files.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashSet};
use std::path::PathBuf;

/// How many of the largest files of the whole scan are kept.
pub const LARGEST_FILES: usize = 200;

/// How many of the largest files below one directory are kept.
pub const DIR_LARGEST_FILES: usize = 10;

/// Directories smaller than this keep no list of their own (100 MiB): the
/// lists of the directories above them may still name their files.
pub const DIR_LARGEST_MIN_BYTES: u64 = 100 * 1024 * 1024;

/// One of the largest files a scan met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeFile {
    /// The directory holding the file.
    pub dir: PathBuf,
    /// The file's own name (lossy UTF-8).
    pub name: String,
    pub size: u64,
    /// Unix epoch milliseconds (UTC), when the file system reports it.
    pub modified_at_ms: Option<i64>,
}

/// Heap entry: by size, then by arrival so equal sizes stay deterministic
/// (the earlier file wins a tie).
struct Ranked {
    size: u64,
    seq: Reverse<u64>,
    file: LargeFile,
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.size, self.seq).cmp(&(other.size, other.seq))
    }
}

/// A bounded set of the largest files seen so far.
pub(crate) struct TopFiles {
    cap: usize,
    seq: u64,
    heap: BinaryHeap<Reverse<Ranked>>,
}

impl TopFiles {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            seq: 0,
            heap: BinaryHeap::with_capacity(cap + 1),
        }
    }

    /// Whether a file of `size` bytes would be kept now. Empty files never are.
    pub(crate) fn would_keep(&self, size: u64) -> bool {
        if size == 0 || self.cap == 0 {
            return false;
        }
        self.heap.len() < self.cap || self.heap.peek().is_some_and(|Reverse(r)| size > r.size)
    }

    /// Add a file already described; it is dropped again if it is not among
    /// the largest.
    pub(crate) fn push(&mut self, file: LargeFile) {
        if !self.would_keep(file.size) {
            return;
        }
        self.seq += 1;
        self.heap.push(Reverse(Ranked {
            size: file.size,
            seq: Reverse(self.seq),
            file,
        }));
        if self.heap.len() > self.cap {
            self.heap.pop();
        }
    }

    /// The kept files, biggest first.
    pub(crate) fn into_sorted(self) -> Vec<LargeFile> {
        let mut ranked: Vec<Ranked> = self.heap.into_iter().map(|Reverse(r)| r).collect();
        ranked.sort_by(|a, b| b.cmp(a));
        ranked.into_iter().map(|r| r.file).collect()
    }
}

/// The overall list followed by the per-directory ones, each file once,
/// biggest first (ties keep that order).
pub(crate) fn merge_largest(overall: Vec<LargeFile>, per_dir: Vec<LargeFile>) -> Vec<LargeFile> {
    let mut seen: HashSet<(PathBuf, String)> = overall
        .iter()
        .map(|f| (f.dir.clone(), f.name.clone()))
        .collect();
    let mut all = overall;
    for file in per_dir {
        if seen.insert((file.dir.clone(), file.name.clone())) {
            all.push(file);
        }
    }
    all.sort_by_key(|f| Reverse(f.size));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> LargeFile {
        LargeFile {
            dir: PathBuf::from("d"),
            name: name.to_string(),
            size,
            modified_at_ms: None,
        }
    }

    #[test]
    fn keeps_the_largest_biggest_first() {
        let mut top = TopFiles::new(3);
        for (name, size) in [
            ("a", 5),
            ("b", 50),
            ("c", 1),
            ("d", 40),
            ("e", 0),
            ("f", 60),
        ] {
            top.push(file(name, size));
        }
        let names: Vec<String> = top.into_sorted().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["f", "b", "d"]);
    }

    #[test]
    fn would_keep_only_what_beats_the_smallest() {
        let mut top = TopFiles::new(1);
        assert!(!top.would_keep(0), "empty files never");
        assert!(top.would_keep(10));
        top.push(file("big", 10));
        assert!(!top.would_keep(3));
        assert!(
            !top.would_keep(10),
            "an equal file loses to the earlier one"
        );
        assert!(top.would_keep(11));
        assert_eq!(top.into_sorted()[0].name, "big");
    }

    #[test]
    fn merge_lists_each_file_once_biggest_first() {
        let overall = vec![file("a", 9), file("b", 5)];
        let per_dir = vec![file("c", 7), file("a", 9), file("d", 1)];
        let names: Vec<String> = merge_largest(overall, per_dir)
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["a", "c", "b", "d"]);
    }

    #[test]
    fn push_keeps_only_the_largest() {
        let mut top = TopFiles::new(2);
        for (name, size) in [("a", 3), ("b", 9), ("c", 1), ("d", 0), ("e", 5)] {
            top.push(file(name, size));
        }
        let names: Vec<String> = top.into_sorted().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["b", "e"]);
    }

    #[test]
    fn ties_keep_the_earlier_file() {
        let mut top = TopFiles::new(2);
        for name in ["first", "second", "third"] {
            top.push(file(name, 7));
        }
        let names: Vec<String> = top.into_sorted().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["first", "second"]);
    }
}
