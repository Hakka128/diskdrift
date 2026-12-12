//! Moving a file or a directory to the Recycle Bin from the space page.
//!
//! Never a plain delete: the shell's recycle operation is asked to keep the
//! item restorable, and when an item is too big for the Recycle Bin Windows
//! itself asks whether to delete it for good. Before that, DiskDrift refuses
//! anything outside the tracked directories, the tracked directories
//! themselves, whole drives, the system's and programs' folders, users'
//! own folders, anything holding DiskDrift's data, system files and links,
//! and a file that changed since the user looked at it.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use diskdrift::pathutil::{is_under, paths_equal};
use serde::Serialize;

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
/// are the tracked directories.
pub fn refusal(path: &Path, roots: &[String], protected: &Protected) -> Option<String> {
    let under_root = roots.iter().any(|root| is_under(path, Path::new(root)));
    if !under_root {
        return Some("只能移走追踪的目录里的东西。".to_string());
    }
    if roots.iter().any(|root| paths_equal(path, Path::new(root))) {
        return Some("这是追踪的目录本身。".to_string());
    }
    if path.parent().is_none() || path.parent() == Some(Path::new("")) {
        return Some("这是整个盘。".to_string());
    }
    if path.ancestors().any(|at| {
        at.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .is_some_and(|n| SYSTEM_NAMES.contains(&n.as_str()))
    }) {
        return Some("这是系统文件。".to_string());
    }
    if protected.system.iter().any(|dir| is_under(path, dir)) {
        return Some("这是 Windows 或程序的系统文件夹里的东西。".to_string());
    }
    if let Some(users) = &protected.users {
        if paths_equal(path, users) || path.parent().is_some_and(|p| paths_equal(p, users)) {
            return Some("这是用户文件夹本身。".to_string());
        }
    }
    if !protected.data_dir.as_os_str().is_empty() && is_under(&protected.data_dir, path) {
        return Some("DiskDrift 的数据在这里面。".to_string());
    }
    None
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
            ".git" => Some("这是 Git 仓库的全部历史：没有推送到别处的提交都在这里面。"),
            "docker" if full.ends_with("\\appdata\\local\\docker") => {
                Some("这是 Docker Desktop 的数据：Docker 里的镜像、容器和数据都在这里面。")
            }
            "appdata" => Some("这里是各个程序的设置和数据，移走后很多程序要重新设置。"),
            "documents" | "desktop" | "pictures" | "videos" | "music" | "文档" | "桌面"
            | "图片" | "视频" | "音乐" => Some("这里通常是你自己的文件。"),
            _ => None,
        };
    }
    if ext == "vhdx" && full.contains("\\docker\\") {
        return Some("这是 Docker Desktop 的虚拟磁盘：Docker 里的镜像、容器和数据都在这个文件里。");
    }
    if ext == "vhdx" && (full.contains("\\packages\\") || full.contains("wsl")) {
        return Some(
            "这是 WSL（Windows 里的 Linux）的虚拟磁盘：里面的 Linux 系统和文件都在这个文件里。",
        );
    }
    match ext.as_str() {
        "vhdx" | "vhd" | "vmdk" | "vdi" | "qcow2" => {
            Some("这是虚拟机的硬盘文件：虚拟机里的系统和文件都在这个文件里。")
        }
        "pst" => Some("这是 Outlook 的邮件存档：存在本机的邮件都在里面，可能没有别的备份。"),
        "ost" => Some("这是 Outlook 的邮件缓存：Outlook 开着的时候移不走，移走后会重新下载。"),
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
        Err(_) if refusal_now.is_none() => refusal_now = Some("它已经不在了。".to_string()),
        Ok(m) if m.file_type().is_symlink() && refusal_now.is_none() => {
            refusal_now = Some("这是一个链接，DiskDrift 不移动链接。".to_string());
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
        warning: warning_for(path, is_dir),
        refusal: refusal_now,
    }
}

/// What the user saw in the confirmation of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub size_bytes: Option<u64>,
    pub modified_ms: Option<i64>,
}

