//! Filesystem scanning.
//!
//! This module produces **pure data** — it never touches SQLite (see
//! `DESIGN.md` §1). [`scan`] reads a tree and returns directory-level
//! aggregates (`ScanResult`) plus a summary and warnings. It reads the NTFS
//! volume index when it can (Windows, administrator rights, NTFS) and walks
//! the directories otherwise; both give the same result.

pub mod aggregate;
pub mod entry;
pub mod journal;
pub mod largest;
mod ntfs;
pub mod walker;

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub use aggregate::DirAgg;
pub use entry::DirEntry;
pub use largest::{LargeFile, DIR_LARGEST_FILES, DIR_LARGEST_MIN_BYTES, LARGEST_FILES};
pub use ntfs::VolumeIndex;

/// Environment variable that overrides [`ScanMethodChoice::Auto`]: `walk`
/// or `index`. Tests set it to `walk` (an elevated test run would otherwise
/// read the index, which may not show files written a moment ago).
pub const SCAN_METHOD_ENV: &str = "DISKDRIFT_SCAN_METHOD";

/// How to read the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanMethodChoice {
    /// The volume index when it can be read, a walk otherwise (or as
    /// [`SCAN_METHOD_ENV`] says).
    #[default]
    Auto,
    /// Always walk the directories.
    Walk,
    /// Always read the volume index; fail where it cannot be read.
    Index,
}

/// How a tree was actually read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMethod {
    /// Directory by directory.
    Walk,
    /// From the NTFS volume index (the MFT).
    Index,
}

impl ScanMethod {
    /// Stable name, as stored and printed: `walk` or `index`.
    pub fn as_str(self) -> &'static str {
        match self {
            ScanMethod::Walk => "walk",
            ScanMethod::Index => "index",
        }
    }

    pub fn parse(s: &str) -> Option<ScanMethod> {
        match s {
            "walk" => Some(ScanMethod::Walk),
            "index" => Some(ScanMethod::Index),
            _ => None,
        }
    }
}

/// Input to a scan. `root` should be an absolute, stable spelling of the
/// directory (the snapshot service normalizes it) so that snapshot keys line
/// up across runs.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// The directory to scan.
    pub root: PathBuf,
    /// A subtree to ignore entirely (DiskDrift's own data directory).
    pub exclude: Option<PathBuf>,
    /// Maximum directory depth to descend into; `None` means unlimited.
    pub max_depth: Option<usize>,
    /// How to read the tree.
    pub method: ScanMethodChoice,
}

/// Top-level totals of a scan (they always equal the root entry's aggregate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanSummary {
    pub total_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub skipped_count: u64,
    pub elapsed: Duration,
}

/// The category of a non-fatal scan problem (for future analysis/reporting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningKind {
    /// `metadata` on an entry failed — it vanished mid-scan.
    StatFailed,
    /// A directory could not be read (permission denied / vanished).
    UnreadableDir,
    /// The directory iterator itself reported an error.
    EntryReadFailed,
}

/// One non-fatal problem encountered during a scan.
#[derive(Debug, Clone)]
pub struct ScanWarning {
    pub path: PathBuf,
    pub error: String,
    pub kind: WarningKind,
}

/// Final output of a scan: every accounted directory + summary, and the
/// largest files: the [`LARGEST_FILES`] largest overall plus the
/// [`DIR_LARGEST_FILES`] largest below each directory of at least
/// [`DIR_LARGEST_MIN_BYTES`], each file once. Direct summaries are volatile.
#[derive(Debug, Clone)]
pub struct ScanResult {
    pub root: PathBuf,
    pub entries: Vec<DirEntry>,
    pub summary: ScanSummary,
    pub warnings: Vec<ScanWarning>,
    /// Biggest first.
    pub largest_files: Vec<LargeFile>,
    /// Volatile direct children only, never included in snapshot exports.
    pub direct: crate::index::DirectFiles,
    /// Full NTFS references, in entry order. Empty on ordinary walks.
    pub identities: Vec<u64>,
    /// How the tree was read.
    pub method: ScanMethod,
}

/// Scan `opts.root`, reporting visiting progress through `on_progress`.
///
/// Errors affecting the **root itself** are returned as `Err`; every other
/// problem is folded into `summary.skipped_count` / `warnings`.
pub fn scan(opts: &ScanOptions, on_progress: &mut dyn FnMut(u64)) -> io::Result<ScanResult> {
    run(opts, on_progress, None)
}

/// Like [`scan`], but stops as soon as `cancel` reads `true` (it is checked
/// before every entry, so another thread can set it at any time). A cancelled
/// scan returns an [`io::ErrorKind::Interrupted`] error and no partial result.
pub fn scan_cancellable(
    opts: &ScanOptions,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> io::Result<ScanResult> {
    run(opts, on_progress, Some(cancel))
}

/// Scan `opts.root` from a volume index read earlier, possibly by another
/// process (see [`VolumeIndex`]); `opts.method` is not consulted. The root
/// must be on the index's volume. Windows only.
pub fn scan_with_index(
    opts: &ScanOptions,
    index: &VolumeIndex,
    cancel: Option<&AtomicBool>,
) -> io::Result<ScanResult> {
    ntfs::scan_with_index(
        &ntfs::IndexOptions {
            root: &opts.root,
            exclude: opts.exclude.as_deref(),
            max_depth: opts.max_depth,
            cancel,
        },
        index,
    )
}

/// The device path of the volume holding `path` (`\\?\Volume{…}`), as
/// [`VolumeIndex::volume`] spells it. Windows only.
pub fn volume_of(path: &std::path::Path) -> io::Result<String> {
    ntfs::volume_of(path)
}

/// `Auto` as [`SCAN_METHOD_ENV`] narrows it.
fn resolve(choice: ScanMethodChoice) -> ScanMethodChoice {
    if choice != ScanMethodChoice::Auto {
        return choice;
    }
    match std::env::var(SCAN_METHOD_ENV).as_deref() {
        Ok("walk") => ScanMethodChoice::Walk,
        Ok("index") => ScanMethodChoice::Index,
        _ => ScanMethodChoice::Auto,
    }
}

fn run(
    opts: &ScanOptions,
    on_progress: &mut dyn FnMut(u64),
    cancel: Option<&AtomicBool>,
) -> io::Result<ScanResult> {
    let walk = |on_progress: &mut dyn FnMut(u64)| {
        let walk_opts = walker::WalkOptions {
            root: &opts.root,
            exclude: opts.exclude.as_deref(),
            max_depth: opts.max_depth,
            cancel,
        };
        walker::run(&walk_opts, on_progress)
    };
    let index_opts = ntfs::IndexOptions {
        root: &opts.root,
        exclude: opts.exclude.as_deref(),
        max_depth: opts.max_depth,
        cancel,
    };
    match resolve(opts.method) {
        ScanMethodChoice::Walk => walk(on_progress),
        ScanMethodChoice::Index => ntfs::scan(&index_opts, on_progress),
        ScanMethodChoice::Auto => match ntfs::scan(&index_opts, on_progress) {
            Ok(result) => Ok(result),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            // Not NTFS, no administrator rights, or anything unexpected.
            Err(_) => walk(on_progress),
        },
    }
}
