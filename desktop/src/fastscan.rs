//! Fast scans: snapshots built from the NTFS volume index, read by a small
//! helper that runs with administrator rights.
//!
//! Reading a volume needs administrator rights; the app runs without them.
//! Asking Windows each time would rule out automatic snapshots, so the user
//! approves once, and an elevated setup then:
//!
//! - copies this program to a folder only administrators can change
//!   (`Program Files\DiskDrift Fast Scan`), so no other program can swap
//!   what will run elevated (the app itself lives in the user's folders);
//! - makes an `index` folder there in which the user may read and delete
//!   files but not create any, so nothing can be planted for the helper to
//!   write through;
//! - registers a task with no trigger that runs that copy with the highest
//!   rights the user has, and lets the user's account run it but not change
//!   it.
//!
//! Empty request filenames specify fixed drive letters, a nonce and
//! optional numeric USN checkpoints. Since protocol 3 it can return a bounded list
//! of changes without names instead of the full drive index. The helper
//! writes only in its protected index folder. The app,
//! with ordinary rights, builds its snapshots from those files and deletes
//! them. Nothing elevated reads a path from the environment: folders come
//! from the system's known folders.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use diskdrift::error::{DiskDriftError, Result as LibResult};
use diskdrift::scanner::VolumeIndex;
use diskdrift::snapshot::service::{SnapshotOutcome, SnapshotService};
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::lang::tr;
use crate::scheduler::{xml_escape, DATA_DIR_ARGUMENT};
use crate::settings;

/// Run by the app, elevated: copy the helper, make its folder, register the task.
pub const SETUP_ARGUMENT: &str = "--fast-scan-setup";
/// Run elevated (by the uninstaller): remove the task and the helper's folder.
pub const REMOVE_ARGUMENT: &str = "--fast-scan-remove";
/// What the task runs: read the requested drives.
pub const HELPER_ARGUMENT: &str = "--fast-scan-helper";

/// Names in Task Scheduler and under Program Files. A development build uses
/// its own, so it never touches an installed DiskDrift's.
const INSTALLED_NAME: &str = "DiskDrift Fast Scan";
const DEVELOPMENT_NAME: &str = "DiskDrift Fast Scan (development build)";
const HELPER_FILE: &str = "diskdrift-fast-scan.exe";
const VERSION_FILE: &str = "version.txt";

/// What the installed helper speaks: the request and answer files it
/// reads and writes. Raised only when that changes, so updating the app
/// does not ask for administrator rights again each time.
const HELPER_PROTOCOL: &str = "protocol 4";
use diskdrift::scanner::journal;
#[derive(Default)]
pub struct Batch {
    indexes: HashMap<char, VolumeIndex>,
    changes: HashMap<char, journal::Batch>,
}
type Hints = HashMap<char, (u64, i64)>;

#[cfg(any(windows, test))]
fn hints<'a>(names: impl Iterator<Item = &'a str>, nonce: &str) -> Hints {
    let mut out = Hints::new();
    let prefix = format!("since-{nonce}-");
    for name in names {
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let mut parts = rest.split('-');
        if let (Some(letter), Some(id), Some(cursor), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        {
            if letter.len() != 1
                || !letter.as_bytes()[0].is_ascii_uppercase()
                || id.len() != 16
                || cursor.len() != 16
            {
                continue;
            }
            if let (Ok(j), Ok(c)) = (u64::from_str_radix(id, 16), i64::from_str_radix(cursor, 16)) {
                if c >= 0 {
                    out.insert(letter.as_bytes()[0] as char, (j, c));
                }
            }
        }
    }
    out
}

/// Protocol 1 (0.4.x and 0.5.x) only returns full indexes. Protocol 2
/// decoded the timestamp as the reason. Protocol 3 did not tell which files
/// are still open. All need an explicit upgrade.
fn speaks_our_protocol(version_file: &str) -> bool {
    version_file.trim() == HELPER_PROTOCOL
}
const TASK_FILE: &str = "task.xml";
const INDEX_DIR: &str = "index";
const REQUEST_DIR: &str = "fast-scan";

/// How long the app waits for the helper: big drives on spinning disks take
/// a while.
pub const WAIT_LIMIT: Duration = Duration::from_secs(300);
/// How long the helper may take to start: past this the task is taken not to
/// run at all, and the snapshot walks instead of waiting out [`WAIT_LIMIT`].
const START_LIMIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);

/// The task's name, and the helper folder's name under Program Files.
pub fn name() -> &'static str {
    if cfg!(debug_assertions) {
        DEVELOPMENT_NAME
    } else {
        INSTALLED_NAME
    }
}

/// The helper's folder, from Program Files as the system knows it.
pub fn helper_dir() -> io::Result<PathBuf> {
    Ok(imp::program_files()?.join(name()))
}

pub fn request_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(REQUEST_DIR)
}

/// The drive letter `path` starts with (`C:\…` or `\\?\C:\…`).
pub fn drive_letter(path: &Path) -> Option<char> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), Some(':')) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

/// What the request files' names ask for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Requests {
    pub letters: BTreeSet<char>,
    pub nonces: Vec<String>,
}

fn is_nonce(text: &str) -> bool {
    text.len() == 16
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Read requests from file names alone: `want-<letter>` and `run-<nonce>`
/// (16 lowercase hex digits). Anything else is ignored.
pub fn parse_requests(names: impl IntoIterator<Item = String>) -> Requests {
    let mut out = Requests::default();
    for name in names {
        if let Some(rest) = name.strip_prefix("want-") {
            let mut chars = rest.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if c.is_ascii_alphabetic() {
                    out.letters.insert(c.to_ascii_uppercase());
                }
            }
        } else if let Some(rest) = name.strip_prefix("run-") {
            if is_nonce(rest) {
                out.nonces.push(rest.to_string());
            }
        }
    }
    out.nonces.sort();
    out.nonces.dedup();
    out
}

