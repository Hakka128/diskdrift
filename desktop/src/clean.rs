//! Junk cleaning: temporary files and caches in the user's own profile.
//!
//! The app checks the known places after a snapshot and shows what could go;
//! files are removed only when the user confirms them, and then for good
//! (the Recycle Bin would free nothing). Only places the user can write to
//! without administrator rights are listed, so nothing here runs elevated.
//!
//! What is never touched: anything changed in the last 24 hours (it may be in
//! use), links, junctions and other reparse points (cloud placeholders
//! included) and what lies behind them, DiskDrift's own data, and a browser's
//! cache while that browser runs. A file that cannot be deleted is skipped.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use diskdrift::diff::{self, DiffSelection};
use diskdrift::pathutil::is_under;
use diskdrift::since::DurationSecs;
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::lang::tr;
use crate::settings::Settings;

/// Files changed more recently than this stay: they may still be in use.
pub const MIN_AGE: Duration = Duration::from_secs(24 * 3600);

/// The week the overview card's growth line covers.
const WEEK_SECS: i64 = 7 * 86_400;

/// What the cleaner knows how to clean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Temp,
    Chrome,
    Edge,
    Firefox,
    Npm,
    Pip,
    CrashDumps,
    ErrorReports,
    ShaderCache,
    RecycleBin,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Temp,
        Kind::Chrome,
        Kind::Edge,
        Kind::Firefox,
        Kind::Npm,
        Kind::Pip,
        Kind::CrashDumps,
        Kind::ErrorReports,
        Kind::ShaderCache,
        Kind::RecycleBin,
    ];

    /// The name the settings file and the page use.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Temp => "temp",
            Kind::Chrome => "chrome",
            Kind::Edge => "edge",
            Kind::Firefox => "firefox",
            Kind::Npm => "npm",
            Kind::Pip => "pip",
            Kind::CrashDumps => "crash_dumps",
            Kind::ErrorReports => "error_reports",
            Kind::ShaderCache => "shader_cache",
            Kind::RecycleBin => "recycle_bin",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Temp => tr!("临时文件", "Temporary files"),
            Kind::Chrome => tr!("Chrome 缓存", "Chrome cache"),
            Kind::Edge => tr!("Edge 缓存", "Edge cache"),
            Kind::Firefox => tr!("Firefox 缓存", "Firefox cache"),
            Kind::Npm => tr!("npm 缓存", "npm cache"),
            Kind::Pip => tr!("pip 缓存", "pip cache"),
            Kind::CrashDumps => tr!("崩溃转储", "Crash dumps"),
            Kind::ErrorReports => tr!("错误报告", "Error reports"),
            Kind::ShaderCache => tr!("显卡着色器缓存", "Graphics shader cache"),
            Kind::RecycleBin => tr!("回收站", "Recycle Bin"),
        }
    }

    /// On unless the user switched it off. The Recycle Bin holds what the
    /// user deleted themselves, so it is off until they switch it on.
    pub fn on_by_default(self) -> bool {
        self != Kind::RecycleBin
    }

    /// The browser whose cache this is, as people call it.
    fn browser_name(self) -> Option<&'static str> {
        match self {
            Kind::Chrome => Some("Chrome"),
            Kind::Edge => Some("Edge"),
            Kind::Firefox => Some("Firefox"),
            _ => None,
        }
    }

    /// The browser whose cache this is, by its program file name.
    fn browser(self) -> Option<&'static str> {
        match self {
            Kind::Chrome => Some("chrome.exe"),
            Kind::Edge => Some("msedge.exe"),
            Kind::Firefox => Some("firefox.exe"),
            _ => None,
        }
    }

    /// Where it is, as the page shows it.
    fn shown_place(self) -> &'static str {
        match self {
            Kind::Temp => r"AppData\Local\Temp",
            Kind::Chrome => r"AppData\Local\Google\Chrome",
            Kind::Edge => r"AppData\Local\Microsoft\Edge",
            Kind::Firefox => r"AppData\Local\Mozilla\Firefox",
            Kind::Npm => r"AppData\Local\npm-cache",
            Kind::Pip => r"AppData\Local\pip\cache",
            Kind::CrashDumps => r"AppData\Local\CrashDumps",
            Kind::ErrorReports => r"AppData\Local\Microsoft\Windows\WER",
            Kind::ShaderCache => r"AppData\Local\D3DSCache",
            Kind::RecycleBin => "",
        }
    }

    /// The folders whose contents are this kind's, under `local` (the
    /// profile's AppData\Local). Only folders that exist are returned.
    fn folders(self, local: &Path) -> Vec<PathBuf> {
        let mut found = match self {
            Kind::Temp => vec![local.join("Temp")],
            Kind::Chrome => chromium(&local.join(r"Google\Chrome\User Data")),
            Kind::Edge => chromium(&local.join(r"Microsoft\Edge\User Data")),
            Kind::Firefox => subfolders(&local.join(r"Mozilla\Firefox\Profiles"))
                .into_iter()
                .flat_map(|profile| [profile.join("cache2"), profile.join("startupCache")])
                .collect(),
            Kind::Npm => vec![local.join("npm-cache")],
            Kind::Pip => vec![local.join(r"pip\cache")],
            Kind::CrashDumps => vec![local.join("CrashDumps")],
            Kind::ErrorReports => vec![
                local.join(r"Microsoft\Windows\WER\ReportArchive"),
                local.join(r"Microsoft\Windows\WER\ReportQueue"),
            ],
            Kind::ShaderCache => vec![
                local.join("D3DSCache"),
                local.join(r"NVIDIA\DXCache"),
                local.join(r"NVIDIA\GLCache"),
                local.join(r"AMD\DxCache"),
            ],
            Kind::RecycleBin => Vec::new(),
        };
        found.retain(|folder| is_plain_dir(folder));
        found
    }
}

