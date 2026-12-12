//! From parsed MFT records to the same result a walk produces: one entry per
//! directory under the root, with recursive totals, and the largest files.
//!
//! The walker's rules are kept: symlinks and junctions are neither followed
//! nor counted, every hard-link name of a file counts, a file's size is its
//! unnamed data stream's logical size, the excluded subtree and directories
//! past the depth limit are counted as directories but not entered. NTFS's
//! own `$` files are left out, as a directory listing never shows them.
#![cfg_attr(not(windows), allow(dead_code))]

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::pathutil::is_under;
use crate::scanner::aggregate::DirAgg;
use crate::scanner::entry::DirEntry;
use crate::scanner::largest::{
    merge_largest, LargeFile, DIR_LARGEST_FILES, DIR_LARGEST_MIN_BYTES, LARGEST_FILES,
};

use super::record::*;

pub(crate) const F_IN_USE: u8 = 1;
pub(crate) const F_DIR: u8 = 2;
/// A symlink or junction: neither followed nor counted.
pub(crate) const F_LINK: u8 = 4;

const NONE: u32 = u32::MAX;

/// One file name: `owner` is the record it names, `parent` the directory
/// record it sits in (with that record's sequence number, to catch names
/// whose parent was deleted and its record reused).
#[derive(Debug, Clone, Copy)]
pub(crate) struct NameRef {
    pub owner: u32,
    pub parent: u32,
    pub parent_seq: u16,
    pub len: u16,
    pub start: u32,
}

/// What the scan keeps of every MFT record, indexed by record number.
#[derive(Debug, Default)]
pub(crate) struct Records {
    pub flags: Vec<u8>,
    pub seq: Vec<u16>,
    pub size: Vec<u64>,
    /// Last modified, Unix seconds (0 = unknown).
    pub modified: Vec<u32>,
    /// Every name but DOS 8.3 aliases.
    pub names: Vec<NameRef>,
    /// The names' text, back to back.
    pub arena: String,
    /// Records changing while they were read (their check values disagree).
    pub torn: u64,
}