/// The helper's note on one run: a line per drive, `C=ok` or `C=failed: …`.
pub fn done_text(results: &[(char, Result<(), String>)]) -> String {
    let mut text = String::new();
    for (letter, result) in results {
        match result {
            Ok(()) => text.push_str(&format!("{letter}=ok\n")),
            Err(why) => text.push_str(&format!(
                "{letter}=failed: {}\n",
                why.replace(['\r', '\n'], " ")
            )),
        }
    }
    text
}

/// The drives a note says were read.
pub fn read_ok(done: &str) -> BTreeSet<char> {
    done.lines()
        .filter_map(|line| {
            let (letter, result) = line.split_once('=')?;
            let mut chars = letter.chars();
            match (chars.next(), chars.next(), result) {
                (Some(c), None, "ok") if c.is_ascii_uppercase() => Some(c),
                _ => None,
            }
        })
        .collect()
}

/// The data directory the helper was set up with, from the task's
/// arguments: it looks for requests there, whatever data directory the app
/// uses now.
pub fn helper_data_dir(arguments: &str) -> Option<PathBuf> {
    let words = crate::scheduler::argument_words(arguments);
    let at = words.iter().position(|word| word == DATA_DIR_ARGUMENT)?;
    words.get(at + 1).map(PathBuf::from)
}

/// The task: no trigger, runs `helper` with the highest rights the user
/// has, and only the user's account may run it, which it may not change.
pub fn task_xml(helper: &Path, data_dir: &Path, user_sid: &str) -> String {
    let arguments = format!(
        "{HELPER_ARGUMENT} {DATA_DIR_ARGUMENT} \"{}\"",
        data_dir.to_string_lossy()
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>DiskDrift</Author>
    <Description>DiskDrift 快速扫描：DiskDrift 拍快照时读取 NTFS 磁盘索引，不显示窗口，不改动任何文件。卸载 DiskDrift 时一起删除。 DiskDrift fast scan: reads the NTFS volume index for DiskDrift's snapshots, with no window, changing no file. Removed with DiskDrift.</Description>
    <SecurityDescriptor>D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;{sid})</SecurityDescriptor>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT30M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        sid = xml_escape(user_sid),
        command = xml_escape(&helper.to_string_lossy()),
        arguments = xml_escape(&arguments),
    )
}

/// Whether fast scans can run, as far as the app can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    /// Never set up, or removed.
    Missing,
    Ready,
    /// Set up by another version of DiskDrift; still used, but setting it up
    /// again brings the helper up to date.
    Outdated,
}

pub fn setup_state() -> Setup {
    imp::setup_state()
}

/// How asking for the setup ended.
#[derive(Debug)]
pub enum SetupError {
    /// The user said no to Windows' prompt.
    Declined,
    Failed(String),
}

/// Run the setup elevated: Windows asks the user first. Blocks until done.
pub fn set_up(data_dir: &Path) -> Result<(), SetupError> {
    imp::set_up(data_dir)
}

/// The elevated setup itself (this process was started with
/// [`SETUP_ARGUMENT`]). Returns the exit code.
pub fn run_setup(data_dir: &Path) -> i32 {
    imp::run_setup(data_dir)
}

/// Remove the task and the helper's folder (elevated). Returns the exit code.
pub fn run_remove() -> i32 {
    imp::run_remove()
}

/// The helper (this process was started by the task). Returns the exit code.
pub fn run_helper(data_dir: &Path) -> i32 {
    imp::run_helper(data_dir)
}

fn request(data_dir: &Path, letters: &BTreeSet<char>, cancel: &AtomicBool, hints: &Hints) -> Batch {
    let mut batch = Batch::default();
    if let Ok(found) = imp::read_volumes(data_dir, letters, cancel, hints, &mut batch.changes) {
        batch.indexes = found.into_iter().collect();
    }
    batch
}

fn journal_hints(data_dir: &Path, roots: &[PathBuf], letters: &BTreeSet<char>) -> Hints {
    let Ok(Some(store)) = Storage::open_if_exists(data_dir) else {
        return Hints::new();
    };
    let service = SnapshotService::from_storage(store);
    let mut hints = Hints::new();
    for &letter in letters {
        let mut group = roots.iter().filter(|r| drive_letter(r) == Some(letter));
        if let (Some(root), None) = (group.next(), group.next()) {
            // The scan and its checkpoint must use the same stored spelling.
            if let Ok(Some(base)) = service.journal_baseline(root) {
                hints.insert(letter, (base.journal, base.cursor));
            }
        }
    }
    hints
}

/// Volume indexes for `roots` from the helper, when the user wants fast
/// scans and they are set up. Empty otherwise, or when anything goes wrong:
/// those roots are then walked.
pub fn indexes_for(data_dir: &Path, roots: &[PathBuf], cancel: &AtomicBool) -> Batch {
    if !settings::load(data_dir).fast_scan || cancel.load(Ordering::Relaxed) {
        return Batch::default();
    }
    let setup = setup_state();
    if setup == Setup::Missing {
        return Batch::default();
    }
    let letters: BTreeSet<_> = roots.iter().filter_map(|r| drive_letter(r)).collect();
    if letters.is_empty() {
        return Batch::default();
    }
    let hints = if setup == Setup::Ready {
        journal_hints(data_dir, roots, &letters)
    } else {
        Hints::new()
    };
    let batch = request(data_dir, &letters, cancel, &hints);
    for (&letter, index) in &batch.indexes {
        if roots
            .iter()
            .filter(|p| drive_letter(p) == Some(letter))
            .nth(1)
            .is_some()
        {
            index.prepare_batch();
        }
    }
    batch
}