/// A Chromium browser's caches: each profile's, and the shared shader caches.
fn chromium(user_data: &Path) -> Vec<PathBuf> {
    let mut found = vec![
        user_data.join("ShaderCache"),
        user_data.join("GrShaderCache"),
    ];
    for profile in subfolders(user_data) {
        for cache in ["Cache", "Code Cache", "GPUCache"] {
            found.push(profile.join(cache));
        }
    }
    found
}

/// The real folders directly in `dir`, links left out.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_plain_dir(path))
        .collect();
    found.sort();
    found
}

/// A directory that is not a link, junction or other reparse point.
fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_reparse(&meta))
}

#[cfg(windows)]
fn is_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Where the cleaner looks.
pub struct Places {
    /// The profile's AppData\Local.
    pub local: PathBuf,
    /// Whether the real Recycle Bin is offered (never in a test).
    pub recycle_bin: bool,
    /// DiskDrift's data folder: never cleaned, wherever it is.
    pub data_dir: PathBuf,
}

impl Places {
    /// This user's. A development build can point the cleaner at another
    /// folder (`DISKDRIFT_CLEAN_HOME`, used as AppData\Local), and then never
    /// offers the real Recycle Bin.
    pub fn of_this_user(data_dir: &Path) -> Result<Self, String> {
        if cfg!(debug_assertions) {
            if let Some(home) = std::env::var_os("DISKDRIFT_CLEAN_HOME") {
                return Ok(Self {
                    local: PathBuf::from(home),
                    recycle_bin: false,
                    data_dir: data_dir.to_path_buf(),
                });
            }
        }
        Ok(Self {
            local: imp::local_app_data()?,
            recycle_bin: cfg!(windows),
            data_dir: data_dir.to_path_buf(),
        })
    }
}

/// One file the cleaner may delete.
struct Candidate {
    path: PathBuf,
    bytes: u64,
}

/// What is in one kind's folders now.
#[derive(Default)]
struct Found {
    files: Vec<Candidate>,
    bytes: u64,
    /// Directories seen, deepest last, that were already old enough: they
    /// may go once empty. The kind's own folders are not among them.
    dirs: Vec<PathBuf>,
}

/// Walk `folder` without following links: every regular file changed
/// before `cutoff`, and the directories that may be removed once empty.
/// DiskDrift's data folder is left out wherever it is.
fn walk(folder: &Path, cutoff: SystemTime, keep: &Path, cancel: &AtomicBool, found: &mut Found) {
    if is_under(folder, keep) {
        return;
    }
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            // `DirEntry::metadata` does not follow links.
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if is_reparse(&meta) || is_under(&path, keep) {
                continue;
            }
            let old = meta.modified().is_ok_and(|at| at < cutoff);
            if meta.is_dir() {
                if old {
                    found.dirs.push(path.clone());
                }
                stack.push(path);
            } else if meta.is_file() && old {
                found.bytes += meta.len();
                found.files.push(Candidate {
                    path,
                    bytes: meta.len(),
                });
            }
        }
    }
}

