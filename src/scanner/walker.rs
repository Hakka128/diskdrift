//! Explicit-stack depth-first walk over a directory tree.
//!
//! Design points (see `DESIGN.md`):
//! - Iterative stack (not OS recursion) so paths thousands of levels deep
//!   cannot overflow the call stack.
//! - `symlink_metadata`-equivalent semantics per entry: symlinks are never
//!   followed, so symlink loops cannot recurse forever.
//! - Best-effort accounting: permission-denied / vanished entries become
//!   `skipped` counters plus warnings — a single bad entry never fails the run.
//! - Default does not cross filesystem/mount boundaries on Unix (`dev()`);
//!   see `DESIGN.md` §6 for the Windows limitation.

use std::fs::{self, ReadDir};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::pathutil::is_under;

use super::aggregate::DirAgg;
use super::entry::DirEntry;
use super::largest::{
    merge_largest, LargeFile, TopFiles, DIR_LARGEST_FILES, DIR_LARGEST_MIN_BYTES, LARGEST_FILES,
};
use super::{ScanMethod, ScanResult, ScanSummary, ScanWarning, WarningKind};

/// Configuration for one walk. The root must already be absolute & canonical
/// (or at least a stable absolute spelling); the caller is responsible for
/// normalization so that snapshot keys stay consistent across runs.
pub(crate) struct WalkOptions<'a> {
    pub root: &'a Path,
    /// Subtree to ignore entirely (DiskDrift's own data directory).
    pub exclude: Option<&'a Path>,
    /// Maximum directory depth to descend into (`None` = unlimited).
    pub max_depth: Option<usize>,
    /// Checked before every entry; once it reads `true` the walk stops with
    /// an [`io::ErrorKind::Interrupted`] error and returns no partial result.
    pub cancel: Option<&'a AtomicBool>,
}

/// One active directory being visited. Holds an owned [`ReadDir`] so no
/// self-referential borrows are needed.
struct Frame {
    readdir: ReadDir,
    path: PathBuf,
    agg: DirAgg,
    depth: usize,
    /// The largest files below this directory so far.
    files: TopFiles,
    direct: Vec<crate::index::FileItem>,
}

/// The device id of a metadata, where the platform can provide one.
#[cfg(unix)]
fn unix_dev(md: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(md.dev())
}

/// On non-Unix platforms we cannot cheaply obtain a stable device id from
/// `std`, so filesystem-boundary detection is disabled (recorded limitation).
#[cfg(not(unix))]
fn unix_dev(_md: &fs::Metadata) -> Option<u64> {
    None
}