/// Snapshot `root` from its volume's index when there is one; walk it when
/// there is none or the index does not serve (the root is on another volume,
/// or was made after the volume was read).
pub fn snapshot(
    service: &mut SnapshotService,
    root: &Path,
    indexes: &Batch,
    on_progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> LibResult<SnapshotOutcome> {
    if let Some(letter) = drive_letter(root) {
        if let Some(change) = indexes.changes.get(&letter) {
            let full = indexes.indexes.get(&letter);
            match service.run_journal(root, change, full, cancel) {
                Ok(outcome) => return Ok(outcome),
                Err(DiskDriftError::Cancelled) => return Err(DiskDriftError::Cancelled),
                Err(DiskDriftError::RootUnavailable { .. }) if full.is_none() => {
                    let retry = request(
                        service.data_dir(),
                        &BTreeSet::from([letter]),
                        cancel,
                        &Hints::new(),
                    );
                    if let Some(index) = retry.indexes.get(&letter) {
                        let result = match retry.changes.get(&letter) {
                            Some(mark) => service.run_journal(root, mark, Some(index), cancel),
                            None => service.run_snapshot_with_index(root, index, cancel),
                        };
                        if !matches!(result, Err(DiskDriftError::RootUnavailable { .. })) {
                            return result;
                        }
                    }
                }
                Err(DiskDriftError::RootUnavailable { .. }) => {}
                Err(e) => return Err(e),
            }
        }
    }
    if let Some(index) = drive_letter(root).and_then(|letter| indexes.indexes.get(&letter)) {
        match service.run_snapshot_with_index(root, index, cancel) {
            Ok(outcome) => return Ok(outcome),
            Err(DiskDriftError::Cancelled) => return Err(DiskDriftError::Cancelled),
            Err(_) => {}
        }
    }
    service.run_snapshot_cancellable(root, on_progress, cancel)
}

/// What the settings page shows about fast scans.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FastScanState {
    /// Windows: fast scans exist at all.
    pub supported: bool,
    /// The user's switch.
    pub enabled: bool,
    /// "missing", "ready" or "outdated" (see [`Setup`]).
    pub setup: &'static str,
    /// The user put the offer off ("以后再说").
    pub declined: bool,
    pub last: Option<LastFastScan>,
    /// Tracked roots fast scans cannot read: not on a fixed NTFS drive.
    pub other_roots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LastFastScan {
    /// RFC3339 UTC.
    pub at: String,
    pub root: String,
    pub seconds: f64,
}

pub fn state(data_dir: &Path) -> FastScanState {
    let settings = settings::load(data_dir);
    let snapshots = Storage::open_if_exists(data_dir)
        .ok()
        .flatten()
        .and_then(|storage| storage.list_snapshots().ok())
        .unwrap_or_default();
    let last = snapshots
        .iter()
        .rev()
        .find(|s| s.scan_method == "index")
        .map(|s| LastFastScan {
            at: crate::overview::rfc3339_utc(s.created_at_ms),
            root: s.root_path.clone(),
            seconds: s.scan_duration_ms as f64 / 1000.0,
        });
    let ntfs: BTreeSet<char> = diskdrift::volume::list()
        .into_iter()
        .filter(|v| {
            v.kind == diskdrift::volume::VolumeKind::Fixed
                && v.file_system.as_deref() == Some("NTFS")
        })
        .filter_map(|v| drive_letter(&v.root))
        .collect();
    let mut other_roots: Vec<String> = snapshots
        .iter()
        .map(|s| s.root_path.clone())
        .filter(|root| !drive_letter(Path::new(root)).is_some_and(|l| ntfs.contains(&l)))
        .collect();
    other_roots.sort();
    other_roots.dedup();
    FastScanState {
        supported: cfg!(windows),
        enabled: settings.fast_scan,
        setup: match setup_state() {
            Setup::Missing => "missing",
            Setup::Ready => "ready",
            Setup::Outdated => "outdated",
        },
        declined: settings.fast_scan_declined,
        last,
        other_roots,
    }
}

fn wait_for(path: &Path, cancel: &AtomicBool, limit: Duration) -> io::Result<()> {
    let started = Instant::now();
    loop {
        if path.is_file() {
            return Ok(());
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if started.elapsed() > limit {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the fast-scan helper did not finish in time",
            ));
        }
        std::thread::sleep(POLL);
    }
}

/// How long a run's leftovers may stay before any later request clears
/// them: well past the longest wait for a run.
const STALE: Duration = Duration::from_secs(15 * 60);

/// A request the app gave up on (cancelled, timed out) still runs: once the
/// helper's note for it appears, remove the volume indexes that run wrote
/// and its markers, so no index of the whole volume stays on the disk. An
/// index written after the note belongs to a later run and stays. Runs in
/// the background; the handle is for tests.
fn clean_up_late(index: PathBuf, nonce: String, letters: Vec<char>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let done = index.join(format!("done-{nonce}"));
        let never = AtomicBool::new(false);
        if wait_for(&done, &never, WAIT_LIMIT + START_LIMIT).is_ok() {
            let noted = fs::metadata(&done).and_then(|m| m.modified()).ok();
            for letter in &letters {
                let file = index.join(format!("{letter}.ddix"));
                let written = fs::metadata(&file).and_then(|m| m.modified()).ok();
                if let (Some(written), Some(noted)) = (written, noted) {
                    if written <= noted {
                        let _ = fs::remove_file(&file);
                    }
                }
            }
        }
        // Without a note the indexes are left to `sweep_stale`.
        for name in [
            format!("started-{nonce}"),
            format!("done-{nonce}"),
            format!("done-{nonce}.partial"),
        ] {
            let _ = fs::remove_file(index.join(name));
        }
    })
}

