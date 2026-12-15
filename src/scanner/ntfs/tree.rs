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

/// A file with two or more hard links. Its DOS 8.3 alias is not one.
const F_MULTIPLE: u8 = 8;
/// A name other than a DOS 8.3 alias was seen: the next one is a hard link.
const F_NAMED: u8 = 16;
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

    /// The record of the directory with this file reference. A record number
    /// alone is not enough: Windows gives the number of a deleted directory
    /// to the next file made, with another sequence number.
    pub(crate) fn directory(&self, reference: u64) -> Option<usize> {
        let no = usize::try_from(ref_record(reference)).ok()?;
        let same = self.seq.get(no) == Some(&ref_seq(reference))
            && self.flags[no] & (F_IN_USE | F_DIR) == F_IN_USE | F_DIR;
        same.then_some(no)
    }

    pub(crate) fn name(&self, n: &NameRef) -> &str {
        let start = n.start as usize;
        &self.arena[start..start + n.len as usize]
    }

    fn merge_part(&mut self, p: Contribution) {
        let i = p.owner;
        if p.flags & F_IN_USE != 0 {
            self.seq[i] = p.seq;
        }
        // A file's names can be spread over its own and extension records.
        if self.flags[i] & p.flags & F_NAMED != 0 {
            self.flags[i] |= F_MULTIPLE;
        }
        self.flags[i] |= p.flags;
        if let Some(m) = p.modified {
            self.modified[i] = m;
        }
        if let Some(v) = p.size {
            self.size[i] = v;
        }
    }

    pub(crate) fn parse_record(&mut self, rec: &mut [u8], no: usize) {
        let n = self.len();
        if let Some(part) = decode(rec, no, n, &mut self.arena, &mut self.names, &mut self.torn) {
            self.merge_part(part);
        }
    }

    /// Parallel workers own disjoint portions of one bounded read buffer.
    /// Preserve physical order during merge: extension records can update
    /// a base record found on either side of a worker boundary.
    pub(crate) fn parse_chunk(
        &mut self,
        buf: &mut [u8],
        start: usize,
        stride: usize,
    ) -> io::Result<()> {
        use rayon::prelude::*;
        let n = self.len();
        if stride == 0
            || !buf.len().is_multiple_of(stride)
            || start > n
            || buf.len() / stride > n - start
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if buf.len() / stride < 4096 || crate::index::workers() < 5 {
            for (i, r) in buf.chunks_exact_mut(stride).enumerate() {
                self.parse_record(r, start + i);
            }
            return Ok(());
        }
        let parts: Vec<_> = crate::index::parallel(|| {
            buf.par_chunks_mut(256 * stride)
                .enumerate()
                .map(|(k, block)| {
                    let mut arena = String::with_capacity(8192);
                    let mut names = Vec::with_capacity(256);
                    let mut torn = 0;
                    let mut metadata = Vec::with_capacity(256);
                    for (i, record) in block.chunks_exact_mut(stride).enumerate() {
                        if let Some(p) = decode(
                            record,
                            start + k * 256 + i,
                            n,
                            &mut arena,
                            &mut names,
                            &mut torn,
                        ) {
                            metadata.push(p);
                        }
                    }
                    (arena, names, metadata, torn)
                })
                .collect()
        });
        for (arena, names, metadata, torn) in parts {
            let offset = u32::try_from(self.arena.len()).map_err(|_| io::ErrorKind::InvalidData)?;
            if arena.len() > (u32::MAX - offset) as usize {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.arena.push_str(&arena);
            self.names.extend(names.into_iter().map(|mut r| {
                r.start += offset;
                r
            }));
            self.torn += torn;
            for p in metadata {
                self.merge_part(p);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Contribution {
    owner: usize,
    flags: u8,
    seq: u16,
    modified: Option<u32>,
    size: Option<u64>,
}

fn decode(
    rec: &mut [u8],
    no: usize,
    count: usize,
    arena: &mut String,
    names: &mut Vec<NameRef>,
    torn: &mut u64,
) -> Option<Contribution> {
    match apply_fixup(rec) {
        Ok(()) => {}
        Err(RecordError::NotFile) => return None,
        Err(_) => {
            *torn += 1;
            return None;
        }
    }
    let Some(h) = header(rec) else {
        *torn += 1;
        return None;
    };
    if h.flags & FLAG_IN_USE == 0 {
        return None;
    }
    // Extension records carry attributes of their base record.
    let owner = if h.base == 0 {
        no
    } else {
        ref_record(h.base) as usize
    };
    if owner >= count || owner > u32::MAX as usize {
        return None;
    }
    let mut part = Contribution {
        owner,
        ..Default::default()
    };
    if h.base == 0 {
        part.seq = h.seq;
        part.flags |= F_IN_USE;
        if h.flags & FLAG_DIRECTORY != 0 {
            part.flags |= F_DIR;
        }
    }
    for a in attributes(rec, &h) {
        match a.kind {
            ATTR_STANDARD_INFORMATION => {
                if let Some(v) = a.resident_value() {
                    part.modified = Some(modified_unix_secs(v));
                }
            }
            ATTR_FILE_NAME => {
                let Some(f) = a.resident_value().and_then(file_name) else {
                    continue;
                };
                if f.namespace == NAMESPACE_DOS {
                    continue;
                }
                // Count the names here: the record header's link count
                // includes the DOS alias most long names have.
                part.flags |= if part.flags & F_NAMED == 0 {
                    F_NAMED
                } else {
                    F_MULTIPLE
                };
                let parent = ref_record(f.parent);
                if parent > u32::MAX as u64 {
                    continue;
                }
                let start = arena.len();
                let (pairs, _) = f.name.as_chunks::<2>();
                let units = pairs.iter().map(|c| u16::from_le_bytes(*c));
                arena.extend(
                    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
                );
                let (Ok(start32), Ok(len)) =
                    (u32::try_from(start), u16::try_from(arena.len() - start))
                else {
                    arena.truncate(start);
                    continue;
                };
                names.push(NameRef {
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
                            part.size = Some(s);
                        }
                    }
                } else if let Some(v) = a.resident_value() {
                    part.size = Some(v.len() as u64);
                }
            }
            ATTR_REPARSE_POINT => {
                if let Some(tag) = a.resident_value().and_then(|v| u32_at(v, 0)) {
                    if tag == REPARSE_TAG_MOUNT_POINT || tag == REPARSE_TAG_SYMLINK {
                        part.flags |= F_LINK;
                    }
                }
            }
            _ => {}
        }
    }
    Some(part)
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
    pub direct: crate::index::DirectFiles,
    pub identities: Vec<u64>,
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
    if list.len() == cap {
        list.pop();
    }
    list.insert(at, (size, name));
}

/// One directory inside the root.
struct Node {
    rec: u32,
    parent: u32,
    depth: usize,
}

/// All roots of the same immutable volume share these directory edges.
pub(crate) struct Layout {
    // Record to dense child slot. Children hold name indices, including the owner.
    directory_slot: Vec<u32>,
    offsets: Vec<u32>,
    children: Vec<u32>,
    files: Option<Buckets>,
}

struct Buckets {
    offsets: Vec<u32>,
    keys: Vec<u32>,
}
impl Buckets {
    fn get(&self, parent: u32) -> &[u32] {
        let i = parent as usize;
        &self.keys[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }
}

#[derive(Default)]
struct LocalTop {
    files: Vec<(u64, u32)>,
    multi: bool,
}
impl LocalTop {
    // A bucket traversal changes encounter order, so use original name
    // indices to break ties, including across worker boundaries.
    fn add(&mut self, size: u64, id: u32) {
        let before = |&(s, k): &(u64, u32)| s > size || (s == size && k <= id);
        if size == 0 || (self.files.len() == LARGEST_FILES && self.files.last().is_some_and(before))
        {
            return;
        }
        let at = self.files.partition_point(before);
        if self.files.len() == LARGEST_FILES {
            self.files.pop();
        }
        self.files.insert(at, (size, id));
    }
    fn merge(mut self, other: Self) -> Self {
        self.multi |= other.multi;
        for (s, k) in other.files {
            self.add(s, k);
        }
        self
    }
}

impl Layout {
    pub(crate) fn new(r: &Records) -> Self {
        let n = r.len();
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
        let is_listed_dir = |d: usize, name: u32| {
            name != NONE && r.flags[d] & (F_IN_USE | F_LINK) == F_IN_USE && !is_meta(d)
        };
        let mut offsets = vec![0u32; n + 1];
        for (d, &name) in primary.iter().enumerate() {
            if is_listed_dir(d, name) {
                offsets[r.names[name as usize].parent as usize + 1] += 1;
            }
        }
        for i in 0..n {
            offsets[i + 1] += offsets[i];
        }
        let mut fill = offsets.clone();
        let mut children = vec![0u32; offsets[n] as usize];
        for (d, name) in primary.iter_mut().enumerate() {
            if is_listed_dir(d, *name) {
                let p = r.names[*name as usize].parent as usize;
                children[fill[p] as usize] = std::mem::replace(name, fill[p]);
                fill[p] += 1;
            }
        }
        drop(fill);
        Self {
            directory_slot: primary,
            offsets,
            children,
            files: None,
        }
    }
    pub(crate) fn batch(r: &Records) -> Self {
        let mut layout = Self::new(r);
        if r.names.len() >= u32::MAX as usize
            || r.len()
                .saturating_mul(8)
                .saturating_add(r.names.len().saturating_mul(4))
                > 128 << 20
        {
            return layout;
        }
        let mut offsets = vec![0u32; r.len() + 1];
        let eligible = |nm: &NameRef| {
            let o = nm.owner as usize;
            let p = nm.parent as usize;
            p < r.len()
                && r.flags[o] & (F_IN_USE | F_LINK | F_DIR) == F_IN_USE
                && !is_meta(o)
                && r.seq[p] == nm.parent_seq
        };
        for nm in &r.names {
            if eligible(nm) {
                offsets[nm.parent as usize + 1] += 1;
            }
        }
        for i in 0..r.len() {
            offsets[i + 1] += offsets[i];
        }
        let mut keys = vec![0u32; offsets[r.len()] as usize];
        let mut fill = offsets.clone();
        for (i, nm) in r.names.iter().enumerate() {
            if eligible(nm) {
                let at = &mut fill[nm.parent as usize];
                keys[*at as usize] = i as u32;
                *at += 1;
            }
        }
        layout.files = Some(Buckets { offsets, keys });
        layout
    }
}
pub(crate) fn build(r: &Records, opts: &TreeOptions<'_>) -> io::Result<Built> {
    build_in(r, opts, &Layout::new(r))
}

pub(crate) fn build_in(r: &Records, opts: &TreeOptions<'_>, layout: &Layout) -> io::Result<Built> {
    let n = r.len();
    if opts.root_rec >= n || r.flags[opts.root_rec] & (F_IN_USE | F_DIR) != F_IN_USE | F_DIR {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the root is not a directory in the volume index",
        ));
    }
    let Layout {
        directory_slot,
        offsets,
        children,
        files,
    } = layout;
    check_cancel(opts.cancel)?;

    // The directories inside the root, parents before children.
    let mut nodes = vec![Node {
        rec: opts.root_rec as u32,
        parent: NONE,
        depth: 0,
    }];
    let mut paths = vec![opts.root.to_path_buf()];
    let mut aggs = vec![DirAgg::default()];
    // In a batch we only visit directory buckets. Initialize one slot per
    // directory instead of clearing a volume-sized record map per root.
    // The volume root may have no incoming edge, so give it a separate slot.
    let slot = |rec: usize| {
        if files.is_none() {
            rec
        } else if rec == opts.root_rec {
            children.len()
        } else {
            directory_slot[rec] as usize
        }
    };
    let mut node_of = vec![
        NONE;
        if files.is_some() {
            children.len() + 1
        } else {
            n
        }
    ];
    node_of[slot(opts.root_rec)] = 0;
    let mut i = 0;
    while i < nodes.len() {
        let rec = nodes[i].rec as usize;
        let depth = nodes[i].depth;
        for &key in &children[offsets[rec] as usize..offsets[rec + 1] as usize] {
            let name = &r.names[key as usize];
            let c = name.owner as usize;
            if node_of[slot(c)] != NONE {
                continue;
            }
            let path = paths[i].join(r.name(name));
            let excluded = opts.exclude.is_some_and(|e| is_under(&path, e));
            let too_deep = opts.max_depth.is_some_and(|m| depth + 1 > m);
            if excluded || too_deep {
                aggs[i].add_dir_only();
                continue;
            }
            node_of[slot(c)] = nodes.len() as u32;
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

    let mut multi = false;
    // Files, into their directory's totals and the largest-file lists.
    let mut overall: Vec<(u64, u32)> = Vec::with_capacity(LARGEST_FILES + 1);
    let mut lists: Vec<Vec<(u64, u32)>> = vec![Vec::new(); nodes.len()];
    if let Some(buckets) = files {
        use rayon::prelude::*;
        let visit =
            |a: &mut [DirAgg], l: &mut [Vec<(u64, u32)>], group: &[Node]| -> io::Result<LocalTop> {
                let mut top = LocalTop::default();
                for ((agg, list), node) in a.iter_mut().zip(l).zip(group) {
                    check_cancel(opts.cancel)?;
                    for (i, &key) in buckets.get(node.rec).iter().enumerate() {
                        if i % 65536 == 0 {
                            check_cancel(opts.cancel)?;
                        }
                        let owner = r.names[key as usize].owner as usize;
                        let size = r.size[owner];
                        top.multi |= r.flags[owner] & F_MULTIPLE != 0;
                        agg.add_file(size);
                        offer(list, crate::index::TOP, size, key);
                        top.add(size, key);
                    }
                }
                Ok(top)
            };
        let top = if nodes.len() >= 512 && buckets.keys.len() >= 65536 {
            crate::index::parallel(|| {
                aggs.par_chunks_mut(256)
                    .zip(lists.par_chunks_mut(256))
                    .zip(nodes.par_chunks(256))
                    .map(|((a, l), n)| visit(a, l, n))
                    .try_reduce(LocalTop::default, |a, b| Ok(a.merge(b)))
            })?
        } else {
            visit(&mut aggs, &mut lists, &nodes)?
        };
        overall = top.files;
        multi = top.multi;
    } else {
        for (i, nm) in r.names.iter().enumerate() {
            if i % 65536 == 0 {
                check_cancel(opts.cancel)?;
            }
            let o = nm.owner as usize;
            let p = nm.parent as usize;
            if r.flags[o] & (F_IN_USE | F_DIR | F_LINK) != F_IN_USE || is_meta(o) {
                continue;
            }
            if p >= n || node_of[p] == NONE || r.seq[p] != nm.parent_seq {
                continue;
            }
            multi |= r.flags[o] & F_MULTIPLE != 0;
            let node = node_of[p] as usize;
            let size = r.size[o];
            aggs[node].add_file(size);
            offer(&mut overall, LARGEST_FILES, size, i as u32);
            offer(&mut lists[node], crate::index::TOP, size, i as u32);
        }
    }

    let mut direct = crate::index::DirectFiles::default();
    for (path, list) in paths.iter().zip(&mut lists) {
        direct.add(
            path,
            list.iter().map(|&(size, key)| {
                let nm = &r.names[key as usize];
                let t = r.modified[nm.owner as usize];
                crate::index::FileItem {
                    name: r.name(nm).into(),
                    size,
                    modified_ms: (t != 0).then_some(i64::from(t) * 1000),
                }
            }),
        );
        list.truncate(DIR_LARGEST_FILES);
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
            dir: paths[node_of[slot(nm.parent as usize)] as usize].clone(),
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
    // A name outside this root can change a hard-linked file's size.
    // Without an alias inventory we cannot certify those journal updates.
    let identities = if multi || r.torn != 0 {
        vec![]
    } else {
        nodes
            .iter()
            .rev()
            .map(|node| u64::from(node.rec) | (u64::from(r.seq[node.rec as usize]) << 48))
            .collect()
    };
    Ok(Built {
        direct,
        identities,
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
    fn indexed_slices_match_sequential_order_and_names() {
        let mut r = volume();
        r.size.fill(42);
        let root = PathBuf::from("C:\\");
        let shared = Layout::batch(&r);
        for id in [5, 40, 41, 42] {
            let a = build(&r, &opts(&root, id)).unwrap();
            let b = build_in(&r, &opts(&root, id), &shared).unwrap();
            assert_eq!(a.entries, b.entries);
            assert_eq!(a.largest_files, b.largest_files);
            for e in &a.entries {
                assert_eq!(a.direct.get(&e.path), b.direct.get(&e.path));
            }
        }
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
    fn a_reused_record_is_another_directory() {
        let r = volume();
        assert_eq!(r.directory((3 << 48) | 41), Some(41));
        assert_eq!(r.directory((4 << 48) | 41), None, "made after the read");
        assert_eq!(r.directory((1 << 48) | 50), None, "a file");
        assert_eq!(r.directory((1 << 48) | 9_999), None, "past the end");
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

    /// A record NTFS would write for a file: its header's link count covers
    /// every `$FILE_NAME`, the DOS 8.3 alias too.
    fn file_record(names: &[(u8, &str)], links: u16) -> Vec<u8> {
        let names: Vec<_> = names
            .iter()
            .map(|&(namespace, name)| {
                let value = file_name_value((5u64 << 48) | 40, namespace, name);
                resident(ATTR_FILE_NAME, &value)
            })
            .collect();
        let mut r = record(1, FLAG_IN_USE, 0, &names);
        put16(&mut r, 0x12, links);
        r
    }

    /// An extension record of file 50 holding one more `$FILE_NAME`.
    fn extension_record(parent: u64, namespace: u8, name: &str) -> Vec<u8> {
        let value = file_name_value(parent, namespace, name);
        let base = (1u64 << 48) | 50;
        record(1, FLAG_IN_USE, base, &[resident(ATTR_FILE_NAME, &value)])
    }

    /// A directory in record 40, then `recs` in the order given.
    fn parsed(recs: &[(usize, &[u8])]) -> Records {
        let mut r = Records::new(64);
        let name = resident(
            ATTR_FILE_NAME,
            &file_name_value((5u64 << 48) | 5, 3, "root"),
        );
        let mut dir = record(5, FLAG_IN_USE | FLAG_DIRECTORY, 0, &[name]);
        r.parse_record(&mut dir, 40);
        for &(no, rec) in recs {
            r.parse_record(&mut rec.to_vec(), no);
        }
        r
    }

    /// What a checkpoint of directory 40 would store, the same from both
    /// ways of building; empty when none may be stored.
    fn checkpoint(r: &Records) -> Vec<u64> {
        let root = PathBuf::from("C:\\root");
        let single = build(r, &opts(&root, 40)).unwrap().identities;
        let batch = build_in(r, &opts(&root, 40), &Layout::batch(r)).unwrap();
        assert_eq!(single, batch.identities);
        single
    }

    const LONG: (u8, &str) = (1, "f3-renamed.bin");
    const ALIAS: (u8, &str) = (NAMESPACE_DOS, "F3-REN~1.BIN");

    #[test]
    fn a_short_name_is_not_a_hard_link() {
        // Windows gives "f3-renamed.bin" the alias "F3-REN~1.BIN" on volumes
        // that create 8.3 names: a link count of 2 for a file with one link.
        let r = parsed(&[
            (50, &file_record(&[LONG, ALIAS], 2)),
            (51, &file_record(&[ALIAS, LONG], 2)),
            (52, &file_record(&[(3, "plain.txt")], 1)),
        ]);
        assert_eq!(checkpoint(&r), [(5u64 << 48) | 40]);

        // Nor is an alias that sits in an extension record.
        let r = parsed(&[
            (50, &file_record(&[LONG], 2)),
            (51, &extension_record((5u64 << 48) | 40, ALIAS.0, ALIAS.1)),
        ]);
        assert_eq!(checkpoint(&r), [(5u64 << 48) | 40]);
    }

    #[test]
    fn a_hard_linked_file_rules_out_a_checkpoint() {
        let both = file_record(&[LONG, ALIAS, (0, "second.bin")], 3);
        assert!(checkpoint(&parsed(&[(50, &both)])).is_empty());

        // The other link in an extension record, read after or before the
        // file's own record, and in a directory outside the root.
        let base = file_record(&[LONG, ALIAS], 3);
        let link = extension_record((7u64 << 48) | 41, 0, "elsewhere.bin");
        assert!(checkpoint(&parsed(&[(50, &base), (51, &link)])).is_empty());
        assert!(checkpoint(&parsed(&[(49, &link), (50, &base)])).is_empty());
    }

    #[test]
    fn parallel_blocks_preserve_extension_order() {
        let mut raw = Vec::new();
        let file = file_name_value((5u64 << 48) | 40, 1, "中文.bin");
        let base = record(1, FLAG_IN_USE, 0, &[resident(ATTR_FILE_NAME, &file)]);
        let ext = record(
            1,
            FLAG_IN_USE,
            (1u64 << 48) | 19,
            &[resident(ATTR_DATA, b"test")],
        );
        // A second name for record 20, in another worker's block.
        let link = record(
            1,
            FLAG_IN_USE,
            (1u64 << 48) | 20,
            &[resident(ATTR_FILE_NAME, &file)],
        );
        let stride = base.len();
        for i in 0..4096 {
            raw.extend_from_slice(match i {
                3000 => &ext,
                3001 => &link,
                _ => &base,
            });
        }
        let mut serial = Records::new(4096);
        let mut threaded = Records::new(4096);
        for (i, r) in raw.clone().chunks_exact_mut(stride).enumerate() {
            serial.parse_record(r, i);
        }
        threaded.parse_chunk(&mut raw, 0, stride).unwrap();
        assert_eq!(serial.flags, threaded.flags);
        assert_eq!(threaded.flags[19] & F_MULTIPLE, 0);
        assert_ne!(threaded.flags[20] & F_MULTIPLE, 0);
        assert_eq!(serial.seq, threaded.seq);
        assert_eq!(serial.size, threaded.size);
        assert_eq!(serial.arena, threaded.arena);
        assert_eq!(serial.names.len(), threaded.names.len());
        for (a, b) in serial.names.iter().zip(&threaded.names) {
            assert_eq!((a.owner, a.start, a.len), (b.owner, b.start, b.len));
        }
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
            (F_IN_USE | F_NAMED, 3, 4096, 42)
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
