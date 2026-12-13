//! Moving a file or a directory to the Recycle Bin from the space page.
//!
//! Only ever to the Recycle Bin, never a delete for good. DiskDrift refuses
//! anything outside the tracked directories, the tracked directories
//! themselves and anything holding one, whole drives, the system's and
//! programs' folders, users' own folders, DiskDrift's data and anything
//! holding it, system files, links and paths through a link, and an item
//! that is no longer the one the user confirmed (another file or directory
//! in its place, or a file that changed). It also refuses an item the
//! Recycle Bin of its drive would not take (no Recycle Bin there, set to
//! delete at once, or too big), so Windows has no reason to delete it for
//! good; should Windows still ask, the user's answer stands, and DiskDrift
//! reports "moved" only when the Recycle Bin got the item.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use diskdrift::pathutil::{is_under, paths_equal};
use serde::Serialize;

use crate::lang::tr;
use crate::overview::rfc3339_utc;

/// What the confirmation shows about an item, read from the disk now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preview {
    pub path: String,
    pub name: String,
    /// Where it is.
    pub dir: String,
    pub is_dir: bool,
    /// A file's size now; a directory's comes from the snapshot instead.
    pub size_bytes: Option<u64>,
    /// RFC3339 UTC.
    pub modified_at: Option<String>,
    /// Unix epoch ms, handed back on confirmation so a changed file is not
    /// moved.
    pub modified_ms: Option<i64>,
    /// Which file or directory it is (volume and file index), handed back on
    /// confirmation so another item in its place is not moved.
    pub identity: Option<String>,
    /// What this item is, when it is something people often regret moving.
    pub warning: Option<&'static str>,
    /// Why it may not be moved; the menu shows the item disabled.
    pub refusal: Option<String>,
}

/// Folders DiskDrift never moves anything out of, or never moves.
#[derive(Debug, Clone, Default)]
pub struct Protected {
    /// DiskDrift's own data: neither it nor anything holding it.
    pub data_dir: PathBuf,
    /// The system's and programs' folders: nothing at or below them.
    pub system: Vec<PathBuf>,
    /// `C:\Users`: neither it nor anyone's folder directly in it.
    pub users: Option<PathBuf>,
}

impl Protected {
    /// As this computer has them.
    pub fn here(data_dir: &Path) -> Protected {
        let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let system = [
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
        ]
        .iter()
        .filter_map(|name| env(name))
        .collect();
        let users = env("USERPROFILE").and_then(|home| home.parent().map(Path::to_path_buf));
        Protected {
            data_dir: data_dir.to_path_buf(),
            system,
            users,
        }
    }
}

/// System files and folders, by name, wherever they are.
const SYSTEM_NAMES: &[&str] = &[
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "dumpstack.log.tmp",
    "$recycle.bin",
    "system volume information",
    "$windows.~bt",
    "$windows.~ws",
];

/// Why `path` may not be moved to the Recycle Bin, if it may not. `roots`
/// are the tracked directories. Decided on the path as written; [`preview`]
/// adds what the disk says (missing, a link, a path through a link).
pub fn refusal(path: &Path, roots: &[String], protected: &Protected) -> Option<String> {
    let under_root = roots.iter().any(|root| is_under(path, Path::new(root)));
    if !under_root {
        return Some(
            tr!(
                "只能移走追踪的目录里的东西。",
                "Only things inside a tracked folder can be moved."
            )
            .to_string(),
        );
    }
    if roots.iter().any(|root| paths_equal(path, Path::new(root))) {
        return Some(tr!("这是追踪的目录本身。", "This is the tracked folder itself.").to_string());
    }
    // Moving a directory takes everything in it, another tracked root too.
    if roots.iter().any(|root| is_under(Path::new(root), path)) {
        return Some(
            tr!(
                "这里面有另一个追踪的目录。",
                "Another tracked folder is inside it."
            )
            .to_string(),
        );
    }
    if path.parent().is_none() || path.parent() == Some(Path::new("")) {
        return Some(tr!("这是整个盘。", "This is a whole drive.").to_string());
    }
    if path.ancestors().any(|at| {
        at.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .is_some_and(|n| SYSTEM_NAMES.contains(&n.as_str()))
    }) {
        return Some(tr!("这是系统文件。", "This is a system file.").to_string());
    }
    if protected.system.iter().any(|dir| is_under(path, dir)) {
        return Some(
            tr!(
                "这是 Windows 或程序的系统文件夹里的东西。",
                "This is inside a system folder of Windows or of installed programs."
            )
            .to_string(),
        );
    }
    if let Some(users) = &protected.users {
        if paths_equal(path, users) || path.parent().is_some_and(|p| paths_equal(p, users)) {
            return Some(tr!("这是用户文件夹本身。", "This is a user folder itself.").to_string());
        }
    }
    if !protected.data_dir.as_os_str().is_empty() {
        if is_under(&protected.data_dir, path) {
            return Some(
                tr!(
                    "DiskDrift 的数据在这里面。",
                    "DiskDrift's own data is in here."
                )
                .to_string(),
            );
        }
        if is_under(path, &protected.data_dir) {
            return Some(
                tr!(
                    "这是 DiskDrift 自己的数据。",
                    "This is DiskDrift's own data."
                )
                .to_string(),
            );
        }
    }
    None
}