fn find(kind: Kind, places: &Places, cutoff: SystemTime, cancel: &AtomicBool) -> Found {
    let mut found = Found::default();
    for folder in kind.folders(&places.local) {
        walk(&folder, cutoff, &places.data_dir, cancel, &mut found);
    }
    found
}

/// The overview's card and the settings: what each kind holds now.
#[derive(Debug, Clone, Serialize)]
pub struct Category {
    pub id: &'static str,
    pub name: &'static str,
    pub place: &'static str,
    /// What could be cleaned now (files old enough).
    pub bytes: u64,
    pub files: u64,
    /// The user counts it as junk (the settings' switch).
    pub on: bool,
    /// The browser that has it open ("Chrome"), when that browser runs.
    pub running: Option<&'static str>,
    /// How much its folders grew over the last 7 days, from the snapshots
    /// of a tracked folder that holds them. `None` without such history.
    pub week: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastClean {
    pub at_ms: i64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    /// Check after every snapshot (the settings' switch).
    pub check: bool,
    pub categories: Vec<Category>,
    pub last: Option<LastClean>,
}

/// What can be cleaned now, kind by kind, with each kind's week from the
/// snapshots. Reads only.
pub fn summary(
    places: &Places,
    settings: &Settings,
    running: &HashSet<String>,
    now: SystemTime,
) -> Summary {
    let cutoff = now.checked_sub(MIN_AGE).unwrap_or(SystemTime::UNIX_EPOCH);
    let never = AtomicBool::new(false);
    let storage = Storage::open_if_exists(&places.data_dir).ok().flatten();
    let mut categories = Vec::new();
    for kind in Kind::ALL {
        let (bytes, files, week) = if kind == Kind::RecycleBin {
            if !places.recycle_bin {
                continue;
            }
            let (bytes, items) = imp::recycle_bin_size();
            (bytes, items, None)
        } else {
            let folders = kind.folders(&places.local);
            let found = find(kind, places, cutoff, &never);
            let week = storage.as_ref().and_then(|s| week_change(s, &folders));
            (found.bytes, found.files.len() as u64, week)
        };
        categories.push(Category {
            id: kind.id(),
            name: kind.name(),
            place: kind.shown_place(),
            bytes,
            files,
            on: settings.clean_on(kind),
            running: kind
                .browser()
                .filter(|exe| running.contains(*exe))
                .and(kind.browser_name()),
            week,
        });
    }
    Summary {
        check: settings.clean_check,
        categories,
        last: settings.clean_last_ms.map(|at_ms| LastClean {
            at_ms,
            bytes: settings.clean_last_bytes.unwrap_or(0),
        }),
    }
}

/// How much `folders` grew over the last 7 days, from the snapshots of the
/// tracked folder that holds them (compared like the overview does). `None`
/// when no tracked folder holds them or there is nothing to compare.
fn week_change(storage: &Storage, folders: &[PathBuf]) -> Option<i64> {
    let roots = storage.root_paths().ok()?;
    let mut total: i64 = 0;
    let mut seen = false;
    let mut pairs: HashMap<String, Option<(i64, i64)>> = HashMap::new();
    for folder in folders {
        let Some(root) = roots
            .iter()
            .filter(|root| is_under(folder, Path::new(root)))
            .max_by_key(|root| root.len())
        else {
            continue;
        };
        let pair = *pairs.entry(root.clone()).or_insert_with(|| {
            let selection = DiffSelection::Since {
                duration: DurationSecs(WEEK_SECS),
            };
            diff::select_pair_for_root(storage, root, selection)
                .ok()
                .filter(|pair| pair.before.id != pair.after.id)
                .map(|pair| (pair.before.id, pair.after.id))
        });
        let Some((before, after)) = pair else {
            continue;
        };
        // The spelling snapshots store: the system's separators.
        let key: PathBuf = folder.components().collect();
        let key = key.to_string_lossy();
        let size = |id| storage.get_entry(id, &key).ok().flatten().map(|e| e.size);
        let (old, new) = (size(before), size(after));
        if old.is_none() && new.is_none() {
            continue;
        }
        seen = true;
        let delta = diff::signed_delta(old.unwrap_or(0), new.unwrap_or(0));
        total = total.saturating_add(delta.clamp(i64::MIN as i128, i64::MAX as i128) as i64);
    }
    seen.then_some(total)
}

/// Where a clean is, for its progress bar.
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub name: &'static str,
}

