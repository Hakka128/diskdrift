//! Scanning by reading the NTFS volume index (the MFT) instead of listing
//! every directory: one sequential read of the index gives every file's
//! name, directory and size. On a 480 GB system drive this takes about 4 s
//! where a walk takes about 40 s.
//!
//! Reading a volume needs administrator rights (Windows only lets them open
//! one) and NTFS; [`super::scan`] falls back to a walk otherwise. A program
//! without those rights can still use the index through a [`VolumeIndex`]
//! that an elevated helper read and saved to a file.
//!
//! The index is read as the disk holds it, so changes from the last few
//! seconds that Windows has not written out yet may be missing.

mod indexfile;
mod record;
mod tree;
#[cfg(windows)]
pub(crate) mod volume;

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::ScanResult;

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct IndexOptions<'a> {
    pub root: &'a Path,
    pub exclude: Option<&'a Path>,
    pub max_depth: Option<usize>,
    pub cancel: Option<&'a AtomicBool>,
}

#[cfg(not(windows))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "the volume index is read on Windows only",
    )
}

/// One volume's index as read from the disk: every file's name, directory,
/// size and modification time. [`VolumeIndex::read_volume`] needs
/// administrator rights; saving it, loading it back and
/// [`super::scan_with_index`] do not.
pub struct VolumeIndex {
    records: tree::Records,
    header: indexfile::Header,
    layout: std::sync::OnceLock<tree::Layout>,
}

impl VolumeIndex {
    /// Allocate the extra file adjacency only for batches sharing a volume.
    pub fn prepare_batch(&self) {
        self.layout
            .get_or_init(|| tree::Layout::batch(&self.records));
    }
    /// Read the index of the volume holding `path` (Windows, administrator
    /// rights, NTFS).
    #[cfg(windows)]
    pub fn read_volume(path: &Path) -> io::Result<VolumeIndex> {
        let device = volume::volume_device(path)?;
        let started = std::time::Instant::now();
        let records = volume::read_device(&device, &mut |_| {}, None)?;
        Ok(VolumeIndex {
            records,
            layout: Default::default(),
            header: indexfile::Header {
                volume: device.to_string_lossy().into_owned(),
                created_at_ms: chrono::Utc::now().timestamp_millis(),
                read_ms: started.elapsed().as_millis() as u64,
            },
        })
    }

    #[cfg(not(windows))]
    pub fn read_volume(_path: &Path) -> io::Result<VolumeIndex> {
        Err(unsupported())
    }

    /// Write it to `path`, replacing what is there only once it is complete.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut partial = path.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        let written = File::create(&partial)
            .and_then(|file| indexfile::write(&self.records, &self.header, &file).map(|()| file))
            .and_then(|file| file.sync_all());
        if let Err(e) = written {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
        std::fs::rename(&partial, path)
    }

    /// Read one back from a file [`VolumeIndex::save`] wrote.
    pub fn load(path: &Path) -> io::Result<VolumeIndex> {
        let (records, header) = indexfile::read(File::open(path)?)?;
        Ok(VolumeIndex {
            records,
            header,
            layout: Default::default(),
        })
    }

    /// The volume's device path (`\\?\Volume{…}`).
    pub fn volume(&self) -> &str {
        &self.header.volume
    }

    /// When the volume was read, Unix epoch milliseconds (UTC).
    pub fn created_at_ms(&self) -> i64 {
        self.header.created_at_ms
    }

    /// How long reading the volume took.
    pub fn read_duration(&self) -> Duration {
        Duration::from_millis(self.header.read_ms)
    }
}

/// The device path of the volume holding `path` (`\\?\Volume{…}`), as
/// [`VolumeIndex::volume`] spells it.
#[cfg(windows)]
pub(crate) fn volume_of(path: &Path) -> io::Result<String> {
    Ok(volume::volume_device(path)?.to_string_lossy().into_owned())
}

#[cfg(not(windows))]
pub(crate) fn volume_of(_path: &Path) -> io::Result<String> {
    Err(unsupported())
}

#[cfg(windows)]
fn result(opts: &IndexOptions<'_>, built: tree::Built, torn: u64, elapsed: Duration) -> ScanResult {
    use super::{ScanMethod, ScanSummary, ScanWarning, WarningKind};

    let mut warnings = Vec::new();
    if torn > 0 {
        warnings.push(ScanWarning {
            path: opts.root.to_path_buf(),
            error: format!(
                "{torn} index records changed while being read; what they describe is not counted"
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
        elapsed,
    };
    ScanResult {
        root: opts.root.to_path_buf(),
        entries: built.entries,
        summary,
        warnings,
        largest_files: built.largest_files,
        direct: built.direct,
        identities: built.identities,
        method: ScanMethod::Index,
    }
}

#[cfg(windows)]
fn tree_options<'a>(opts: &IndexOptions<'a>, root_rec: usize) -> tree::TreeOptions<'a> {
    tree::TreeOptions {
        root: opts.root,
        root_rec,
        exclude: opts.exclude,
        max_depth: opts.max_depth,
        cancel: opts.cancel,
    }
}

#[cfg(windows)]
fn not_in_the_index() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "the root is not in the volume index",
    )
}

/// Read the volume holding the root and scan the root from it.
#[cfg(windows)]
pub(crate) fn scan(
    opts: &IndexOptions<'_>,
    on_progress: &mut dyn FnMut(u64),
) -> io::Result<ScanResult> {
    let started = std::time::Instant::now();
    let vol = volume::read(opts.root, on_progress, opts.cancel)?;
    let root_rec = vol
        .records
        .directory(vol.root)
        .ok_or_else(not_in_the_index)?;
    let built = tree::build(&vol.records, &tree_options(opts, root_rec))?;
    Ok(result(opts, built, vol.records.torn, started.elapsed()))
}

#[cfg(not(windows))]
pub(crate) fn scan(
    _opts: &IndexOptions<'_>,
    _on_progress: &mut dyn FnMut(u64),
) -> io::Result<ScanResult> {
    Err(unsupported())
}

/// Scan the root from an index read earlier. The root must be on the
/// index's volume. The scan's duration counts the reading of the volume.
#[cfg(windows)]
pub(crate) fn scan_with_index(
    opts: &IndexOptions<'_>,
    index: &VolumeIndex,
) -> io::Result<ScanResult> {
    let started = std::time::Instant::now();
    let volume = volume_of(opts.root)?;
    if !volume.eq_ignore_ascii_case(index.volume()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the root is not on the volume this index was read from",
        ));
    }
    let root_rec = index
        .records
        .directory(volume::file_reference(opts.root)?)
        .ok_or_else(not_in_the_index)?;
    let built = tree::build_in(
        &index.records,
        &tree_options(opts, root_rec),
        index
            .layout
            .get_or_init(|| tree::Layout::new(&index.records)),
    )?;
    Ok(result(
        opts,
        built,
        index.records.torn,
        started.elapsed() + index.read_duration(),
    ))
}

#[cfg(not(windows))]
pub(crate) fn scan_with_index(
    _opts: &IndexOptions<'_>,
    _index: &VolumeIndex,
) -> io::Result<ScanResult> {
    Err(unsupported())
}