impl Records {
    pub(crate) fn new(records: usize) -> Records {
        Records {
            flags: vec![0; records],
            seq: vec![0; records],
            size: vec![0; records],
            modified: vec![0; records],
            names: Vec::with_capacity(records),
            arena: String::with_capacity(records * 16),
            torn: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.flags.len()
    }

    pub(crate) fn name(&self, n: &NameRef) -> &str {
        let start = n.start as usize;
        &self.arena[start..start + n.len as usize]
    }

    /// Take in record `no` as read from disk (its fixups are applied here).
    pub(crate) fn parse_record(&mut self, rec: &mut [u8], no: usize) {
        match apply_fixup(rec) {
            Ok(()) => {}
            Err(RecordError::NotFile) => return,
            Err(_) => {
                self.torn += 1;
                return;
            }
        }
        let Some(h) = header(rec) else {
            self.torn += 1;
            return;
        };
        if h.flags & FLAG_IN_USE == 0 {
            return;
        }
        // Extension records carry attributes of their base record.
        let owner = if h.base == 0 {
            no
        } else {
            ref_record(h.base) as usize
        };
        if owner >= self.len() || owner > u32::MAX as usize {
            return;
        }
        if h.base == 0 {
            self.seq[no] = h.seq;
            self.flags[no] |= F_IN_USE;
            if h.flags & FLAG_DIRECTORY != 0 {
                self.flags[no] |= F_DIR;
            }
        }
        for a in attributes(rec, &h) {
            match a.kind {
                ATTR_STANDARD_INFORMATION => {
                    if let Some(v) = a.resident_value() {
                        self.modified[owner] = modified_unix_secs(v);
                    }
                }
                ATTR_FILE_NAME => {
                    let Some(f) = a.resident_value().and_then(file_name) else {
                        continue;
                    };
                    let parent = ref_record(f.parent);
                    if f.namespace == NAMESPACE_DOS || parent > u32::MAX as u64 {
                        continue;
                    }
                    let start = self.arena.len();
                    let (pairs, _) = f.name.as_chunks::<2>();
                    let units = pairs.iter().map(|c| u16::from_le_bytes(*c));
                    self.arena.extend(
                        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
                    );
                    let (Ok(start32), Ok(len)) = (
                        u32::try_from(start),
                        u16::try_from(self.arena.len() - start),
                    ) else {
                        self.arena.truncate(start);
                        continue;
                    };
                    self.names.push(NameRef {
                        owner: owner as u32,
                        parent: parent as u32,
                        parent_seq: ref_seq(f.parent),
                        len,
                        start: start32,
                    });
                }
                ATTR_DATA if a.name_len == 0 => {
                    if a.non_resident {
                        // Only the first extent carries the stream's size.
                        if a.lowest_vcn() == Some(0) {
                            if let Some(s) = a.data_size() {
                                self.size[owner] = s;
                            }
                        }
                    } else if let Some(v) = a.resident_value() {
                        self.size[owner] = v.len() as u64;
                    }
                }
                ATTR_REPARSE_POINT => {
                    if let Some(tag) = a.resident_value().and_then(|v| u32_at(v, 0)) {
                        if tag == REPARSE_TAG_MOUNT_POINT || tag == REPARSE_TAG_SYMLINK {
                            self.flags[owner] |= F_LINK;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// NTFS's own `$` files: records 0–15 apart from the root directory (5).
fn is_meta(rec: usize) -> bool {
    rec < 16 && rec != 5
}

pub(crate) struct TreeOptions<'a> {
    /// The root's path, spelled as the result should spell it.
    pub root: &'a Path,
    /// The root's record number.
    pub root_rec: usize,
    pub exclude: Option<&'a Path>,
    pub max_depth: Option<usize>,
    pub cancel: Option<&'a AtomicBool>,
}

pub(crate) struct Built {
    /// Children before their parent; the root last.
    pub entries: Vec<DirEntry>,
    pub largest_files: Vec<LargeFile>,
}

fn check_cancel(cancel: Option<&AtomicBool>) -> io::Result<()> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    Ok(())
}

/// Keep the `cap` largest (size, name) pairs, biggest first; an equal size
/// does not displace a pair already kept.
fn offer(list: &mut Vec<(u64, u32)>, cap: usize, size: u64, name: u32) {
    if size == 0 || cap == 0 {
        return;
    }
    if list.len() == cap && list.last().is_some_and(|&(s, _)| size <= s) {
        return;
    }
    let at = list.partition_point(|&(s, _)| s >= size);
    list.insert(at, (size, name));
    list.truncate(cap);
}

/// One directory inside the root.
struct Node {
    rec: u32,
    parent: u32,
    depth: usize,
}

pub(crate) fn build(r: &Records, opts: &TreeOptions<'_>) -> io::Result<Built> {
    let n = r.len();
    if opts.root_rec >= n || r.flags[opts.root_rec] & (F_IN_USE | F_DIR) != F_IN_USE | F_DIR {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the root is not a directory in the volume index",
        ));
    }
    let live_dir = |d: usize, seq: u16| {
        d < n && r.flags[d] & (F_IN_USE | F_DIR | F_LINK) == F_IN_USE | F_DIR && r.seq[d] == seq
    };

    // Each directory's name: its first one in a live directory.
    let mut primary = vec![NONE; n];
    for (i, nm) in r.names.iter().enumerate() {
        let o = nm.owner as usize;
        if r.flags[o] & F_DIR != 0
            && primary[o] == NONE
            && nm.parent as usize != o
            && live_dir(nm.parent as usize, nm.parent_seq)
        {
            primary[o] = i as u32;
        }
    }

    // Children of every directory, as one array sliced by offsets.
    let is_listed_dir = |d: usize| {
        primary[d] != NONE && r.flags[d] & (F_IN_USE | F_LINK) == F_IN_USE && !is_meta(d)
    };
    let mut offsets = vec![0u32; n + 1];
    for d in 0..n {
        if is_listed_dir(d) {
            offsets[r.names[primary[d] as usize].parent as usize + 1] += 1;
        }
    }
    for i in 0..n {
        offsets[i + 1] += offsets[i];
    }
    let mut fill = offsets.clone();
    let mut children = vec![0u32; offsets[n] as usize];
    for d in 0..n {
        if is_listed_dir(d) {
            let p = r.names[primary[d] as usize].parent as usize;
            children[fill[p] as usize] = d as u32;
            fill[p] += 1;
        }
    }
    drop(fill);
    check_cancel(opts.cancel)?;

    // The directories inside the root, parents before children.
    let mut nodes = vec![Node {
        rec: opts.root_rec as u32,
        parent: NONE,
        depth: 0,
    }];
    let mut paths = vec![opts.root.to_path_buf()];
    let mut aggs = vec![DirAgg::default()];
    let mut node_of = vec![NONE; n];
    node_of[opts.root_rec] = 0;
    let mut i = 0;
    while i < nodes.len() {
        let rec = nodes[i].rec as usize;
        let depth = nodes[i].depth;
        for &c in &children[offsets[rec] as usize..offsets[rec + 1] as usize] {
            let c = c as usize;
            if node_of[c] != NONE {
                continue;
            }
            let path = paths[i].join(r.name(&r.names[primary[c] as usize]));
            let excluded = opts.exclude.is_some_and(|e| is_under(&path, e));
            let too_deep = opts.max_depth.is_some_and(|m| depth + 1 > m);
            if excluded || too_deep {
                aggs[i].add_dir_only();
                continue;
            }
            node_of[c] = nodes.len() as u32;
            nodes.push(Node {
                rec: c as u32,
                parent: i as u32,
                depth: depth + 1,
            });
            paths.push(path);
            aggs.push(DirAgg::default());
        }
        i += 1;
        if i % 65_536 == 0 {
            check_cancel(opts.cancel)?;
        }
    }
    drop(children);
    drop(offsets);

    // Files, into their directory's totals and the largest-file lists.
    let mut overall: Vec<(u64, u32)> = Vec::with_capacity(LARGEST_FILES + 1);
    let mut lists: Vec<Vec<(u64, u32)>> = vec![Vec::new(); nodes.len()];
    for (i, nm) in r.names.iter().enumerate() {
        let o = nm.owner as usize;
        let p = nm.parent as usize;
        if r.flags[o] & (F_IN_USE | F_DIR | F_LINK) != F_IN_USE || is_meta(o) {
            continue;
        }
        if p >= n || node_of[p] == NONE || r.seq[p] != nm.parent_seq {
            continue;
        }
        let node = node_of[p] as usize;
        let size = r.size[o];
        aggs[node].add_file(size);
        offer(&mut overall, LARGEST_FILES, size, i as u32);
        offer(&mut lists[node], DIR_LARGEST_FILES, size, i as u32);
        if i % 262_144 == 0 {
            check_cancel(opts.cancel)?;
        }
    }

    // Totals and lists flow up, children first. A big enough directory
    // records its list before it joins the parent's.
    let mut per_dir: Vec<(u64, u32)> = Vec::new();
    for i in (0..nodes.len()).rev() {
        let list = std::mem::take(&mut lists[i]);
        if aggs[i].total_size >= DIR_LARGEST_MIN_BYTES {
            per_dir.extend_from_slice(&list);
        }
        let parent = nodes[i].parent;
        if parent != NONE {
            let parent = parent as usize;
            let child = aggs[i].clone();
            aggs[parent].merge_child(&child);
            for (size, name) in list {
                offer(&mut lists[parent], DIR_LARGEST_FILES, size, name);
            }
        }
    }

    let describe = |&(size, name): &(u64, u32)| {
        let nm = &r.names[name as usize];
        let secs = r.modified[nm.owner as usize];
        LargeFile {
            dir: paths[node_of[nm.parent as usize] as usize].clone(),
            name: r.name(nm).to_string(),
            size,
            modified_at_ms: (secs != 0).then_some(i64::from(secs) * 1000),
        }
    };
    let largest_files = merge_largest(
        overall.iter().map(describe).collect(),
        per_dir.iter().map(describe).collect(),
    );

    let mut entries = Vec::with_capacity(nodes.len());
    for (path, agg) in paths.into_iter().zip(aggs).rev() {
        entries.push(DirEntry { path, agg });
    }
    Ok(Built {
        entries,
        largest_files,
    })
}

#[cfg(test)]
mod tests {
    use super::super::record::testutil::*;
    use super::*;
    use std::path::PathBuf;

    /// Build `Records` by hand: (record, flags, seq, size).
    fn records(
        n: usize,
        recs: &[(usize, u8, u16, u64)],
        names: &[(u32, u32, u16, &str)],
    ) -> Records {
        let mut r = Records::new(n);
        for &(rec, flags, seq, size) in recs {
            r.flags[rec] = flags;
            r.seq[rec] = seq;
            r.size[rec] = size;
            r.modified[rec] = 1_000;
        }
        for &(owner, parent, parent_seq, s) in names {
            let start = r.arena.len() as u32;
            r.arena.push_str(s);
            r.names.push(NameRef {
                owner,
                parent,
                parent_seq,
                len: s.len() as u16,
                start,
            });
        }
        r
    }

    const D: u8 = F_IN_USE | F_DIR;
    const F: u8 = F_IN_USE;
    const MIB: u64 = 1024 * 1024;

    /// root(5) ─ Users(40) ─ lin(41) ─ big.iso(50, 150 MiB), a.txt(51)
    ///         │                     └ Cache(42) ─ c1..c3 (52..54)
    ///         ├ top.bin(55)  also hard-linked as Users\lin\top-link.bin
    ///         ├ Junction(43, link)   ├ sym.txt(56, link)
    ///         ├ $MFT(0)  ├ $Extend(11) ─ $UsnJrnl(57)
    ///         └ orphan.bin(58) under a reused record (seq mismatch)
    fn volume() -> Records {
        records(
            64,
            &[
                (0, F, 1, 1 << 30),
                (5, D, 5, 0),
                (11, D, 11, 0),
                (40, D, 2, 0),
                (41, D, 3, 0),
                (42, D, 4, 0),
                (43, D | F_LINK, 1, 0),
                (50, F, 1, 150 * MIB),
                (51, F, 1, 10),
                (52, F, 1, 1),
                (53, F, 1, 2),
                (54, F, 1, 3),
                (55, F, 1, 7),
                (56, F | F_LINK, 1, 0),
                (57, F, 1, 999),
                (58, F, 1, 555),
            ],
            &[
                (5, 5, 5, "."),
                (0, 5, 5, "$MFT"),
                (11, 5, 5, "$Extend"),
                (57, 11, 11, "$UsnJrnl"),
                (40, 5, 5, "Users"),
                (41, 40, 2, "lin"),
                (42, 41, 3, "Cache"),
                (43, 5, 5, "Junction"),
                (50, 41, 3, "big.iso"),
                (51, 41, 3, "a.txt"),
                (52, 42, 4, "c1"),
                (53, 42, 4, "c2"),
                (54, 42, 4, "c3"),
                (55, 5, 5, "top.bin"),
                (55, 41, 3, "top-link.bin"),
                (56, 5, 5, "sym.txt"),
                (58, 40, 1, "orphan.bin"),
            ],
        )
    }

    fn opts<'a>(root: &'a Path, root_rec: usize) -> TreeOptions<'a> {
        TreeOptions {
            root,
            root_rec,
            exclude: None,
            max_depth: None,
            cancel: None,
        }
    }

    fn entry<'a>(b: &'a Built, path: &Path) -> &'a DirAgg {
        &b.entries
            .iter()
            .find(|e| e.path == path)
            .unwrap_or_else(|| panic!("no entry {}", path.display()))
            .agg
    }

