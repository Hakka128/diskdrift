//! Orchestration: normalize the root → scan (with progress) → transactional
//! persistence → a user-facing outcome. The service is what the CLI calls; it
//! knows neither clap nor terminal rendering.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::config;
use crate::error::{DiskDriftError, Result};
use crate::pathutil::{canonicalize_scope_path, is_under, normalize_abs};
use crate::scanner::journal::{Batch, OpenFile};
use crate::scanner::{self, ScanOptions, ScanResult, VolumeIndex};
use crate::storage::database::Checkpoint;
use crate::storage::models::{
    EntryToWrite, LargeFileToWrite, NewSnapshot, SnapshotExtras, SnapshotRecord,
};
use crate::storage::Storage;

/// Incremental snapshots take up from the last one for this long; then the
/// whole volume index is read again, so nothing they might miss stays wrong.
const FULL_READ_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

/// Everything the CLI needs to render a completed snapshot.
#[derive(Debug, Clone)]
pub struct SnapshotOutcome {
    pub snapshot_id: i64,
    /// Unix epoch ms (UTC) of the snapshot row.
    pub created_at_ms: i64,
    pub root_path: PathBuf,
    pub total_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub skipped_count: u64,
    pub elapsed: Duration,
    /// Non-fatal scan problems (permission/vanished/IO), carried for `--json`.
    pub warnings: Vec<crate::scanner::ScanWarning>,
    /// How the tree was read.
    pub method: crate::scanner::ScanMethod,
}

/// What `diskdrift status` reports.
#[derive(Debug, Clone)]
pub struct StatusReport {
    pub initialized: bool,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub db_size: u64,
    pub snapshot_count: i64,
    pub earliest: Option<SnapshotRecord>,
    pub latest: Option<SnapshotRecord>,
}

/// Long-lived entry point for the `snapshot`/`init` commands.
pub struct SnapshotService {
    data_dir: PathBuf,
    storage: Storage,
    direct: Option<crate::index::DirectFiles>,
    unchanged_from: Option<i64>,
}