/// Walk `opts.root` and produce the aggregate result.
/// Errors from the *root itself* (missing / not a directory / unreadable) are
/// returned to the caller; all nested problems are folded into `skipped`.
pub(crate) fn run(
    opts: &WalkOptions<'_>,
    on_progress: &mut dyn FnMut(u64),
) -> io::Result<ScanResult> {
    let started = Instant::now();

    let root_md = fs::symlink_metadata(opts.root)?;
    if !root_md.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "root is not a directory",
        ));
    }
    let root_dev = unix_dev(&root_md);

    let root_readdir = fs::read_dir(opts.root)?;
    let mut stack: Vec<Frame> = vec![Frame {
        readdir: root_readdir,
        path: opts.root.to_path_buf(),
        agg: DirAgg::default(),
        depth: 0,
        files: TopFiles::new(DIR_LARGEST_FILES),
        direct: Vec::new(),
    }];

    let mut direct = crate::index::DirectFiles::default();
    let mut entries: Vec<DirEntry> = Vec::new();
    let mut warnings: Vec<ScanWarning> = Vec::new();
    let mut largest = TopFiles::new(LARGEST_FILES);
    let mut dir_files: Vec<LargeFile> = Vec::new();
    let mut visited: u64 = 0;

    loop {
        if opts.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }

        let top_next = stack
            .last_mut()
            .expect("root frame is always alive")
            .readdir
            .next();

        // A directory is finished when its iterator is exhausted: pop it,
        // fold it into its parent, and record its entry. A big enough
        // directory records its largest files; they then compete in the
        // parent's list.
        if top_next.is_none() {
            let frame = stack.pop().expect("root frame is always alive");
            let is_root = stack.is_empty();
            direct.add(&frame.path, frame.direct);
            let files = frame.files.into_sorted();
            if frame.agg.total_size >= DIR_LARGEST_MIN_BYTES {
                dir_files.extend(files.iter().cloned());
            }
            if !is_root {
                let parent = stack.last_mut().expect("non-root frame has a parent");
                parent.agg.merge_child(&frame.agg);
                for file in files {
                    parent.files.push(file);
                }
            }
            entries.push(DirEntry {
                path: frame.path,
                agg: frame.agg,
            });
            if is_root {
                break;
            }
            continue;
        }

        match top_next.expect("checked Some above") {
            Err(e) => {
                // The directory iterator itself reported an error (an entry
                // disappeared between listing and reading).
                let top = stack.last_mut().expect("root frame is always alive");
                top.agg.add_skipped();
                let path = top.path.clone();
                warnings.push(ScanWarning {
                    path,
                    error: e.to_string(),
                    kind: WarningKind::EntryReadFailed,
                });
                continue;
            }
            Ok(entry) => {
                visited = visited.saturating_add(1);
                on_progress(visited);

                // metadata() does not traverse symlinks (lstat semantics).
                let md = match entry.metadata() {
                    Ok(md) => md,
                    Err(e) => {
                        let top = stack.last_mut().expect("root frame is always alive");
                        top.agg.add_skipped();
                        warnings.push(ScanWarning {
                            path: entry.path(),
                            error: e.to_string(),
                            kind: WarningKind::StatFailed,
                        });
                        continue;
                    }
                };
                let ft = md.file_type();

                // Symlinks are never followed and never counted (DESIGN §7).
                if ft.is_symlink() {
                    continue;
                }
                if !ft.is_dir() {
                    // Regular or special file (fifo/socket/device): count once.
                    let top = stack.last_mut().expect("root frame is always alive");
                    let size = md.len();
                    top.agg.add_file(size);
                    let for_dir = top.files.would_keep(size);
                    let for_all = largest.would_keep(size);
                    let for_direct = !direct.is_full()
                        && ft.is_file()
                        && size > 0
                        && (top.direct.len() < crate::index::TOP
                            || top.direct.last().is_some_and(|f| f.size < size));
                    if !(for_dir || for_all || for_direct) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let modified_ms = modified_ms(&md);
                    if for_direct {
                        let at = top.direct.partition_point(|f| f.size >= size);
                        if top.direct.len() == crate::index::TOP {
                            top.direct.pop();
                        }
                        if !(for_dir || for_all) {
                            top.direct.insert(
                                at,
                                crate::index::FileItem {
                                    name,
                                    size,
                                    modified_ms,
                                },
                            );
                            continue;
                        }
                        top.direct.insert(
                            at,
                            crate::index::FileItem {
                                name: name.clone(),
                                size,
                                modified_ms,
                            },
                        );
                    }
                    if for_dir || for_all {
                        let file = LargeFile {
                            dir: top.path.clone(),
                            name,
                            size,
                            modified_at_ms: modified_ms,
                        };
                        match (for_all, for_dir) {
                            (true, true) => {
                                largest.push(file.clone());
                                top.files.push(file);
                            }
                            (true, false) => largest.push(file),
                            (false, true) => top.files.push(file),
                            _ => {}
                        }
                    }
                    continue;
                }

                // From here on: a directory.
                let path = entry.path(); // built only for directories & failures

                if let Some(excl) = opts.exclude {
                    if is_under(&path, excl) {
                        top_dir_only(&mut stack);
                        continue;
                    }
                }
                if let Some(depth_limit) = opts.max_depth {
                    let parent_depth = stack.last().expect("root frame is always alive").depth;
                    if parent_depth + 1 > depth_limit {
                        top_dir_only(&mut stack);
                        continue;
                    }
                }
                if let Some(dev) = root_dev {
                    if let Some(child_dev) = unix_dev(&md) {
                        if child_dev != dev {
                            // Different filesystem: don't descend, count dir only.
                            top_dir_only(&mut stack);
                            continue;
                        }
                    }
                }

                match fs::read_dir(&path) {
                    Ok(child) => {
                        let parent_depth = stack.last().expect("root frame is always alive").depth;
                        stack.push(Frame {
                            readdir: child,
                            path: path.clone(),
                            agg: DirAgg::default(),
                            depth: parent_depth + 1,
                            files: TopFiles::new(DIR_LARGEST_FILES),
                            direct: Vec::new(),
                        });
                    }
                    Err(e) => {
                        // Directory unreadable (permission denied / vanished).
                        let top = stack.last_mut().expect("root frame is always alive");
                        top.agg.add_skipped();
                        warnings.push(ScanWarning {
                            path,
                            error: e.to_string(),
                            kind: WarningKind::UnreadableDir,
                        });
                    }
                }
            }
        }
    }

    let root_entry = entries.last().expect("root frame is always recorded");
    let summary = ScanSummary {
        total_size: root_entry.agg.total_size,
        file_count: root_entry.agg.file_count,
        dir_count: root_entry.agg.dir_count,
        skipped_count: warnings.len() as u64,
        elapsed: started.elapsed(),
    };

    Ok(ScanResult {
        root: opts.root.to_path_buf(),
        entries,
        summary,
        warnings,
        largest_files: merge_largest(largest.into_sorted(), dir_files),
        direct,
        identities: Vec::new(),
        method: ScanMethod::Walk,
    })
}

/// Modification time as Unix epoch milliseconds, when available.
fn modified_ms(md: &fs::Metadata) -> Option<i64> {
    let since_epoch = md
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    i64::try_from(since_epoch.as_millis()).ok()
}

/// Count a policy-excluded directory in the current top frame (1 dir, no data),
/// without descending. See DESIGN §13.
fn top_dir_only(stack: &mut [Frame]) {
    let top = stack.last_mut().expect("root frame is always alive");
    top.agg.add_dir_only();
}