    #[test]
    fn totals_follow_the_walker_rules() {
        let root = PathBuf::from("C:\\");
        let lin_path = root.join("Users").join("lin");
        let b = build(&volume(), &opts(&root, 5)).unwrap();
        assert_eq!(
            b.entries.last().map(|e| e.path.as_path()),
            Some(root.as_path()),
            "root last"
        );
        assert_eq!(b.entries.len(), 4, "root, Users, lin, Cache");

        let all = entry(&b, &root);
        assert_eq!(all.total_size, 150 * MIB + 10 + 6 + 7 + 7);
        assert_eq!(all.file_count, 7, "top.bin counts under both names");
        assert_eq!(all.dir_count, 3, "no junction, no $Extend");
        let lin = entry(&b, &lin_path);
        assert_eq!(
            (lin.total_size, lin.file_count, lin.dir_count),
            (150 * MIB + 10 + 6 + 7, 6, 1)
        );
        let cache = entry(&b, &lin_path.join("Cache"));
        assert_eq!(
            (cache.total_size, cache.file_count, cache.dir_count),
            (6, 3, 0)
        );
    }

    #[test]
    fn largest_files_overall_and_per_big_directory() {
        let root = PathBuf::from("C:\\");
        let b = build(&volume(), &opts(&root, 5)).unwrap();
        let names: Vec<(&str, u64)> = b
            .largest_files
            .iter()
            .map(|f| (f.name.as_str(), f.size))
            .collect();
        assert_eq!(
            names,
            [
                ("big.iso", 150 * MIB),
                ("a.txt", 10),
                ("top.bin", 7),
                ("top-link.bin", 7),
                ("c3", 3),
                ("c2", 2),
                ("c1", 1)
            ]
        );
        let big = &b.largest_files[0];
        assert_eq!(big.dir, root.join("Users").join("lin"));
        assert_eq!(big.modified_at_ms, Some(1_000_000));
    }