/// No link (symbolic link or junction) among the folders leading to `path`:
/// a path through a link may lead anywhere, a system folder too, whatever
/// its text says. Each folder is asked itself, so other spellings of the
/// same place (8.3 short names, letter case) do not count as links, and
/// neither do OneDrive's placeholders (reparse points that are not links).
fn reaches_itself(path: &Path) -> bool {
    path.ancestors().skip(1).all(|dir| {
        dir.as_os_str().is_empty()
            || std::fs::symlink_metadata(dir).is_ok_and(|m| !m.file_type().is_symlink())
    })
}

/// A word about items people often regret moving.
pub fn warning_for(path: &Path, is_dir: bool) -> Option<&'static str> {
    let full = path.to_string_lossy().to_lowercase().replace('/', "\\");
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext = Path::new(&name)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_dir {
        return match name.as_str() {
            ".git" => Some(tr!("这是 Git 仓库的全部历史：没有推送到别处的提交都在这里面。", "This is the whole history of a Git repository: any commits not pushed elsewhere are in here.")),
            "docker" if full.ends_with("\\appdata\\local\\docker") => {
                Some(tr!("这是 Docker Desktop 的数据：Docker 里的镜像、容器和数据都在这里面。", "This is Docker Desktop's data: Docker's images, containers and volumes are in here."))
            }
            "appdata" => Some(tr!("这里是各个程序的设置和数据，移走后很多程序要重新设置。", "Programs keep their settings and data here; after moving it, many programs need setting up again.")),
            "documents" | "desktop" | "pictures" | "videos" | "music" | "文档" | "桌面"
            | "图片" | "视频" | "音乐" => Some(tr!("这里通常是你自己的文件。", "This is usually your own files.")),
            _ => None,
        };
    }
    if ext == "vhdx" && full.contains("\\docker\\") {
        return Some(tr!("这是 Docker Desktop 的虚拟磁盘：Docker 里的镜像、容器和数据都在这个文件里。", "This is Docker Desktop's virtual disk: Docker's images, containers and volumes are all in this file."));
    }
    if ext == "vhdx" && (full.contains("\\packages\\") || full.contains("wsl")) {
        return Some(
            tr!("这是 WSL（Windows 里的 Linux）的虚拟磁盘：里面的 Linux 系统和文件都在这个文件里。", "This is a WSL (Linux on Windows) virtual disk: the Linux system and its files are all in this file."),
        );
    }
    match ext.as_str() {
        "vhdx" | "vhd" | "vmdk" | "vdi" | "qcow2" => {
            Some(tr!("这是虚拟机的硬盘文件：虚拟机里的系统和文件都在这个文件里。", "This is a virtual machine's disk: the system and files inside the virtual machine are all in this file."))
        }
        "pst" => Some(tr!("这是 Outlook 的邮件存档：存在本机的邮件都在里面，可能没有别的备份。", "This is an Outlook mail archive: mail kept on this computer is in it, possibly with no other copy.")),
        "ost" => Some(tr!("这是 Outlook 的邮件缓存：Outlook 开着的时候移不走，移走后会重新下载。", "This is Outlook's mail cache: it cannot be moved while Outlook is open, and is downloaded again after moving.")),
        _ => None,
    }
}