/// What a clean did.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Outcome {
    /// Bytes of the files deleted (and the Recycle Bin emptied).
    pub freed: u64,
    pub deleted: u64,
    /// Files left because they were in use, had just changed or could not be
    /// deleted.
    pub skipped: u64,
    pub skipped_bytes: u64,
    /// The user stopped it; `left` bytes were not touched.
    pub stopped: bool,
    pub left: u64,
    /// Caches left alone because their browser was running.
    pub running: Vec<&'static str>,
}

/// Delete the old-enough files of `kinds`, for good. Every file is looked
/// at again just before it goes: a file that is no longer a plain, old
/// enough file stays. Afterwards the emptied directories go, the kinds' own
/// folders excepted. `report` sees the progress now and then.
pub fn clean(
    kinds: &[Kind],
    places: &Places,
    running: &HashSet<String>,
    now: SystemTime,
    cancel: &AtomicBool,
    report: &mut dyn FnMut(Progress),
) -> Outcome {
    let cutoff = now.checked_sub(MIN_AGE).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut outcome = Outcome::default();
    // Find everything first, so the progress has a total.
    let mut work: Vec<(Kind, Found)> = Vec::new();
    let mut bin = None;
    for &kind in kinds {
        if kind.browser().is_some_and(|exe| running.contains(exe)) {
            outcome.running.push(kind.name());
            continue;
        }
        if kind == Kind::RecycleBin {
            if places.recycle_bin {
                bin = Some(imp::recycle_bin_size().0);
            }
            continue;
        }
        work.push((kind, find(kind, places, cutoff, cancel)));
    }
    let total = work.iter().map(|(_, found)| found.bytes).sum::<u64>() + bin.unwrap_or(0);
    let mut done = 0u64;
    let mut last_report = std::time::Instant::now();
    for (kind, found) in &work {
        report(Progress {
            done,
            total,
            name: kind.name(),
        });
        for file in &found.files {
            if cancel.load(Ordering::Relaxed) {
                outcome.stopped = true;
                break;
            }
            done += file.bytes;
            let still = fs::symlink_metadata(&file.path).is_ok_and(|meta| {
                meta.is_file() && !is_reparse(&meta) && meta.modified().is_ok_and(|at| at < cutoff)
            });
            if still && fs::remove_file(&file.path).is_ok() {
                outcome.freed += file.bytes;
                outcome.deleted += 1;
            } else if fs::symlink_metadata(&file.path).is_ok() {
                outcome.skipped += 1;
                outcome.skipped_bytes += file.bytes;
            }
            if last_report.elapsed() >= Duration::from_millis(120) {
                last_report = std::time::Instant::now();
                report(Progress {
                    done,
                    total,
                    name: kind.name(),
                });
            }
        }
        // Emptied directories, deepest first. `remove_dir` takes only empty
        // ones; one that is not a plain directory any more stays.
        for dir in found.dirs.iter().rev() {
            if is_plain_dir(dir) {
                let _ = fs::remove_dir(dir);
            }
        }
        if outcome.stopped {
            break;
        }
    }
    if outcome.stopped {
        outcome.left = total.saturating_sub(done);
    } else if let Some(before) = bin {
        report(Progress {
            done,
            total,
            name: Kind::RecycleBin.name(),
        });
        if imp::empty_recycle_bin() {
            let after = imp::recycle_bin_size().0;
            outcome.freed += before.saturating_sub(after);
        }
    }
    outcome
}

/// The programs running now, by file name in lower case ("chrome.exe").
pub fn running_programs() -> HashSet<String> {
    imp::running_programs()
}