    #[test]
    fn a_subdirectory_root_with_exclusion_and_depth() {
        let root = PathBuf::from("D:\\data\\lin");
        let b = build(&volume(), &opts(&root, 41)).unwrap();
        let lin = entry(&b, &root);
        assert_eq!(
            (lin.total_size, lin.file_count, lin.dir_count),
            (150 * MIB + 10 + 6 + 7, 6, 1)
        );

        let excl = root.join("Cache");
        let mut o = opts(&root, 41);
        o.exclude = Some(&excl);
        let b = build(&volume(), &o).unwrap();
        assert_eq!(b.entries.len(), 1);
        let lin = entry(&b, &root);
        assert_eq!(
            (lin.file_count, lin.dir_count),
            (3, 1),
            "Cache counted, not entered"
        );

        let mut o = opts(&root, 41);
        o.max_depth = Some(0);
        let b = build(&volume(), &o).unwrap();
        assert_eq!(b.entries.len(), 1);
        assert_eq!(entry(&b, &root).dir_count, 1);
    }

    #[test]
    fn a_root_missing_from_the_index_is_an_error() {
        let root = PathBuf::from("C:\\x");
        assert!(build(&volume(), &opts(&root, 50)).is_err(), "a file");
        assert!(build(&volume(), &opts(&root, 63)).is_err(), "unused record");
    }