fn modified_ms(meta: &std::fs::Metadata) -> Option<i64> {
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// Look at `path` on the disk now, for the confirmation.
pub fn preview(path: &Path, roots: &[String], protected: &Protected) -> Preview {
    let meta = std::fs::symlink_metadata(path);
    let is_dir = meta.as_ref().is_ok_and(|m| m.is_dir());
    let mut refusal_now = refusal(path, roots, protected);
    match &meta {
        Err(_) if refusal_now.is_none() => {
            refusal_now = Some(tr!("它已经不在了。", "It is not there any more.").to_string())
        }
        Ok(m) if m.file_type().is_symlink() && refusal_now.is_none() => {
            refusal_now = Some(
                tr!(
                    "这是一个链接，DiskDrift 不移动链接。",
                    "This is a link; DiskDrift does not move links."
                )
                .to_string(),
            );
        }
        Ok(_) if refusal_now.is_none() && !reaches_itself(path) => {
            refusal_now = Some(
                tr!(
                    "这个位置要经过一个链接才能到，DiskDrift 不移动它。",
                    "This place is reached through a link; DiskDrift does not move it."
                )
                .to_string(),
            );
        }
        _ => {}
    }
    let file_meta = meta.as_ref().ok().filter(|m| m.is_file());
    let modified = meta.as_ref().ok().and_then(modified_ms);
    Preview {
        path: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned()),
        dir: path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        is_dir,
        size_bytes: file_meta.map(|m| m.len()),
        modified_at: modified.map(rfc3339_utc),
        modified_ms: modified,
        identity: meta.as_ref().ok().and_then(|_| imp::identity(path)),
        warning: warning_for(path, is_dir),
        refusal: refusal_now,
    }
}

/// What the user saw in the confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub is_dir: bool,
    pub identity: Option<String>,
    /// A file's size and time; a directory's are not compared (its time
    /// moves whenever something in it changes).
    pub size_bytes: Option<u64>,
    pub modified_ms: Option<i64>,
    /// How big it is, as far as known (a directory's from the snapshot), for
    /// whether the Recycle Bin can take it.
    pub bytes: Option<u64>,
}

/// How moving ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It is in the Recycle Bin.
    Moved,
    /// It is still there: the user said no when Windows asked.
    Kept,
    /// It is gone from its place, and the Recycle Bin could not be seen to
    /// get it: never reported as restorable.
    Unclear,
}

/// Move `path` to the Recycle Bin after checking it again. `window` is the
/// app window's handle, as a number, for Windows' own question.
pub fn move_to_recycle_bin(
    path: &Path,
    roots: &[String],
    protected: &Protected,
    seen: &Seen,
    window: isize,
) -> Result<Outcome, String> {
    move_checked(path, roots, protected, seen, imp::bin_refusal, |path| {
        imp::recycle(path, window)
    })
}

/// [`move_to_recycle_bin`] with the system's parts given: whether the
/// Recycle Bin would take an item, and the move itself (stand-ins in tests).
fn move_checked(
    path: &Path,
    roots: &[String],
    protected: &Protected,
    seen: &Seen,
    bin_refusal: impl FnOnce(&Path, Option<u64>) -> Option<String>,
    recycle: impl FnOnce(&Path) -> Result<Outcome, String>,
) -> Result<Outcome, String> {
    let now = preview(path, roots, protected);
    if let Some(why) = now.refusal {
        return Err(why);
    }
    let changed = || {
        tr!(
            "它和刚才确认的不一样了，请重新确认一次。",
            "It is no longer what you confirmed. Please confirm again."
        )
        .to_string()
    };
    if now.is_dir != seen.is_dir {
        return Err(changed());
    }
    if seen.identity.is_some() && now.identity != seen.identity {
        return Err(changed());
    }
    if !now.is_dir && (now.size_bytes != seen.size_bytes || now.modified_ms != seen.modified_ms) {
        return Err(tr!(
            "这个文件刚刚变过了，请重新确认一次。",
            "This file has just changed. Please confirm again."
        )
        .to_string());
    }
    let bytes = if now.is_dir {
        seen.bytes
    } else {
        now.size_bytes
    };
    if let Some(why) = bin_refusal(path, bytes) {
        return Err(why);
    }
    recycle(path)
}

