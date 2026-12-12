//! The largest files of a scan, kept while walking.
//!
//! A scan visits every file but stores only directory aggregates. To answer
//! "which files are biggest" it also keeps the [`LARGEST_FILES`] largest
//! files it met, in a bounded min-heap: a file is examined further (its name,
//! its directory, its modification time) only when it beats the smallest one
//! kept so far, so the cost stays negligible on trees with millions of files.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::path::PathBuf;

/// How many files a scan keeps.
pub const LARGEST_FILES: usize = 200;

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

    /// Consider a file of `size` bytes; `describe` is called only if it is
    /// kept. Empty files are never kept.
    pub(crate) fn offer(&mut self, size: u64, describe: impl FnOnce() -> LargeFile) {
        if size == 0 || self.cap == 0 {
            return;
        }
        if self.heap.len() == self.cap {
            let smallest = self.heap.peek().map_or(0, |Reverse(r)| r.size);
            if size <= smallest {
                return;
            }
        }
        self.seq += 1;
        self.heap.push(Reverse(Ranked {
            size,
            seq: Reverse(self.seq),
            file: describe(),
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
            top.offer(size, || file(name, size));
        }
        let names: Vec<String> = top.into_sorted().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["f", "b", "d"]);
    }

    #[test]
    fn describes_only_files_it_keeps() {
        let mut top = TopFiles::new(1);
        top.offer(10, || file("big", 10));
        top.offer(3, || panic!("a smaller file must not be described"));
        top.offer(10, || panic!("an equal file must not be described"));
        assert_eq!(top.into_sorted()[0].name, "big");
    }

    #[test]
    fn ties_keep_the_earlier_file() {
        let mut top = TopFiles::new(2);
        for name in ["first", "second", "third"] {
            top.offer(7, || file(name, 7));
        }
        let names: Vec<String> = top.into_sorted().into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["first", "second"]);
    }
}