    #[test]
    fn cancelled_build_stops() {
        let root = PathBuf::from("C:\\");
        let flag = AtomicBool::new(true);
        let mut o = opts(&root, 5);
        o.cancel = Some(&flag);
        let err = build(&volume(), &o).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn offer_keeps_the_biggest_and_the_earlier_tie() {
        let mut list = Vec::new();
        for (size, name) in [(5, 0), (9, 1), (5, 2), (0, 3), (7, 4)] {
            offer(&mut list, 3, size, name);
        }
        assert_eq!(list, [(9, 1), (7, 4), (5, 0)]);
    }

    #[test]
    fn parse_record_reads_names_sizes_links_and_times() {
        let mut r = Records::new(64);
        let mut si = vec![0u8; 0x30];
        put64(&mut si, 0x08, 116_444_736_000_000_000 + 42 * 10_000_000);
        let long = file_name_value((5u64 << 48) | 40, 1, "Größe 大.bin");
        let short = file_name_value((5u64 << 48) | 40, NAMESPACE_DOS, "GROSSE~1.BIN");
        let mut rec = record(
            3,
            FLAG_IN_USE,
            0,
            &[
                resident(ATTR_STANDARD_INFORMATION, &si),
                resident(ATTR_FILE_NAME, &long),
                resident(ATTR_FILE_NAME, &short),
                non_resident(ATTR_DATA, 0, 4096, &[0x11, 0x01, 0x10, 0x00]),
            ],
        );
        r.parse_record(&mut rec, 50);
        assert_eq!(
            (r.flags[50], r.seq[50], r.size[50], r.modified[50]),
            (F_IN_USE, 3, 4096, 42)
        );
        assert_eq!(r.names.len(), 1, "the DOS alias is skipped");
        assert_eq!(r.name(&r.names[0]), "Größe 大.bin");
        assert_eq!((r.names[0].parent, r.names[0].parent_seq), (40, 5));

        // An extension record's data belongs to its base record.
        let mut ext = record(
            1,
            FLAG_IN_USE,
            (3u64 << 48) | 50,
            &[non_resident(ATTR_DATA, 0, 9_999, &[0x11, 0x01, 0x10, 0x00])],
        );
        r.parse_record(&mut ext, 51);
        assert_eq!((r.size[50], r.flags[51]), (9_999, 0));

        // A junction directory.
        let mut tag = vec![0u8; 8];
        put32(&mut tag, 0, REPARSE_TAG_MOUNT_POINT);
        let mut j = record(
            1,
            FLAG_IN_USE | FLAG_DIRECTORY,
            0,
            &[resident(ATTR_REPARSE_POINT, &tag)],
        );
        r.parse_record(&mut j, 52);
        assert_eq!(r.flags[52], F_IN_USE | F_DIR | F_LINK);

        // A torn record is counted and skipped; an unused one is ignored.
        let mut torn = record(1, FLAG_IN_USE, 0, &[]);
        torn[1023] ^= 0xFF;
        r.parse_record(&mut torn, 53);
        let mut unused = record(1, 0, 0, &[]);
        r.parse_record(&mut unused, 54);
        assert_eq!((r.torn, r.flags[53], r.flags[54]), (1, 0, 0));
    }
}