/// Leftovers of runs no one waits for any more (the app quit while one ran):
/// indexes and markers older than [`STALE`].
fn sweep_stale(index: &Path) {
    let Ok(entries) = fs::read_dir(index) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours =
            name.ends_with(".ddix") || name.starts_with("started-") || name.starts_with("done-");
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > STALE);
        if ours && old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "fast scans need Windows")
    }

    pub fn program_files() -> io::Result<PathBuf> {
        Err(unsupported())
    }
    pub fn setup_state() -> Setup {
        Setup::Missing
    }
    pub fn set_up(_: &Path) -> Result<(), SetupError> {
        Err(SetupError::Failed(unsupported().to_string()))
    }
    pub fn run_setup(_: &Path) -> i32 {
        1
    }
    pub fn run_remove() -> i32 {
        1
    }
    pub fn run_helper(_: &Path) -> i32 {
        1
    }
    pub fn read_volumes(
        _: &Path,
        _: &BTreeSet<char>,
        _: &AtomicBool,
        _: &Hints,
        _: &mut HashMap<char, journal::Batch>,
    ) -> io::Result<Vec<(char, VolumeIndex)>> {
        Err(unsupported())
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::{c_void, OsStr, OsString};
    use std::fs;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Output};

    use super::*;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const FOLDERID_PROGRAM_FILES: Guid = Guid {
        data1: 0x905e_63b6,
        data2: 0xc1bf,
        data3: 0x494e,
        data4: [0xb2, 0x9c, 0x65, 0xb7, 0x32, 0xd3, 0xd2, 0x1a],
    };

    #[repr(C)]
    struct ShellExecuteInfo {
        size: u32,
        mask: u32,
        window: *mut c_void,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
        instance: *mut c_void,
        id_list: *mut c_void,
        class: *const u16,
        class_key: *mut c_void,
        hot_key: u32,
        icon_or_monitor: *mut c_void,
        process: *mut c_void,
    }

    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SEE_MASK_NOASYNC: u32 = 0x0000_0100;
    const SEE_MASK_FLAG_NO_UI: u32 = 0x0000_0400;
    const SW_HIDE: i32 = 0;
    const INFINITE: u32 = u32::MAX;
    const ERROR_CANCELLED: i32 = 1223;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER: u32 = 1;

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
        fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(memory: *mut c_void);
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            class: u32,
            info: *mut c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    /// A NUL-terminated UTF-16 string the system handed over.
    ///
    /// SAFETY: `text` must point at a NUL-terminated UTF-16 string.
    unsafe fn from_wide_ptr(text: *const u16) -> OsString {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        OsString::from_wide(std::slice::from_raw_parts(text, len))
    }

    pub fn program_files() -> io::Result<PathBuf> {
        let mut path: *mut u16 = std::ptr::null_mut();
        // SAFETY: valid GUID; the system allocates `path`, freed below.
        let hr = unsafe {
            SHGetKnownFolderPath(&FOLDERID_PROGRAM_FILES, 0, std::ptr::null_mut(), &mut path)
        };
        if hr < 0 || path.is_null() {
            if !path.is_null() {
                // SAFETY: allocated by SHGetKnownFolderPath.
                unsafe { CoTaskMemFree(path.cast()) };
            }
            return Err(io::Error::other(format!(
                "Program Files could not be located ({hr:#x})"
            )));
        }
        // SAFETY: a NUL-terminated string from the system, freed once.
        let found = unsafe {
            let text = from_wide_ptr(path);
            CoTaskMemFree(path.cast());
            text
        };
        Ok(PathBuf::from(found))
    }

    fn system_dir() -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 520];
        // SAFETY: the size passed is the buffer's.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 || len as usize >= buffer.len() {
            return Err(io::Error::last_os_error());
        }
        Ok(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    }

    /// A program from System32, never from PATH or the environment.
    fn system_tool(name: &str, arguments: &[&OsStr]) -> io::Result<Output> {
        Command::new(system_dir()?.join(name))
            .args(arguments)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    }

    fn checked(output: Output, what: &str) -> io::Result<()> {
        if output.status.success() {
            return Ok(());
        }
        let detail = crate::scheduler::decode_output(&output.stderr);
        let detail = if detail.trim().is_empty() {
            crate::scheduler::decode_output(&output.stdout)
        } else {
            detail
        };
        Err(io::Error::other(format!("{what}: {}", detail.trim())))
    }

    fn current_user_sid() -> io::Result<String> {
        let mut token: *mut c_void = std::ptr::null_mut();
        // SAFETY: pseudo-handle of this process; `token` closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Aligned for the TOKEN_USER the call writes at its start.
        let mut buffer = vec![0u64; 64];
        let mut returned = 0u32;
        // SAFETY: the length passed is the buffer's size in bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TOKEN_USER,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut returned,
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: opened above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(error);
        }
        // TOKEN_USER starts with the user's SID pointer.
        let sid = buffer[0] as usize as *mut c_void;
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `sid` points into `buffer`, alive here; `text` freed below.
        if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated string from the system, freed once.
        let sid = unsafe {
            let value = from_wide_ptr(text);
            LocalFree(text.cast());
            value
        };
        Ok(sid.to_string_lossy().into_owned())
    }

    /// Start `program` with administrator rights (Windows asks the user) and
    /// wait for its exit code.
    fn run_elevated(program: &Path, parameters: &str) -> io::Result<u32> {
        let verb = wide(OsStr::new("runas"));
        let file = wide(program.as_os_str());
        let parameters = wide(OsStr::new(parameters));
        let mut info = ShellExecuteInfo {
            size: std::mem::size_of::<ShellExecuteInfo>() as u32,
            mask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            window: std::ptr::null_mut(),
            verb: verb.as_ptr(),
            file: file.as_ptr(),
            parameters: parameters.as_ptr(),
            directory: std::ptr::null(),
            show: SW_HIDE,
            instance: std::ptr::null_mut(),
            id_list: std::ptr::null_mut(),
            class: std::ptr::null(),
            class_key: std::ptr::null_mut(),
            hot_key: 0,
            icon_or_monitor: std::ptr::null_mut(),
            process: std::ptr::null_mut(),
        };
        // SAFETY: every pointer refers to a NUL-terminated buffer that lives
        // until the call returns; the struct's size is set.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.process.is_null() {
            return Err(io::Error::other("the elevated process did not start"));
        }
        let mut code = 0u32;
        // SAFETY: a process handle we own, closed once.
        unsafe {
            WaitForSingleObject(info.process, INFINITE);
            GetExitCodeProcess(info.process, &mut code);
            CloseHandle(info.process);
        }
        Ok(code)
    }

    fn task_command() -> Option<String> {
        task_action().map(|(command, _)| command)
    }

    /// The task's command and arguments, as registered.
    fn task_action() -> Option<(String, String)> {
        let output = system_tool(
            "schtasks.exe",
            &[
                OsStr::new("/Query"),
                OsStr::new("/TN"),
                OsStr::new(name()),
                OsStr::new("/XML"),
            ],
        )
        .ok()?;
        if !output.status.success() {
            return None;
        }
        let xml = crate::scheduler::decode_output(&output.stdout);
        let field =
            |name| crate::scheduler::element(&xml, name).map(crate::scheduler::xml_unescape);
        Some((field("Command")?, field("Arguments").unwrap_or_default()))
    }

    pub fn setup_state() -> Setup {
        let Ok(dir) = helper_dir() else {
            return Setup::Missing;
        };
        let helper = dir.join(HELPER_FILE);
        let task_runs_helper = task_command().is_some_and(|command| {
            command
                .trim_matches('"')
                .eq_ignore_ascii_case(&helper.to_string_lossy())
        });
        if !helper.is_file() || !dir.join(INDEX_DIR).is_dir() || !task_runs_helper {
            return Setup::Missing;
        }
        match fs::read_to_string(dir.join(VERSION_FILE)) {
            Ok(version) if speaks_our_protocol(&version) => Setup::Ready,
            _ => Setup::Outdated,
        }
    }

    /// Exit codes of the elevated setup and removal.
    const FAILED_USER: i32 = 20;
    const FAILED_COPY: i32 = 21;
    const FAILED_FOLDER: i32 = 22;
    const FAILED_TASK: i32 = 23;

    pub fn set_up(data_dir: &Path) -> Result<(), SetupError> {
        let program = std::env::current_exe().map_err(|e| SetupError::Failed(e.to_string()))?;
        let parameters = format!(
            "{SETUP_ARGUMENT} {DATA_DIR_ARGUMENT} \"{}\"",
            data_dir.to_string_lossy()
        );
        match run_elevated(&program, &parameters) {
            Ok(0) => Ok(()),
            Ok(code) => Err(SetupError::Failed(match code as i32 {
                FAILED_USER => {
                    tr!("读不出当前账户", "could not read the current account").to_string()
                }
                FAILED_COPY => tr!(
                    "复制快速扫描组件失败",
                    "could not copy the fast-scan component"
                )
                .to_string(),
                FAILED_FOLDER => tr!(
                    "建不了快速扫描组件的文件夹",
                    "could not create the fast-scan component's folder"
                )
                .to_string(),
                FAILED_TASK => {
                    tr!("注册计划任务失败", "could not register the scheduled task").to_string()
                }
                other => tr!(
                    format!("设置程序出错（{other}）"),
                    format!("the setup program failed ({other})")
                ),
            })),
            Err(e) if e.raw_os_error() == Some(ERROR_CANCELLED) => Err(SetupError::Declined),
            Err(e) => Err(SetupError::Failed(e.to_string())),
        }
    }

    pub fn run_setup(data_dir: &Path) -> i32 {
        let Ok(sid) = current_user_sid() else {
            return FAILED_USER;
        };
        let Ok(dir) = helper_dir() else {
            return FAILED_FOLDER;
        };
        let helper = dir.join(HELPER_FILE);
        let copied = fs::create_dir_all(&dir)
            .and_then(|()| std::env::current_exe())
            .and_then(|program| fs::copy(program, &helper))
            .and_then(|_| fs::write(dir.join(VERSION_FILE), HELPER_PROTOCOL));
        if copied.is_err() {
            return FAILED_COPY;
        }

        // The user may read and delete what the helper writes here, but not
        // create anything, nor delete or replace the folder itself.
        let index = dir.join(INDEX_DIR);
        let user_files = format!("*{sid}:(OI)(IO)(RX,D)");
        let user_folder = format!("*{sid}:(RX)");
        let folder = fs::create_dir_all(&index).and_then(|()| {
            system_tool(
                "icacls.exe",
                &[
                    index.as_os_str(),
                    OsStr::new("/inheritance:r"),
                    OsStr::new("/grant"),
                    OsStr::new("*S-1-5-18:(OI)(CI)F"),
                    OsStr::new("/grant"),
                    OsStr::new("*S-1-5-32-544:(OI)(CI)F"),
                    OsStr::new("/grant"),
                    OsStr::new(&user_folder),
                    OsStr::new("/grant"),
                    OsStr::new(&user_files),
                ],
            )
            .and_then(|output| checked(output, "icacls"))
        });
        if folder.is_err() {
            return FAILED_FOLDER;
        }

        // The definition is written where only administrators can write, so
        // nothing can swap it before schtasks reads it.
        let file = dir.join(TASK_FILE);
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(
            task_xml(&helper, data_dir, &sid)
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let registered = fs::write(&file, bytes).and_then(|()| {
            system_tool(
                "schtasks.exe",
                &[
                    OsStr::new("/Create"),
                    OsStr::new("/TN"),
                    OsStr::new(name()),
                    OsStr::new("/XML"),
                    file.as_os_str(),
                    OsStr::new("/F"),
                ],
            )
            .and_then(|output| checked(output, "schtasks"))
        });
        let _ = fs::remove_file(&file);
        if registered.is_err() {
            return FAILED_TASK;
        }
        0
    }

    pub fn run_remove() -> i32 {
        let task = system_tool(
            "schtasks.exe",
            &[
                OsStr::new("/Delete"),
                OsStr::new("/TN"),
                OsStr::new(name()),
                OsStr::new("/F"),
            ],
        );
        let removed_task =
            task.is_ok_and(|output| output.status.success()) || task_command().is_none();
        let removed_files = match helper_dir() {
            Ok(dir) if dir.exists() => fs::remove_dir_all(&dir).is_ok(),
            Ok(_) => true,
            Err(_) => false,
        };
        if removed_task && removed_files {
            0
        } else {
            1
        }
    }

    pub fn run_helper(data_dir: &Path) -> i32 {
        let Ok(dir) = helper_dir() else {
            return 1;
        };
        let index = dir.join(INDEX_DIR);
        if !index.is_dir() {
            return 1;
        }
        // Only the names are read: the folder belongs to the user.
        let names = fs::read_dir(request_dir(data_dir))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let requests = parse_requests(names.iter().cloned());
        let since = if let [nonce] = requests.nonces.as_slice() {
            hints(names.iter().map(String::as_str), nonce)
        } else {
            Hints::new()
        };
        let mut journals = String::new();
        for nonce in &requests.nonces {
            let _ = fs::write(index.join(format!("started-{nonce}")), b"");
        }
        let fixed: BTreeSet<char> = diskdrift::volume::list()
            .into_iter()
            .filter(|v| v.kind == diskdrift::volume::VolumeKind::Fixed)
            .filter_map(|v| drive_letter(&v.root))
            .collect();

        let mut results = Vec::new();
        for letter in requests.letters {
            let result = if !fixed.contains(&letter) {
                Err(tr!("不是本机的固定磁盘", "not a fixed drive of this computer").to_string())
            } else {
                let root = PathBuf::from(format!("{letter}:\\"));
                let delta = since
                    .get(&letter)
                    .and_then(|&h| journal::read(&root, Some(h)).ok());
                let incremental = delta.is_some();
                if let Some(batch) = delta.or_else(|| journal::read(&root, None).ok()) {
                    if let Ok(json) = serde_json::to_string(&batch) {
                        journals.push_str(&format!("journal-v4-{letter}={json}\n"));
                        if incremental {
                            results.push((letter, Ok(())));
                            continue;
                        }
                    }
                }
                VolumeIndex::read_volume(&root)
                    .and_then(|volume| volume.save(&index.join(format!("{letter}.ddix"))))
                    .map_err(|e| e.to_string())
            };
            results.push((letter, result));
        }
        let note = done_text(&results) + &journals;
        // Whole or not at all: the app reads a note as soon as it appears.
        for nonce in &requests.nonces {
            let partial = index.join(format!("done-{nonce}.partial"));
            if fs::write(&partial, &note).is_ok() {
                let _ = fs::rename(&partial, index.join(format!("done-{nonce}")));
            }
        }
        0
    }

    fn remove_requests(requests: &Path) {
        if let Ok(entries) = fs::read_dir(requests) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("want-")
                    || name.starts_with("run-")
                    || name.starts_with("since-")
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    pub fn read_volumes(
        data_dir: &Path,
        letters: &BTreeSet<char>,
        cancel: &AtomicBool,
        since: &Hints,
        changes: &mut HashMap<char, journal::Batch>,
    ) -> io::Result<Vec<(char, VolumeIndex)>> {
        let index = helper_dir()?.join(INDEX_DIR);
        sweep_stale(&index);
        // Where the helper looks: the data directory it was set up with.
        let requests = task_action()
            .and_then(|(_, arguments)| helper_data_dir(&arguments))
            .map(|dir| request_dir(&dir))
            .unwrap_or_else(|| request_dir(data_dir));
        fs::create_dir_all(&requests)?;
        remove_requests(&requests);
        let nonce = format!(
            "{:016x}",
            (chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64)
                ^ (u64::from(std::process::id()) << 40)
        );
        for letter in letters {
            let _ = fs::remove_file(index.join(format!("{letter}.ddix")));
            if let Some((id, from)) = since.get(letter) {
                fs::write(
                    requests.join(format!("since-{nonce}-{letter}-{id:016x}-{from:016x}")),
                    b"",
                )?;
            }
            fs::write(requests.join(format!("want-{letter}")), b"")?;
        }
        let started = index.join(format!("started-{nonce}"));
        let done = index.join(format!("done-{nonce}"));
        fs::write(requests.join(format!("run-{nonce}")), b"")?;

        let waited = system_tool(
            "schtasks.exe",
            &[OsStr::new("/Run"), OsStr::new("/TN"), OsStr::new(name())],
        )
        .and_then(|output| checked(output, "schtasks /Run"))
        .and_then(|()| wait_for(&started, cancel, START_LIMIT))
        .and_then(|()| wait_for(&done, cancel, WAIT_LIMIT));
        remove_requests(&requests);
        if let Err(e) = waited {
            // The helper may still be running for this request.
            clean_up_late(index, nonce, letters.iter().copied().collect());
            return Err(e);
        }
        let note = fs::read_to_string(&done).unwrap_or_default();
        let _ = fs::remove_file(&started);
        let _ = fs::remove_file(&done);
        let mut out = Vec::new();
        for letter in read_ok(&note) {
            if !letters.contains(&letter) {
                continue;
            }
            let file = index.join(format!("{letter}.ddix"));
            let prefix = format!("journal-v4-{letter}=");
            if let Some(batch) = note
                .lines()
                .find_map(|s| s.strip_prefix(&prefix))
                .and_then(|json| serde_json::from_str::<journal::Batch>(json).ok())
            {
                changes.insert(letter, batch);
            }
            let loaded = VolumeIndex::load(&file);
            let _ = fs::remove_file(&file);
            if let Ok(volume) = loaded {
                out.push((letter, volume));
            }
        }
        Ok(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_shell_execute_struct_has_the_size_windows_expects() {
            let expected = if cfg!(target_pointer_width = "64") {
                112
            } else {
                60
            };
            assert_eq!(std::mem::size_of::<ShellExecuteInfo>(), expected);
        }

        #[test]
        fn program_files_and_the_user_come_from_the_system() {
            let dir = program_files().unwrap();
            assert!(dir.is_absolute() && dir.is_dir(), "{}", dir.display());
            assert!(system_dir().unwrap().join("schtasks.exe").is_file());
            let sid = current_user_sid().unwrap();
            assert!(sid.starts_with("S-1-5-"), "{sid}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_come_from_names_only() {
        let names = [
            "want-c",
            "want-D",
            "want-CD",
            "want-1",
            "run-0123456789abcdef",
            "run-0123456789ABCDEF",
            "run-short",
            "done-0123456789abcdef",
            "notes.txt",
        ];
        let r = parse_requests(names.iter().map(|s| s.to_string()));
        assert_eq!(r.letters.into_iter().collect::<Vec<_>>(), ['C', 'D']);
        assert_eq!(r.nonces, ["0123456789abcdef"]);
    }

    #[test]
    fn done_notes_round_trip() {
        let text = done_text(&[
            ('C', Ok(())),
            ('E', Err("拒绝访问。\r\n(os error 5)".into())),
        ]);
        assert_eq!(text, "C=ok\nE=failed: 拒绝访问。  (os error 5)\n");
        assert_eq!(read_ok(&text).into_iter().collect::<Vec<_>>(), ['C']);
        assert!(read_ok("c=ok\nCC=ok\nD=okay\n").is_empty());
    }

    #[test]
    fn drive_letters() {
        assert_eq!(drive_letter(Path::new(r"C:\Users\lin")), Some('C'));
        assert_eq!(drive_letter(Path::new(r"\\?\d:\data")), Some('D'));
        assert_eq!(drive_letter(Path::new(r"\\server\share")), None);
        assert_eq!(drive_letter(Path::new("relative")), None);
    }

    #[test]
    fn the_task_runs_only_the_helper_and_only_the_user_may_run_it() {
        let xml = task_xml(
            Path::new(r"C:\Program Files\DiskDrift Fast Scan\diskdrift-fast-scan.exe"),
            Path::new(r"C:\Users\林\AppData\Roaming\diskdrift"),
            "S-1-5-21-1-2-3-1001",
        );
        assert!(xml.contains("<Triggers />"), "no trigger");
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<UserId>S-1-5-21-1-2-3-1001</UserId>"));
        assert!(
            xml.contains("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;S-1-5-21-1-2-3-1001)"),
            "the user may read and run it, not change it"
        );
        assert!(xml.contains(
            "<Command>C:\\Program Files\\DiskDrift Fast Scan\\diskdrift-fast-scan.exe</Command>"
        ));
        assert!(xml.contains(
            "<Arguments>--fast-scan-helper --data-dir &quot;C:\\Users\\林\\AppData\\Roaming\\diskdrift&quot;</Arguments>"
        ));
        assert!(crate::scheduler::element(&xml, "Description").is_some());
    }

    #[test]
    fn the_helper_s_data_directory_comes_from_the_task() {
        let data = Path::new(r"C:\Users\林\AppData\Roaming\diskdrift");
        let xml = task_xml(Path::new(r"C:\x\h.exe"), data, "S-1-5-21-1");
        let arguments =
            crate::scheduler::xml_unescape(crate::scheduler::element(&xml, "Arguments").unwrap());
        assert_eq!(helper_data_dir(&arguments).as_deref(), Some(data));
        assert_eq!(helper_data_dir("--fast-scan-helper"), None);
    }

    #[test]
    fn the_uninstaller_removes_the_installed_names() {
        let hooks = include_str!("../installer-hooks.nsh");
        assert!(
            hooks.contains(&format!("/TN \"{INSTALLED_NAME}\"")),
            "installer-hooks.nsh must look for the task named {INSTALLED_NAME:?}"
        );
        assert!(hooks.contains(&format!("$PROGRAMFILES64\\{INSTALLED_NAME}\\")));
        assert!(hooks.contains(REMOVE_ARGUMENT));
        assert_ne!(DEVELOPMENT_NAME, INSTALLED_NAME);
    }

    #[cfg(windows)]
    #[test]
    fn hints_follow_the_same_case_only_rename_as_the_snapshot() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("db");
        let old = d.path().join("Original");
        fs::create_dir(&old).unwrap();
        let mut service = SnapshotService::new(data.clone()).unwrap();
        let snap = service
            .run_snapshot_cancellable(&old, &mut |_| {}, &AtomicBool::new(false))
            .unwrap();
        drop(service);
        let store = Storage::open(&data).unwrap();
        let new = d.path().join("original");
        fs::rename(&old, &new).unwrap();
        if !old.exists() {
            return;
        } // case-sensitive directory
        let letter = drive_letter(&new).unwrap();
        // Seed the existing snapshot with a checkpoint, without volume access.
        store
            .connection()
            .execute(
                "INSERT INTO journal_roots VALUES(?1, 'vol', 42, 123, 5, ?2, ?3)",
                (
                    snap.snapshot_id,
                    format!("usn-v4|{}", data.display()),
                    snap.created_at_ms,
                ),
            )
            .unwrap();
        let letters = BTreeSet::from([letter]);
        assert_eq!(
            journal_hints(&data, std::slice::from_ref(&new), &letters),
            Hints::from([(letter, (42, 123))])
        );
        assert!(journal_hints(&data, &[new.clone(), new.clone()], &letters).is_empty());

        // A day after the last full read, the next one is due: no hint.
        store
            .connection()
            .execute("UPDATE journal_roots SET full_at = full_at - 86400000", [])
            .unwrap();
        assert!(journal_hints(&data, &[new], &letters).is_empty());
    }

    #[test]
    fn hint_is_scoped_to_one_nonce_and_fixed_width_numbers() {
        let names = [
            "since-ab-C-000000000000001a-00000000000000ff",
            "since-cd-D-000000000000001b-0000000000000001",
            "since-ab-C-123-123",
            "since-ab-/-000000000000001a-00000000000000ff",
        ];
        assert_eq!(
            hints(names.into_iter(), "ab"),
            Hints::from([('C', (26, 255))])
        );
    }
    #[test]
    fn a_helper_counts_as_current_by_its_protocol_not_the_app_version() {
        assert!(!speaks_our_protocol("protocol 1\n"));
        assert!(!speaks_our_protocol("0.4.0"));
        assert!(!speaks_our_protocol("0.4.1\r\n"));
        assert!(!speaks_our_protocol("protocol 2\n"), "old USN decoder");
        assert!(!speaks_our_protocol("protocol 3\n"), "no open files");
        assert!(speaks_our_protocol("protocol 4\r\n"));
        assert!(!speaks_our_protocol("protocol 0"));
        assert!(!speaks_our_protocol("0.3.9"));
        assert!(!speaks_our_protocol(""));
    }

    #[test]
    fn waiting_ends_on_the_file_on_cancel_or_after_the_limit() {
        let td = tempfile::TempDir::new().unwrap();
        let file = td.path().join("done-x");
        let never = AtomicBool::new(false);
        let err = wait_for(&file, &never, Duration::from_millis(250)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        let stop = AtomicBool::new(true);
        let err = wait_for(&file, &stop, WAIT_LIMIT).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        std::fs::write(&file, "C=ok\n").unwrap();
        wait_for(&file, &never, WAIT_LIMIT).unwrap();
    }

    fn left_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_late_run_of_a_cancelled_request_leaves_nothing_behind() {
        let td = tempfile::TempDir::new().unwrap();
        let index = td.path().to_path_buf();
        fs::write(index.join("started-n1"), b"").unwrap();
        let cleaning = clean_up_late(index.clone(), "n1".into(), vec!['Q']);
        // The helper finishes after the app gave up: its index, then its note.
        std::thread::sleep(Duration::from_millis(150));
        fs::write(index.join("Q.ddix"), b"mock index").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        fs::write(index.join("done-n1"), "Q=ok\n").unwrap();
        cleaning.join().unwrap();
        assert!(left_in(&index).is_empty(), "{:?}", left_in(&index));
    }

    #[test]
    fn a_later_runs_index_is_not_cleaned_up_with_an_earlier_one() {
        let td = tempfile::TempDir::new().unwrap();
        let index = td.path().to_path_buf();
        // The earlier run's note, then a later run's index of the same drive.
        fs::write(index.join("done-old"), "Q=ok\n").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        fs::write(index.join("Q.ddix"), b"the later run").unwrap();
        clean_up_late(index.clone(), "old".into(), vec!['Q'])
            .join()
            .unwrap();
        assert_eq!(left_in(&index), ["Q.ddix"]);
    }

    #[test]
    fn stale_leftovers_are_swept_and_fresh_ones_kept() {
        let td = tempfile::TempDir::new().unwrap();
        let index = td.path().to_path_buf();
        let old = std::time::SystemTime::now() - STALE - Duration::from_secs(60);
        for name in [
            "R.ddix",
            "started-a",
            "done-a",
            "done-b.partial",
            "notes.txt",
        ] {
            fs::write(index.join(name), b"x").unwrap();
            fs::File::options()
                .write(true)
                .open(index.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        fs::write(index.join("S.ddix"), b"a run going on").unwrap();
        sweep_stale(&index);
        assert_eq!(left_in(&index), ["S.ddix", "notes.txt"]);
    }
}
