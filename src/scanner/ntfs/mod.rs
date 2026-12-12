//! Scanning by reading the NTFS volume index (the MFT) instead of listing
//! every directory: one sequential read of the index gives every file's
//! name, directory and size. On a 480 GB system drive this takes about 4 s
//! where a walk takes about 40 s.
//!
//! It needs administrator rights (Windows only lets them open a volume) and
//! an NTFS volume; [`super::scan`] falls back to a walk otherwise. The index
//! is read as the disk holds it, so changes from the last few seconds that
//! Windows has not written out yet may be missing.

mod record;
mod tree;
#[cfg(windows)]
mod volume;

use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::ScanResult;

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct IndexOptions<'a> {
    pub root: &'a Path,
    pub exclude: Option<&'a Path>,
    pub max_depth: Option<usize>,
    pub cancel: Option<&'a AtomicBool>,
}

#[cfg(windows)]
pub(crate) fn scan(
    opts: &IndexOptions<'_>,
    on_progress: &mut dyn FnMut(u64),
) -> io::Result<ScanResult> {
    use super::{ScanMethod, ScanSummary, ScanWarning, WarningKind};
    use std::time::Instant;

    let started = Instant::now();
    let vol = volume::read(opts.root, on_progress, opts.cancel)?;
    let built = tree::build(
        &vol.records,
        &tree::TreeOptions {
            root: opts.root,
            root_rec: vol.root_rec,
            exclude: opts.exclude,
            max_depth: opts.max_depth,
            cancel: opts.cancel,
        },
    )?;
    let mut warnings = Vec::new();
    if vol.records.torn > 0 {
        warnings.push(ScanWarning {
            path: opts.root.to_path_buf(),
            error: format!(
                "{} index records changed while being read; what they describe is not counted",
                vol.records.torn
            ),
            kind: WarningKind::EntryReadFailed,
        });
    }
    let root = &built
        .entries
        .last()
        .expect("the root is always an entry")
        .agg;
    let summary = ScanSummary {
        total_size: root.total_size,
        file_count: root.file_count,
        dir_count: root.dir_count,
        skipped_count: warnings.len() as u64,
        elapsed: started.elapsed(),
    };
    Ok(ScanResult {
        root: opts.root.to_path_buf(),
        entries: built.entries,
        summary,
        warnings,
        largest_files: built.largest_files,
        method: ScanMethod::Index,
    })
}

#[cfg(not(windows))]
pub(crate) fn scan(
    _opts: &IndexOptions<'_>,
    _on_progress: &mut dyn FnMut(u64),
) -> io::Result<ScanResult> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the volume index is read on Windows only",
    ))
}