/// Show `path` selected in File Explorer.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || std::fs::symlink_metadata(path).is_err() {
        return Err(tr!(
            format!("它现在不在了：{}", path.display()),
            format!("It is not there now: {}", path.display())
        ));
    }
    imp::show(path)
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn identity(_path: &Path) -> Option<String> {
        None
    }

    pub fn bin_refusal(_path: &Path, _bytes: Option<u64>) -> Option<String> {
        None
    }

    pub fn recycle(_path: &Path, _window: isize) -> Result<Outcome, String> {
        Err(tr!(
            "移到回收站只在 Windows 上可用。",
            "Moving to the Recycle Bin works on Windows only."
        )
        .to_string())
    }

    pub fn show(path: &Path) -> Result<(), String> {
        let dir = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;

    use super::*;

    #[repr(C)]
    struct FileOp {
        window: *mut c_void,
        func: u32,
        from: *const u16,
        to: *const u16,
        flags: u16,
        aborted: i32,
        name_mappings: *mut c_void,
        progress_title: *const u16,
    }

    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    /// SHQUERYRBINFO: what is in a drive's Recycle Bin.
    #[repr(C)]
    struct BinInfo {
        size: u32,
        bytes: i64,
        items: i64,
    }

    /// BY_HANDLE_FILE_INFORMATION.
    #[repr(C)]
    #[derive(Default)]
    struct FileInfo {
        attributes: u32,
        created: [u32; 2],
        accessed: [u32; 2],
        written: [u32; 2],
        volume_serial: u32,
        size_high: u32,
        size_low: u32,
        links: u32,
        index_high: u32,
        index_low: u32,
    }

    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const DRIVE_FIXED: u32 = 3;
    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(op: *mut FileOp) -> i32;
        fn SHQueryRecycleBinW(root: *const u16, info: *mut BinInfo) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn GetFileInformationByHandle(file: *mut c_void, info: *mut FileInfo) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetVolumePathNameW(path: *const u16, root: *mut u16, length: u32) -> i32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeNameForVolumeMountPointW(root: *const u16, name: *mut u16, length: u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            length: *mut u32,
        ) -> i32;
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain([0]).collect()
    }

    fn from_wide(buffer: &[u16]) -> String {
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    /// The volume serial and file index: which file or directory this is,
    /// whatever its name. A link is not followed.
    pub fn identity(path: &Path) -> Option<String> {
        let name = wide(path.as_os_str());
        // SAFETY: `name` is NUL-terminated and outlives the call; the
        // handle is closed below.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_ALL,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if handle.is_null() || handle as isize == -1 {
            return None;
        }
        let mut info = FileInfo::default();
        // SAFETY: a valid handle and a properly sized structure.
        let read = unsafe { GetFileInformationByHandle(handle, &mut info) };
        // SAFETY: the handle came from CreateFileW above.
        unsafe { CloseHandle(handle) };
        (read != 0).then(|| {
            format!(
                "{:08x}-{:08x}{:08x}",
                info.volume_serial, info.index_high, info.index_low
            )
        })
    }

    /// The root of the volume holding `path` (`D:\`, or a mount point).
    fn volume_root(path: &Path) -> Option<Vec<u16>> {
        let name = wide(path.as_os_str());
        let mut root = vec![0u16; 1024];
        // SAFETY: both buffers are valid for the lengths given.
        let ok = unsafe { GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
        if ok == 0 {
            return None;
        }
        let end = root.iter().position(|&c| c == 0)?;
        root.truncate(end + 1);
        Some(root)
    }

    /// A DWORD of this volume's Recycle Bin settings, when set.
    fn bin_setting(root: &[u16], value: &str) -> Option<u32> {
        let mut name = vec![0u16; 64];
        // SAFETY: `root` is NUL-terminated; `name` is valid for its length.
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
        };
        if ok == 0 {
            return None;
        }
        let volume = from_wide(&name);
        let guid = &volume[volume.find('{')?..=volume.find('}')?];
        let subkey = wide(std::ffi::OsStr::new(&format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}"
        )));
        let value = wide(std::ffi::OsStr::new(value));
        let mut data: u32 = 0;
        let mut length = std::mem::size_of::<u32>() as u32;
        // SAFETY: the strings are NUL-terminated; `data` holds a DWORD.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut length,
            )
        };
        (status == 0).then_some(data)
    }

    /// Why the Recycle Bin of the item's drive would not take it, when it
    /// would not: Windows would delete it for good instead.
    pub fn bin_refusal(path: &Path, bytes: Option<u64>) -> Option<String> {
        let Some(root) = volume_root(path) else {
            return Some(
                tr!(
                    "认不出它在哪个盘上，没法确定能放进回收站。",
                    "Cannot tell which drive it is on, so cannot be sure the Recycle Bin takes it."
                )
                .to_string(),
            );
        };
        // SAFETY: `root` is NUL-terminated.
        if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
            return Some(
                tr!(
                    "这个盘没有回收站，移走就等于永久删除，DiskDrift 不这样做。",
                    "This drive has no Recycle Bin: moving it away would delete it for good, which DiskDrift does not do."
                )
                .to_string(),
            );
        }
        if bin_setting(&root, "NukeOnDelete") == Some(1) {
            return Some(
                tr!(
                    "这个盘的回收站设置成了删除时不放进回收站，DiskDrift 不会永久删除。",
                    "This drive's Recycle Bin is set to delete at once; DiskDrift does not delete for good."
                )
                .to_string(),
            );
        }
        if let (Some(limit), Some(bytes)) = (bin_setting(&root, "MaxCapacity"), bytes) {
            if bytes > u64::from(limit) * 1024 * 1024 {
                return Some(
                    tr!(
                        "它比这个盘的回收站能放的还大，放进去就会被永久删除，DiskDrift 不这样做。",
                        "It is bigger than this drive's Recycle Bin can hold, so it would be deleted for good, which DiskDrift does not do."
                    )
                    .to_string(),
                );
            }
        }
        None
    }

    /// How many items the Recycle Bin of the volume at `root` holds.
    fn bin_items(root: &[u16]) -> Option<i64> {
        let mut info = BinInfo {
            size: std::mem::size_of::<BinInfo>() as u32,
            bytes: 0,
            items: 0,
        };
        // SAFETY: `root` is NUL-terminated; `info` carries its own size.
        let status = unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) };
        (status == 0).then_some(info.items)
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
        fn CoUninitialize();
    }

    pub fn recycle(path: &Path, window: isize) -> Result<Outcome, String> {
        let text = path.as_os_str();
        let plain = text.to_string_lossy();
        if plain.starts_with(r"\\?\") {
            return Err(tr!(
                "这个路径太长，Windows 的回收站处理不了。",
                "This path is too long for the Windows Recycle Bin."
            )
            .to_string());
        }
        // Double NUL-terminated, as the shell wants a list of names.
        let from: Vec<u16> = text.encode_wide().chain([0, 0]).collect();
        let root = volume_root(path);
        let before = root.as_deref().and_then(bin_items);
        let path = path.to_path_buf();
        // Its own thread, set up for the shell's COM objects.
        std::thread::spawn(move || {
            // SAFETY: initialised and uninitialised on this thread only.
            let com = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
            let mut op = FileOp {
                window: window as *mut c_void,
                func: FO_DELETE,
                from: from.as_ptr(),
                to: std::ptr::null(),
                flags: FOF_ALLOWUNDO
                    | FOF_NOCONFIRMATION
                    | FOF_SILENT
                    | FOF_NOERRORUI
                    | FOF_WANTNUKEWARNING,
                aborted: 0,
                name_mappings: std::ptr::null_mut(),
                progress_title: std::ptr::null(),
            };
            // SAFETY: `from` is a double NUL-terminated list that outlives
            // the call; the other pointers are null.
            let code = unsafe { SHFileOperationW(&mut op) };
            if com >= 0 {
                // SAFETY: matches the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
            if code != 0 {
                return Err(tr!(format!("没能移到回收站（{code:#x}），可能有程序正在用它。"), format!("Could not move it to the Recycle Bin ({code:#x}); a program may be using it.")));
            }
            if op.aborted != 0 || path.symlink_metadata().is_ok() {
                return Ok(Outcome::Kept);
            }
            // Gone from its place: "moved" only if the Recycle Bin got it.
            let after = root.as_deref().and_then(bin_items);
            match (before, after) {
                (Some(before), Some(after)) if after > before => Ok(Outcome::Moved),
                _ => Ok(Outcome::Unclear),
            }
        })
        .join()
        .map_err(|_| tr!("移到回收站时出错了。", "Something went wrong moving it to the Recycle Bin.").to_string())?
    }

    pub fn show(path: &Path) -> Result<(), String> {
        // `/select,"<path>"` must reach Explorer as written: one raw argument.
        let quoted = format!("/select,\"{}\"", path.display());
        std::process::Command::new("explorer")
            .raw_arg(quoted)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                tr!(
                    format!("打不开资源管理器：{e}"),
                    format!("Could not open File Explorer: {e}")
                )
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_file_operation_struct_has_the_size_windows_expects() {
            let expected = if cfg!(target_pointer_width = "64") {
                56
            } else {
                30
            };
            assert_eq!(std::mem::size_of::<FileOp>(), expected);
        }

        #[test]
        fn the_structures_have_the_sizes_windows_expects() {
            assert_eq!(std::mem::size_of::<FileInfo>(), 52);
            if cfg!(target_pointer_width = "64") {
                assert_eq!(std::mem::size_of::<BinInfo>(), 24);
            }
        }

        #[test]
        fn an_item_keeps_its_identity_and_another_in_its_place_does_not() {
            let td = tempfile::TempDir::new().unwrap();
            let file = td.path().join("a.bin");
            std::fs::write(&file, b"one").unwrap();
            let first = identity(&file).unwrap();
            std::fs::write(&file, b"changed in place").unwrap();
            assert_eq!(identity(&file).unwrap(), first, "same file, new content");
            std::fs::remove_file(&file).unwrap();
            std::fs::write(&file, b"one").unwrap();
            assert_ne!(
                identity(&file).unwrap(),
                first,
                "a new file of the same name"
            );
            let dir = td.path().join("d");
            std::fs::create_dir(&dir).unwrap();
            assert!(identity(&dir).is_some(), "directories too");
            assert_eq!(identity(&td.path().join("missing")), None);
        }

        #[test]
        fn a_temporary_folder_on_a_fixed_drive_can_go_to_the_recycle_bin() {
            // Reads the drive type and the Recycle Bin settings only.
            let td = tempfile::TempDir::new().unwrap();
            assert!(volume_root(td.path()).is_some());
            let small = bin_refusal(td.path(), Some(1));
            // A machine set to delete at once would refuse: say so, then.
            if let Some(why) = small {
                assert!(
                    why.contains("回收站") || why.contains("Recycle Bin"),
                    "{why}"
                );
            }
            assert!(
                bin_refusal(td.path(), Some(u64::MAX)).is_some()
                    || bin_setting(&volume_root(td.path()).unwrap(), "MaxCapacity").is_none()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> Vec<String> {
        vec![r"C:\".to_string(), r"D:\Projects".to_string()]
    }

    fn protected() -> Protected {
        Protected {
            data_dir: PathBuf::from(r"C:\Users\lin\AppData\Roaming\diskdrift"),
            system: vec![
                PathBuf::from(r"C:\Windows"),
                PathBuf::from(r"C:\Program Files"),
            ],
            users: Some(PathBuf::from(r"C:\Users")),
        }
    }

    fn why(path: &str) -> Option<String> {
        refusal(Path::new(path), &roots(), &protected())
    }

    #[test]
    #[cfg(windows)]
    fn what_may_not_be_moved() {
        assert_eq!(
            why(r"E:\stuff\a.bin").as_deref(),
            Some(tr!(
                "只能移走追踪的目录里的东西。",
                "Only things inside a tracked folder can be moved."
            ))
        );
        assert_eq!(
            why(r"D:\Projects").as_deref(),
            Some(tr!(
                "这是追踪的目录本身。",
                "This is the tracked folder itself."
            ))
        );
        assert_eq!(
            why(r"C:\").as_deref(),
            Some(tr!(
                "这是追踪的目录本身。",
                "This is the tracked folder itself."
            ))
        );
        assert_eq!(
            why(r"C:\pagefile.sys").as_deref(),
            Some(tr!("这是系统文件。", "This is a system file."))
        );
        assert_eq!(
            why(r"C:\$Recycle.Bin\S-1-5\x").as_deref(),
            Some(tr!("这是系统文件。", "This is a system file."))
        );
        assert!(why(r"C:\Windows\System32\drivers")
            .unwrap()
            .contains("系统文件夹"));
        assert!(why(r"c:\program files\app\big.dat")
            .unwrap()
            .contains("系统文件夹"));
        assert_eq!(
            why(r"C:\Users\lin").as_deref(),
            Some(tr!("这是用户文件夹本身。", "This is a user folder itself."))
        );
        assert_eq!(
            why(r"C:\Users").as_deref(),
            Some(tr!("这是用户文件夹本身。", "This is a user folder itself."))
        );
        assert_eq!(
            why(r"C:\Users\lin\AppData").as_deref(),
            Some(tr!(
                "DiskDrift 的数据在这里面。",
                "DiskDrift's own data is in here."
            ))
        );
        assert_eq!(
            why(r"C:\Users\lin\AppData\Roaming\diskdrift").as_deref(),
            Some(tr!(
                "DiskDrift 的数据在这里面。",
                "DiskDrift's own data is in here."
            ))
        );
        // Things that may go.
        assert_eq!(why(r"C:\Users\lin\Downloads\setup.exe"), None);
        assert_eq!(why(r"C:\Users\lin\AppData\Local\Temp"), None);
        assert_eq!(why(r"D:\Projects\old\node_modules"), None);
    }

    #[test]
    #[cfg(windows)]
    fn a_folder_holding_a_tracked_root_or_inside_the_data_stays() {
        let roots = vec![
            r"Q:\Archive".to_string(),
            r"Q:\Archive\Projects\Art".to_string(),
        ];
        let protected = Protected {
            data_dir: PathBuf::from(r"Q:\Archive\Data"),
            ..Protected::default()
        };
        let why = |p: &str| refusal(Path::new(p), &roots, &protected);
        assert_eq!(
            why(r"Q:\Archive\Projects").as_deref(),
            Some(tr!(
                "这里面有另一个追踪的目录。",
                "Another tracked folder is inside it."
            ))
        );
        assert!(why(r"Q:\archive\projects").is_some(), "whatever the case");
        assert!(why(r"Q:\Archive\Projects\Art").is_some(), "the root itself");
        assert_eq!(
            why(r"Q:\Archive\Data\diskdrift.db").as_deref(),
            Some(tr!(
                "这是 DiskDrift 自己的数据。",
                "This is DiskDrift's own data."
            ))
        );
        assert!(why(r"Q:\Archive\Data").is_some());
        // Neighbours are not caught: a name that only starts the same.
        assert_eq!(why(r"Q:\Archive\Projects2"), None);
        assert_eq!(why(r"Q:\Archive\Projects\Art2\x.bin"), None);
        assert_eq!(why(r"Q:\Archive\Database\x.bin"), None);
        assert_eq!(
            why(r"Q:\Archive\Projects\Art\big.psd"),
            None,
            "inside a root is fine"
        );
    }

    #[test]
    fn warnings_for_items_people_regret_moving() {
        let w = |p: &str, dir: bool| warning_for(Path::new(p), dir);
        assert!(w(
            r"C:\Users\lin\AppData\Local\Docker\wsl\disks\ext4.vhdx",
            false
        )
        .unwrap()
        .contains("Docker"));
        assert!(w(r"C:\Users\lin\AppData\Local\Packages\CanonicalGroupLimited.Ubuntu\LocalState\ext4.vhdx", false).unwrap().contains("WSL"));
        assert!(w(r"D:\VMs\win11.vmdk", false).unwrap().contains("虚拟机"));
        assert!(w(r"C:\Users\lin\Documents\Outlook\archive.pst", false)
            .unwrap()
            .contains("存档"));
        assert!(w(r"D:\Projects\app\.git", true).unwrap().contains("Git"));
        assert!(w(r"C:\Users\lin\AppData\Local\Docker", true)
            .unwrap()
            .contains("Docker"));
        assert_eq!(w(r"C:\Users\lin\Downloads\setup.exe", false), None);
        assert_eq!(w(r"D:\Projects\app\node_modules", true), None);
    }

    /// What a confirmation of `preview` hands back.
    fn seen_of(preview: &Preview, bytes: Option<u64>) -> Seen {
        Seen {
            is_dir: preview.is_dir,
            identity: preview.identity.clone(),
            size_bytes: preview.size_bytes,
            modified_ms: preview.modified_ms,
            bytes,
        }
    }

    /// Moves with stand-ins for the system: the Recycle Bin takes anything,
    /// and the move is only recorded. Returns the result and whether the
    /// move was asked for.
    fn try_move(path: &Path, roots: &[String], seen: &Seen) -> (Result<Outcome, String>, bool) {
        let asked = std::cell::Cell::new(false);
        let result = move_checked(
            path,
            roots,
            &Protected::default(),
            seen,
            |_, _| None,
            |_| {
                asked.set(true);
                Ok(Outcome::Moved)
            },
        );
        (result, asked.get())
    }

    #[test]
    fn a_file_replaced_by_a_directory_is_not_moved() {
        let td = tempfile::TempDir::new().unwrap();
        let item = td.path().join("fixture");
        std::fs::write(&item, b"fixture").unwrap();
        let roots = vec![td.path().to_string_lossy().into_owned()];
        let before = preview(&item, &roots, &Protected::default());
        assert_eq!(
            (before.size_bytes, before.refusal.as_deref()),
            (Some(7), None)
        );
        let seen = seen_of(&before, before.size_bytes);

        std::fs::rename(&item, td.path().join("saved-fixture")).unwrap();
        std::fs::create_dir(&item).unwrap();
        let (result, asked) = try_move(&item, &roots, &seen);
        assert!(result.unwrap_err().contains("不一样"));
        assert!(
            !asked,
            "the move was asked for a directory confirmed as a file"
        );
        assert!(item.is_dir());
    }

    #[test]
    #[cfg(windows)]
    fn a_directory_replaced_by_another_is_not_moved_and_a_stable_one_is() {
        let td = tempfile::TempDir::new().unwrap();
        let dir = td.path().join("cache");
        std::fs::create_dir(&dir).unwrap();
        let roots = vec![td.path().to_string_lossy().into_owned()];
        let seen = seen_of(&preview(&dir, &roots, &Protected::default()), Some(10));
        assert!(seen.identity.is_some());

        // Its content changes: still the directory confirmed.
        std::fs::write(dir.join("new.bin"), b"x").unwrap();
        let (result, asked) = try_move(&dir, &roots, &seen);
        assert_eq!(result, Ok(Outcome::Moved));
        assert!(asked);

        // Another directory of the same name in its place.
        std::fs::rename(&dir, td.path().join("old-cache")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        let (result, asked) = try_move(&dir, &roots, &seen);
        assert!(result.unwrap_err().contains("不一样"));
        assert!(!asked);
    }

    #[test]
    fn what_the_recycle_bin_would_not_take_is_not_moved() {
        let td = tempfile::TempDir::new().unwrap();
        let file = td.path().join("huge.bin");
        std::fs::write(&file, b"0123456789").unwrap();
        let roots = vec![td.path().to_string_lossy().into_owned()];
        let seen = seen_of(&preview(&file, &roots, &Protected::default()), None);
        let asked = std::cell::Cell::new(false);
        let checked_bytes = std::cell::Cell::new(None);
        let result = move_checked(
            &file,
            &roots,
            &Protected::default(),
            &seen,
            |_, bytes| {
                checked_bytes.set(bytes);
                Some("too big".to_string())
            },
            |_| {
                asked.set(true);
                Ok(Outcome::Moved)
            },
        );
        assert_eq!(result, Err("too big".to_string()));
        assert_eq!(
            checked_bytes.get(),
            Some(10),
            "a file is measured on the disk"
        );
        assert!(!asked.get());
        assert!(file.exists());
    }

    #[test]
    #[cfg(windows)]
    fn a_path_through_a_junction_is_refused() {
        let td = tempfile::TempDir::new().unwrap();
        let root = td.path().join("root");
        let elsewhere = td.path().join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("x.bin"), b"x").unwrap();
        let link = root.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let roots = vec![root.to_string_lossy().into_owned()];
        let none = Protected::default();
        assert!(preview(&link, &roots, &none)
            .refusal
            .unwrap()
            .contains("链接"));
        let through = preview(&link.join("x.bin"), &roots, &none);
        assert!(
            through.refusal.unwrap().contains("链接"),
            "the junction leads elsewhere"
        );
        // A plain path in the same root is fine.
        std::fs::write(root.join("plain.bin"), b"p").unwrap();
        assert_eq!(
            preview(&root.join("plain.bin"), &roots, &none).refusal,
            None
        );
    }

    #[test]
    #[cfg(windows)]
    fn a_short_name_on_the_way_is_not_a_link() {
        // GitHub's runners keep TEMP under an 8.3 name (RUNNER~1).
        let td = tempfile::TempDir::new().unwrap();
        let long = td.path().join("AFolderWithALongName");
        std::fs::create_dir_all(&long).unwrap();
        std::fs::write(long.join("x.bin"), b"x").unwrap();
        let out = std::process::Command::new("cmd")
            .args(["/C", "for", "%I", "in"])
            .arg(format!("(\"{}\")", long.display()))
            .args(["do", "@echo", "%~sI"])
            .output()
            .unwrap();
        let short = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let roots = vec![td.path().to_string_lossy().into_owned()];
        let through_short = Path::new(&short).join("x.bin");
        if through_short.exists() {
            let preview = preview(&through_short, &roots, &Protected::default());
            assert!(
                preview
                    .refusal
                    .as_deref()
                    .is_none_or(|why| !why.contains("链接")),
                "{short}: {:?}",
                preview.refusal
            );
        }
    }

    #[test]
    fn a_changed_or_missing_file_is_not_moved() {
        let td = tempfile::TempDir::new().unwrap();
        let file = td.path().join("big.bin");
        std::fs::write(&file, vec![1u8; 10]).unwrap();
        let roots = vec![td.path().to_string_lossy().into_owned()];
        let none = Protected::default();
        let seen = preview(&file, &roots, &none);
        assert_eq!((seen.size_bytes, seen.refusal.as_deref()), (Some(10), None));
        assert!(!seen.is_dir);

        std::fs::write(&file, vec![1u8; 11]).unwrap();
        let stale = seen_of(&seen, seen.size_bytes);
        let (result, asked) = try_move(&file, &roots, &stale);
        assert!(result.unwrap_err().contains("变过"));
        assert!(!asked);
        assert!(file.exists());

        let gone = td.path().join("gone.bin");
        assert_eq!(
            preview(&gone, &roots, &none).refusal.as_deref(),
            Some(tr!("它已经不在了。", "It is not there any more."))
        );
    }
}