/// The settings' choice of kinds, for a summary or a clean.
pub fn chosen(ids: &[String]) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = ids.iter().filter_map(|id| Kind::from_id(id)).collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn local_app_data() -> Result<PathBuf, String> {
        Err("cleaning is only offered on Windows".to_string())
    }
    pub fn recycle_bin_size() -> (u64, u64) {
        (0, 0)
    }
    pub fn empty_recycle_bin() -> bool {
        false
    }
    pub fn running_programs() -> HashSet<String> {
        HashSet::new()
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;

    use super::*;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    /// FOLDERID_LocalAppData.
    const FOLDERID_LOCAL_APP_DATA: Guid = Guid {
        data1: 0xf1b3_2785,
        data2: 0x6fba,
        data3: 0x4fcf,
        data4: [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91],
    };

    /// SHQUERYRBINFO.
    #[repr(C)]
    struct BinInfo {
        size: u32,
        bytes: i64,
        items: i64,
    }

    const SHERB_NOCONFIRMATION: u32 = 0x1;
    const SHERB_NOPROGRESSUI: u32 = 0x2;
    const SHERB_NOSOUND: u32 = 0x4;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
        fn SHQueryRecycleBinW(root: *const u16, info: *mut BinInfo) -> i32;
        fn SHEmptyRecycleBinW(window: *mut c_void, root: *const u16, flags: u32) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(memory: *mut c_void);
        fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
        fn CoUninitialize();
    }

    pub fn local_app_data() -> Result<PathBuf, String> {
        let mut path: *mut u16 = std::ptr::null_mut();
        // SAFETY: a valid GUID; the system allocates `path`, freed below.
        let hr = unsafe {
            SHGetKnownFolderPath(&FOLDERID_LOCAL_APP_DATA, 0, std::ptr::null_mut(), &mut path)
        };
        if hr < 0 || path.is_null() {
            if !path.is_null() {
                // SAFETY: allocated by SHGetKnownFolderPath.
                unsafe { CoTaskMemFree(path.cast()) };
            }
            return Err(tr!(
                format!("找不到 AppData\\Local（{hr:#x}）"),
                format!("AppData\\Local could not be located ({hr:#x})")
            ));
        }
        // SAFETY: a NUL-terminated string from the system, freed once.
        let found = unsafe {
            let mut length = 0;
            while *path.add(length) != 0 {
                length += 1;
            }
            let text = OsString::from_wide(std::slice::from_raw_parts(path, length));
            CoTaskMemFree(path.cast());
            text
        };
        Ok(PathBuf::from(found))
    }

    /// Bytes and items in the Recycle Bins of every drive.
    pub fn recycle_bin_size() -> (u64, u64) {
        let mut info = BinInfo {
            size: std::mem::size_of::<BinInfo>() as u32,
            bytes: 0,
            items: 0,
        };
        // SAFETY: a null root means every drive; `info` carries its size.
        let status = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        if status == 0 {
            (info.bytes.max(0) as u64, info.items.max(0) as u64)
        } else {
            (0, 0)
        }
    }

    /// Empty the Recycle Bins of every drive, without the system's own
    /// confirmation (the app asked) or sound.
    pub fn empty_recycle_bin() -> bool {
        // SAFETY: plain COM set-up for the shell; balanced below.
        let initialized =
            unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) } >= 0;
        // SAFETY: no window, every drive, flags as documented.
        let status = unsafe {
            SHEmptyRecycleBinW(
                std::ptr::null_mut(),
                std::ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        if initialized {
            // SAFETY: matches the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
        status >= 0
    }

    /// The running programs' file names, from `tasklist`.
    pub fn running_programs() -> HashSet<String> {
        let Ok(output) = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return HashSet::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix('"')?.split('"').next())
            .map(str::to_ascii_lowercase)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const DAY: Duration = Duration::from_secs(86_400);

    fn file(path: &Path, bytes: usize, age: Duration) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
        let at = SystemTime::now() - age;
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_modified(at).unwrap();
    }

    #[cfg(windows)]
    fn age_dir(path: &Path, age: Duration) {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let dir = fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        dir.set_modified(SystemTime::now() - age).unwrap();
    }

    #[cfg(not(windows))]
    fn age_dir(path: &Path, age: Duration) {
        fs::File::open(path)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("cmd")
            .raw_arg(format!(
                "/S /C \"mklink /J \"{}\" \"{}\"\"",
                link.display(),
                target.display()
            ))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    fn places(home: &TempDir) -> Places {
        Places {
            local: home.path().join("Local"),
            recycle_bin: false,
            data_dir: home.path().join("data"),
        }
    }

    #[test]
    fn ids_round_trip_and_only_the_recycle_bin_starts_off() {
        for kind in Kind::ALL {
            assert_eq!(Kind::from_id(kind.id()), Some(kind));
            assert_eq!(kind.on_by_default(), kind != Kind::RecycleBin);
        }
        assert_eq!(Kind::from_id("windows"), None);
        assert_eq!(
            chosen(&["npm".into(), "temp".into(), "npm".into(), "x".into()]),
            vec![Kind::Temp, Kind::Npm]
        );
    }

    #[test]
    fn only_old_regular_files_are_counted_and_deleted() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let temp = places.local.join("Temp");
        file(&temp.join("old.tmp"), 1000, 3 * DAY);
        file(&temp.join("deep/inner/old.log"), 500, 2 * DAY);
        file(&temp.join("fresh.tmp"), 7000, Duration::from_secs(60));
        let none = HashSet::new();
        let settings = Settings::default();
        let s = summary(&places, &settings, &none, SystemTime::now());
        let temp_row = s.categories.iter().find(|c| c.id == "temp").unwrap();
        assert_eq!(
            (temp_row.bytes, temp_row.files),
            (1500, 2),
            "the fresh file is not junk yet"
        );
        assert!(
            s.categories.iter().all(|c| c.id != "recycle_bin"),
            "never the real bin in a test"
        );
        let other = s.categories.iter().find(|c| c.id == "npm").unwrap();
        assert_eq!(other.bytes, 0);

        let mut seen = Vec::new();
        let out = clean(
            &[Kind::Temp],
            &places,
            &none,
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |p| seen.push(p.total),
        );
        assert_eq!(
            (out.freed, out.deleted, out.skipped, out.stopped),
            (1500, 2, 0, false)
        );
        assert!(seen.iter().all(|&total| total == 1500));
        assert!(!temp.join("old.tmp").exists());
        assert!(temp.join("fresh.tmp").exists());
        assert!(temp.is_dir(), "the folder itself stays");
    }

    #[test]
    fn emptied_old_directories_go_but_new_and_nonempty_ones_stay() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let temp = places.local.join("Temp");
        file(&temp.join("a/b/old.bin"), 10, 3 * DAY);
        file(&temp.join("keep/new.bin"), 10, Duration::from_secs(5));
        for dir in ["a/b", "a", "keep"] {
            age_dir(&temp.join(dir), 3 * DAY);
        }
        let out = clean(
            &[Kind::Temp],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(out.deleted, 1);
        assert!(temp.join("keep/new.bin").exists());
        assert!(temp.join("keep").is_dir(), "not empty");
        assert!(!temp.join("a").exists(), "emptied, and old enough");
        // A new empty directory stays: something may have just made it.
        fs::create_dir_all(temp.join("brand-new")).unwrap();
        clean(
            &[Kind::Temp],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(temp.join("brand-new").is_dir());
    }

    #[test]
    fn diskdrifts_own_data_is_never_touched_even_inside_a_junk_folder() {
        let home = TempDir::new().unwrap();
        let mut places = places(&home);
        let temp = places.local.join("Temp");
        places.data_dir = temp.join("diskdrift-data");
        file(&places.data_dir.join("diskdrift.db"), 100, 5 * DAY);
        file(&temp.join("junk.tmp"), 100, 5 * DAY);
        let out = clean(
            &[Kind::Temp],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(out.deleted, 1);
        assert!(places.data_dir.join("diskdrift.db").exists());
    }

    #[cfg(windows)]
    #[test]
    fn links_are_not_followed() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let temp = places.local.join("Temp");
        let outside = home.path().join("precious");
        file(&outside.join("photo.jpg"), 100, 5 * DAY);
        fs::create_dir_all(&temp).unwrap();
        // A junction needs no special rights, unlike a symbolic link.
        junction(&temp.join("link"), &outside);
        let s = summary(
            &places,
            &Settings::default(),
            &HashSet::new(),
            SystemTime::now(),
        );
        assert_eq!(
            s.categories.iter().find(|c| c.id == "temp").unwrap().bytes,
            0
        );
        clean(
            &[Kind::Temp],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(outside.join("photo.jpg").exists());
        // A junk folder that is itself a junction is not looked into either.
        junction(&places.local.join("npm-cache"), &outside);
        clean(
            &[Kind::Npm],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(outside.join("photo.jpg").exists());
    }

    #[test]
    fn a_running_browsers_cache_is_left_alone() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let cache = places
            .local
            .join(r"Google\Chrome\User Data\Default\Cache\Cache_Data\f_000001");
        file(&cache, 300, 4 * DAY);
        let edge = places
            .local
            .join(r"Microsoft\Edge\User Data\Profile 1\Code Cache\js\abc");
        file(&edge, 200, 4 * DAY);
        let running: HashSet<String> = ["chrome.exe".to_string()].into();
        let s = summary(&places, &Settings::default(), &running, SystemTime::now());
        let chrome = s.categories.iter().find(|c| c.id == "chrome").unwrap();
        assert_eq!((chrome.bytes, chrome.running), (300, Some("Chrome")));
        let out = clean(
            &[Kind::Chrome, Kind::Edge],
            &places,
            &running,
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(cache.exists());
        assert!(!edge.exists());
        assert_eq!(out.running, vec![Kind::Chrome.name()]);
        assert_eq!(out.freed, 200);
    }

    #[test]
    fn stopping_leaves_the_rest_and_says_how_much() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        file(&places.local.join("Temp/a.tmp"), 100, 3 * DAY);
        file(&places.local.join("npm-cache/_cacache/b"), 50, 3 * DAY);
        let stop = AtomicBool::new(false);
        let out = clean(
            &[Kind::Temp, Kind::Npm],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &stop,
            &mut |p| {
                if p.name == Kind::Npm.name() {
                    stop.store(true, Ordering::Relaxed);
                }
            },
        );
        assert!(out.stopped);
        assert_eq!((out.freed, out.left), (100, 50));
        assert!(places.local.join("npm-cache/_cacache/b").exists());
    }

    #[test]
    fn a_file_written_since_the_check_stays() {
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let path = places.local.join("Temp/x.tmp");
        file(&path, 100, 3 * DAY);
        let s = summary(
            &places,
            &Settings::default(),
            &HashSet::new(),
            SystemTime::now(),
        );
        assert_eq!(
            s.categories.iter().find(|c| c.id == "temp").unwrap().bytes,
            100
        );
        // A program writes to it after the check.
        file(&path, 100, Duration::from_secs(1));
        let out = clean(
            &[Kind::Temp],
            &places,
            &HashSet::new(),
            SystemTime::now(),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!((out.deleted, out.freed), (0, 0));
        assert!(path.exists());
    }

    #[test]
    fn the_week_comes_from_the_snapshots_of_a_tracked_folder_holding_it() {
        use diskdrift::storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras};
        let home = TempDir::new().unwrap();
        let places = places(&home);
        let temp = places.local.join("Temp");
        fs::create_dir_all(&temp).unwrap();
        let root = home.path().to_string_lossy().into_owned();
        let temp_key = temp.to_string_lossy().into_owned();
        let mut db = Storage::init(&places.data_dir).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        for (days_ago, size) in [(8, 1000u64), (0, 4000)] {
            db.save_snapshot_with(
                &NewSnapshot {
                    created_at_ms: now_ms - days_ago * 86_400_000,
                    root_path: root.clone(),
                    total_size: size,
                    file_count: 1,
                    dir_count: 1,
                    scan_duration_ms: 1,
                    skipped_count: 0,
                    entries: vec![
                        EntryToWrite {
                            path: root.clone(),
                            size,
                            file_count: 1,
                            dir_count: 1,
                        },
                        EntryToWrite {
                            path: temp_key.clone(),
                            size,
                            file_count: 1,
                            dir_count: 0,
                        },
                    ],
                },
                &SnapshotExtras::default(),
            )
            .unwrap();
        }
        drop(db);
        let s = summary(
            &places,
            &Settings::default(),
            &HashSet::new(),
            SystemTime::now(),
        );
        assert_eq!(
            s.categories.iter().find(|c| c.id == "temp").unwrap().week,
            Some(3000)
        );
        assert_eq!(
            s.categories.iter().find(|c| c.id == "npm").unwrap().week,
            None
        );
        // The same folder written with forward slashes finds the same history.
        let slashed = Places {
            local: PathBuf::from(places.local.to_string_lossy().replace('\\', "/")),
            recycle_bin: false,
            data_dir: places.data_dir.clone(),
        };
        let s = summary(
            &slashed,
            &Settings::default(),
            &HashSet::new(),
            SystemTime::now(),
        );
        assert_eq!(
            s.categories.iter().find(|c| c.id == "temp").unwrap().week,
            Some(3000)
        );
    }
}