impl SnapshotService {
    /// Open (and if needed create + migrate) the storage. Idempotent init.
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        Ok(Self::from_storage(Storage::init(&data_dir)?))
    }

    /// Also used for hint lookups, which must not create a new database.
    pub fn from_storage(storage: Storage) -> Self {
        Self {
            data_dir: storage.data_dir().to_owned(),
            storage,
            direct: None,
            unchanged_from: None,
        }
    }

    /// The spelling a root already has in the database when `root` is that
    /// same folder renamed only in letter case (Windows folders are
    /// case-insensitive): the old spelling must still lead to this very
    /// folder. Its history then goes on under one name. Two folders that
    /// really differ only in case (a case-sensitive folder) stay apart: the
    /// old spelling then leads to itself, or nowhere.
    fn root_as_stored(&self, root: PathBuf) -> Result<PathBuf> {
        if !cfg!(windows) {
            return Ok(root);
        }
        let text = root.to_string_lossy();
        let lower = text.to_lowercase();
        for known in self.storage.root_paths()? {
            if known == text || known.to_lowercase() != lower {
                continue;
            }
            let same_folder = std::fs::canonicalize(&known)
                .map(normalize_abs)
                .is_ok_and(|canon| canon == root);
            if same_folder {
                return Ok(PathBuf::from(known));
            }
        }
        Ok(root)
    }

    /// Resolve a user-supplied root to a normalized absolute path:
    /// joins the cwd for relative paths, then canonicalizes (the root's own
    /// symlink is followed exactly once so snapshot keys stay stable).
    pub fn resolve_root(raw: &Path) -> Result<PathBuf> {
        let abs = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            std::env::current_dir()?.join(raw)
        };
        let canon = std::fs::canonicalize(&abs).map_err(|e| DiskDriftError::RootUnavailable {
            path: abs.clone(),
            reason: e,
        })?;
        let canon = normalize_abs(canon);
        if !canon.is_dir() {
            return Err(DiskDriftError::RootNotADirectory(canon));
        }
        Ok(canon)
    }

    /// Record a snapshot of `raw_root`.
    pub fn run_snapshot(
        &mut self,
        raw_root: &Path,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<SnapshotOutcome> {
        let cancel = AtomicBool::new(false);
        // CLI callers may already have volume access. Never start or install
        // the desktop helper here. Honor a forced directory walk.
        #[cfg(windows)]
        if std::env::var(scanner::SCAN_METHOD_ENV).as_deref() != Ok("walk") {
            let root = self.root_as_stored(Self::resolve_root(raw_root)?)?;
            self.check_root_not_in_data_dir(&root)?;
            if let Some(base) = self.journal_baseline(&root)? {
                if let Ok(batch) = scanner::journal::read(&root, Some((base.journal, base.cursor)))
                {
                    match self.run_journal(&root, &batch, None, &cancel) {
                        Err(DiskDriftError::RootUnavailable { .. }) => {}
                        result => return result,
                    }
                }
            }
            if let Ok(mark) = scanner::journal::read(&root, None) {
                return self.run_with(&root, &cancel, Some(&mark), |opts, _| {
                    scanner::scan_cancellable(opts, on_progress, &cancel)
                });
            }
        }
        self.run_snapshot_cancellable(raw_root, on_progress, &cancel)
    }

    /// Like [`SnapshotService::run_snapshot`], but gives up as soon as
    /// `cancel` reads `true` (another thread may set it at any time during the
    /// scan). A cancelled snapshot returns [`DiskDriftError::Cancelled`] and
    /// stores nothing. Once the scan has finished and saving has begun, the
    /// flag is no longer consulted: the snapshot is saved whole.
    pub fn run_snapshot_cancellable(
        &mut self,
        raw_root: &Path,
        on_progress: &mut dyn FnMut(u64),
        cancel: &AtomicBool,
    ) -> Result<SnapshotOutcome> {
        self.run_with(raw_root, cancel, None, |options, _| {
            scanner::scan_cancellable(options, on_progress, cancel)
        })
    }

    /// Like [`SnapshotService::run_snapshot_cancellable`], but builds the
    /// snapshot from `index`, a volume index read earlier (the desktop app's
    /// elevated helper reads them). Fails with
    /// [`DiskDriftError::RootUnavailable`] when the root is not on that
    /// volume or not in the index (say, created after it was read); an
    /// ordinary snapshot still works then.
    pub fn run_snapshot_with_index(
        &mut self,
        raw_root: &Path,
        index: &VolumeIndex,
        cancel: &AtomicBool,
    ) -> Result<SnapshotOutcome> {
        self.run_with(raw_root, cancel, None, |options, _| {
            scanner::scan_with_index(options, index, Some(cancel))
        })
    }

    /// Consume the volatile, committed summary at most once.
    pub fn take_direct(&mut self) -> Option<crate::index::DirectFiles> {
        self.direct.take()
    }

    /// Original generation when an exact copy was committed without a rescan.
    pub fn unchanged_from(&self) -> Option<i64> {
        self.unchanged_from
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
    /// Where an incremental snapshot of `raw_root` can take up from. `None`
    /// when there is nothing to take up, or a full read is due.
    pub fn journal_baseline(
        &self,
        raw_root: &Path,
    ) -> Result<Option<crate::scanner::journal::Baseline>> {
        let root = self.root_as_stored(Self::resolve_root(raw_root)?)?;
        let base = self
            .storage
            .baseline(&root.to_string_lossy(), &self.data_dir.to_string_lossy())?;
        let now = chrono::Utc::now().timestamp_millis();
        Ok(base.filter(|b| (0..FULL_READ_EVERY_MS).contains(&(now - b.full_at_ms))))
    }

    pub fn run_journal(
        &mut self,
        root: &Path,
        batch: &crate::scanner::journal::Batch,
        index: Option<&VolumeIndex>,
        cancel: &AtomicBool,
    ) -> Result<SnapshotOutcome> {
        if index.is_none() {
            self.direct = None;
            self.unchanged_from = None;
            if let Some(outcome) = self.try_unchanged(root, batch, cancel)? {
                return Ok(outcome);
            }
        }
        self.run_with(root, cancel, Some(batch), |opts, store| {
            if let Some(idx) = index {
                if idx.volume() != batch.volume {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                scanner::scan_with_index(opts, idx, Some(cancel))
            } else {
                super::incremental::apply(store, opts, batch, cancel)
            }
        })
    }

    fn try_unchanged(
        &mut self,
        raw: &Path,
        batch: &scanner::journal::Batch,
        cancel: &AtomicBool,
    ) -> Result<Option<SnapshotOutcome>> {
        let started = std::time::Instant::now();
        let root = self.root_as_stored(Self::resolve_root(raw)?)?;
        self.check_root_not_in_data_dir(&root)?;
        let Some(base) = self
            .storage
            .baseline(&root.to_string_lossy(), &self.data_dir.to_string_lossy())?
        else {
            return Ok(None);
        };
        if batch.volume != base.volume
            || batch.journal != base.journal
            || batch.start != base.cursor
            || batch.next < base.cursor
            || scanner::journal::reference(&root).ok() != Some(base.root_ref)
            || scanner::volume_of(&root).ok().as_ref() != Some(&base.volume)
        {
            return Ok(None);
        }
        let Some(old) = self.storage.get_snapshot(base.snapshot)? else {
            return Ok(None);
        };
        {
            let mut known = self.storage.connection().prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM journal_dirs
                 WHERE snapshot_id=?1 AND reference IN (?2,?3))",
            )?;
            for e in &batch.changes {
                if cancel.load(Ordering::Relaxed) {
                    return Err(DiskDriftError::Cancelled);
                }
                if e.reason & 0x10000 != 0
                    || known.query_row((base.snapshot, e.file as i64, e.parent as i64), |r| {
                        r.get::<_, bool>(0)
                    })?
                {
                    return Ok(None);
                }
            }
        }
        // No record does not mean no change while a program holds a file open.
        if !self.storage.open_files(base.snapshot)?.is_empty() {
            return Ok(None);
        }
        let files = super::incremental::recorded_files(
            &self.storage,
            base.snapshot,
            &root.to_string_lossy(),
        )?;
        if !super::incremental::resized(&files, cancel).is_ok_and(|dirs| dirs.is_empty()) {
            return Ok(None);
        }
        let volume = crate::volume::space_of(&root);
        if cancel.load(Ordering::SeqCst) {
            return Err(DiskDriftError::Cancelled);
        }
        let created_at_ms = chrono::Utc::now().timestamp_millis();
        let elapsed = started.elapsed();
        let Some(snapshot_id) = self.storage.copy_unchanged(
            &base,
            batch,
            created_at_ms,
            elapsed.as_millis() as i64,
            volume,
        )?
        else {
            return Ok(None);
        };
        self.unchanged_from = Some(base.snapshot);
        Ok(Some(SnapshotOutcome {
            snapshot_id,
            created_at_ms,
            root_path: root,
            total_size: old.total_size_u64(),
            file_count: old.file_count_u64(),
            dir_count: old.dir_count_u64(),
            skipped_count: 0,
            elapsed,
            warnings: vec![],
            method: scanner::ScanMethod::Index,
        }))
    }

    fn run_with(
        &mut self,
        raw_root: &Path,
        cancel: &AtomicBool,
        batch: Option<&crate::scanner::journal::Batch>,
        scan: impl FnOnce(&ScanOptions, &Storage) -> std::io::Result<ScanResult>,
    ) -> Result<SnapshotOutcome> {
        self.direct = None;
        self.unchanged_from = None;
        let root = Self::resolve_root(raw_root)?;
        let root = self.root_as_stored(root)?;
        self.check_root_not_in_data_dir(&root)?;

        // If the data dir lies inside the scan root, exclude its subtree so a
        // scan never records its own (growing) database (`DESIGN.md` §13).
        let data_dir_abs = absolutize(&self.data_dir);
        let exclude = if is_under(&data_dir_abs, &root) {
            Some(data_dir_abs)
        } else {
            None
        };

        let options = ScanOptions {
            root: root.clone(),
            exclude,
            max_depth: None,
            method: scanner::ScanMethodChoice::Auto,
        };
        let result = match scan(&options, &self.storage) {
            Ok(result) => result,
            Err(_) if cancel.load(Ordering::Relaxed) => return Err(DiskDriftError::Cancelled),
            Err(e) => {
                return Err(DiskDriftError::RootUnavailable {
                    path: root.clone(),
                    reason: e,
                })
            }
        };
        // Cancelled just as the scan finished: still nothing has been stored.
        if cancel.load(Ordering::Relaxed) {
            return Err(DiskDriftError::Cancelled);
        }

        let created_at_ms = chrono::Utc::now().timestamp_millis();
        let snapshot_id = self.store(&result, &root, created_at_ms, batch)?;

        self.direct = Some(result.direct);
        Ok(SnapshotOutcome {
            snapshot_id,
            created_at_ms,
            root_path: root,
            total_size: result.summary.total_size,
            file_count: result.summary.file_count,
            dir_count: result.summary.dir_count,
            skipped_count: result.summary.skipped_count,
            elapsed: result.summary.elapsed,
            warnings: result.warnings,
            method: result.method,
        })
    }

    /// Reject scanning a root that lives inside the DiskDrift data directory.
    fn check_root_not_in_data_dir(&self, root: &Path) -> Result<()> {
        let data_dir_abs = absolutize(&self.data_dir);
        if is_under(root, &data_dir_abs) {
            return Err(DiskDriftError::RootInsideDataDir(root.to_path_buf()));
        }
        Ok(())
    }

    /// Persist a scan result (path lossy-UTF8 keys, sizes saturated to i64).
    fn store(
        &mut self,
        result: &ScanResult,
        root: &Path,
        created_at_ms: i64,
        batch: Option<&crate::scanner::journal::Batch>,
    ) -> Result<i64> {
        let entries = result
            .entries
            .iter()
            .map(|e| EntryToWrite {
                path: e.path.to_string_lossy().into_owned(),
                size: e.agg.total_size,
                file_count: e.agg.file_count,
                dir_count: e.agg.dir_count,
            })
            .collect::<Vec<_>>();

        let input = NewSnapshot {
            created_at_ms,
            root_path: root.to_string_lossy().into_owned(),
            total_size: result.summary.total_size,
            file_count: result.summary.file_count,
            dir_count: result.summary.dir_count,
            scan_duration_ms: result.summary.elapsed.as_millis() as u64,
            skipped_count: result.summary.skipped_count,
            entries,
        };
        let extras = SnapshotExtras {
            volume: crate::volume::space_of(root),
            large_files: result
                .largest_files
                .iter()
                .map(|f| LargeFileToWrite {
                    dir: f.dir.to_string_lossy().into_owned(),
                    name: f.name.clone(),
                    size: f.size,
                    modified_at_ms: f.modified_at_ms,
                })
                .collect(),
            scan_method: Some(result.method.as_str().to_string()),
        };
        let policy = self.data_dir.to_string_lossy();
        let batch = batch.filter(|b| {
            result.summary.skipped_count == 0
                && !result.identities.is_empty()
                && scanner::volume_of(root).is_ok_and(|volume| volume == b.volume)
        });
        let kept = match batch {
            Some(b) => self.still_open(&input.root_path, b, &result.identities, created_at_ms)?,
            None => None,
        };
        let checkpoint = batch
            .zip(kept.as_ref())
            .map(|(batch, (open, full_at_ms))| Checkpoint {
                batch,
                identities: &result.identities,
                policy: &policy,
                open,
                full_at_ms: *full_at_ms,
            });
        self.storage
            .save_checkpoint(&input, &extras, checkpoint.as_ref())
    }

    /// The files in the root that programs hold open after `batch`, and when
    /// the volume index was last read in full. `None` when the batch does not
    /// take up where the last checkpoint ended: nothing can build on it.
    pub(super) fn still_open(
        &self,
        root: &str,
        batch: &Batch,
        identities: &[u64],
        now_ms: i64,
    ) -> Result<Option<(Vec<OpenFile>, i64)>> {
        let base = self
            .storage
            .baseline(root, &self.data_dir.to_string_lossy())?
            .filter(|b| b.volume == batch.volume && b.journal == batch.journal);
        let mut open: HashMap<u64, OpenFile> = HashMap::new();
        if let Some(base) = &base {
            let known = self.storage.open_files(base.snapshot)?;
            open.extend(known.into_iter().map(|f| (f.file, f)));
        }
        let full_at_ms = match (&batch.open, base) {
            (Some(found), _) => {
                scanner::journal::take_over(&mut open, found);
                now_ms
            }
            (None, Some(base)) if base.cursor == batch.start => {
                scanner::journal::follow(&mut open, &batch.changes);
                base.full_at_ms
            }
            _ => return Ok(None),
        };
        if !open.is_empty() {
            // A day's margin: the clock may have been set since.
            let oldest = scanner::journal::booted_ms(now_ms) - 24 * 60 * 60 * 1000;
            let inside: HashSet<u64> = identities.iter().copied().collect();
            open.retain(|_, f| f.time_ms >= oldest && inside.contains(&f.parent));
        }
        Ok(Some((open.into_values().collect(), full_at_ms)))
    }

    /// Build a status report without materializing storage (no DB → not
    /// initialized yet, not an error).
    pub fn status(data_dir: PathBuf) -> Result<StatusReport> {
        let db_path = config::db_path(&data_dir);
        let Some(storage) = Storage::open_if_exists(&data_dir)? else {
            return Ok(StatusReport {
                initialized: false,
                data_dir,
                db_path,
                db_size: 0,
                snapshot_count: 0,
                earliest: None,
                latest: None,
            });
        };
        Ok(StatusReport {
            initialized: true,
            data_dir,
            db_size: storage.database_size(),
            db_path: storage.database_path(),
            snapshot_count: storage.count_snapshots()?,
            earliest: storage.earliest_snapshot()?,
            latest: storage.latest_snapshot()?,
        })
    }
}

/// Make a path absolute using the process cwd and normalize its spelling to
/// the same stored-canonical form the scan root uses (Windows 8.3 short names
/// resolve to long names; macOS `/var` resolves to `/private/var`). This keeps
/// the data-dir self-exclusion and the reverse "root inside data dir"
/// rejection consistent when the data dir was supplied through an alias
/// spelling while the scan root is canonicalized. When nothing exists to
/// canonicalize, falls back to the plain absolute spelling (unchanged).
fn absolutize(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let abs = normalize_abs(abs);
    canonicalize_scope_path(&abs).unwrap_or(abs)
}