/// How moving ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Moved,
    /// The user said no when Windows asked (to delete for good an item too
    /// big for the Recycle Bin).
    Kept,
}

/// Move `path` to the Recycle Bin after checking it again. `window` is the
/// app window's handle, as a number, for Windows' own question.
pub fn move_to_recycle_bin(
    path: &Path,
    roots: &[String],
    protected: &Protected,
    seen: Seen,
    window: isize,
) -> Result<Outcome, String> {
    let now = preview(path, roots, protected);
    if let Some(why) = now.refusal {
        return Err(why);
    }
    if !now.is_dir && (now.size_bytes != seen.size_bytes || now.modified_ms != seen.modified_ms) {
        return Err("这个文件刚刚变过了，请重新确认一次。".to_string());
    }
    imp::recycle(path, window)
}

/// Show `path` selected in File Explorer.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || std::fs::symlink_metadata(path).is_err() {
        return Err(format!("它现在不在了：{}", path.display()));
    }
    imp::show(path)
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn recycle(_path: &Path, _window: isize) -> Result<Outcome, String> {
        Err("移到回收站只在 Windows 上可用。".to_string())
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

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(op: *mut FileOp) -> i32;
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
            return Err("这个路径太长，Windows 的回收站处理不了。".to_string());
        }
        // Double NUL-terminated, as the shell wants a list of names.
        let from: Vec<u16> = text.encode_wide().chain([0, 0]).collect();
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
                return Err(format!("没能移到回收站（{code:#x}），可能有程序正在用它。"));
            }
            if op.aborted != 0 || path.exists() {
                return Ok(Outcome::Kept);
            }
            Ok(Outcome::Moved)
        })
        .join()
        .map_err(|_| "移到回收站时出错了。".to_string())?
    }

    pub fn show(path: &Path) -> Result<(), String> {
        // `/select,"<path>"` must reach Explorer as written: one raw argument.
        let quoted = format!("/select,\"{}\"", path.display());
        std::process::Command::new("explorer")
            .raw_arg(quoted)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("打不开资源管理器：{e}"))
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
            Some("只能移走追踪的目录里的东西。")
        );
        assert_eq!(why(r"D:\Projects").as_deref(), Some("这是追踪的目录本身。"));
        assert_eq!(why(r"C:\").as_deref(), Some("这是追踪的目录本身。"));
        assert_eq!(why(r"C:\pagefile.sys").as_deref(), Some("这是系统文件。"));
        assert_eq!(
            why(r"C:\$Recycle.Bin\S-1-5\x").as_deref(),
            Some("这是系统文件。")
        );
        assert!(why(r"C:\Windows\System32\drivers")
            .unwrap()
            .contains("系统文件夹"));
        assert!(why(r"c:\program files\app\big.dat")
            .unwrap()
            .contains("系统文件夹"));
        assert_eq!(
            why(r"C:\Users\lin").as_deref(),
            Some("这是用户文件夹本身。")
        );
        assert_eq!(why(r"C:\Users").as_deref(), Some("这是用户文件夹本身。"));
        assert_eq!(
            why(r"C:\Users\lin\AppData").as_deref(),
            Some("DiskDrift 的数据在这里面。")
        );
        assert_eq!(
            why(r"C:\Users\lin\AppData\Roaming\diskdrift").as_deref(),
            Some("DiskDrift 的数据在这里面。")
        );
        // Things that may go.
        assert_eq!(why(r"C:\Users\lin\Downloads\setup.exe"), None);
        assert_eq!(why(r"C:\Users\lin\AppData\Local\Temp"), None);
        assert_eq!(why(r"D:\Projects\old\node_modules"), None);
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
        let stale = Seen {
            size_bytes: seen.size_bytes,
            modified_ms: seen.modified_ms,
        };
        let err = move_to_recycle_bin(&file, &roots, &none, stale, 0).unwrap_err();
        assert!(err.contains("变过"), "{err}");
        assert!(file.exists());

        let gone = td.path().join("gone.bin");
        assert_eq!(
            preview(&gone, &roots, &none).refusal.as_deref(),
            Some("它已经不在了。")
        );
    }
}
