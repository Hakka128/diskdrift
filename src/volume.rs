//! The computer's volumes: which there are, and their size and free space.
//!
//! Windows only for now (`GetDiskFreeSpaceExW` and friends, declared here: no
//! extra dependency). Elsewhere [`space_of`] returns `None`, [`list`] returns
//! nothing, and snapshots simply record no volume figures.

use std::path::{Path, PathBuf};

pub use crate::storage::models::VolumeSpace;

/// What kind of drive a volume is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeKind {
    /// A built-in disk.
    Fixed,
    /// A USB stick, card reader, external drive.
    Removable,
    /// A RAM disk.
    Ram,
}

/// One volume of the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// Where it is mounted, such as `C:\`.
    pub root: PathBuf,
    /// The name it was given, if any.
    pub label: Option<String>,
    pub kind: VolumeKind,
    pub space: VolumeSpace,
    /// Its file system, such as `NTFS` or `exFAT`, when the system tells.
    pub file_system: Option<String>,
}

/// The size and free space of the volume holding `path` (any directory on it).
/// Free space counts every free byte of the volume, not only those quotas
/// leave to the current user. `None` when the system cannot tell.
pub fn space_of(path: &Path) -> Option<VolumeSpace> {
    imp::space_of(path)
}

/// The volumes that can be measured now: local and removable drives with
/// media in them. Network drives are left out on purpose, as asking a
/// disconnected one can hang for many seconds.
pub fn list() -> Vec<Volume> {
    imp::list()
}

/// The drive part of a Windows path, upper-cased: `C:` for `c:\Users\lin`.
/// `None` for a path without a drive letter (a UNC share, a relative path).
pub fn drive_of(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let letter = chars.next()?;
    (letter.is_ascii_alphabetic() && chars.next() == Some(':'))
        .then(|| format!("{}:", letter.to_ascii_uppercase()))
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use super::{Volume, VolumeKind, VolumeSpace};

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_component: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
        fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    /// Run `f` without the "There is no disk in the drive" dialog Windows can
    /// show for an empty card reader.
    fn quietly<T>(f: impl FnOnce() -> T) -> T {
        let mut old = 0;
        // SAFETY: plain flags in, the previous mode out into a live u32.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, &mut old) };
        let result = f();
        // SAFETY: as above; restores the mode the thread had.
        unsafe { SetThreadErrorMode(old, std::ptr::null_mut()) };
        result
    }

    pub fn space_of(path: &Path) -> Option<VolumeSpace> {
        let path = wide(path.as_os_str());
        let (mut to_caller, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `path` is NUL-terminated and outlives the call; the three
        // out-pointers point at live u64s.
        let ok = quietly(|| unsafe {
            GetDiskFreeSpaceExW(path.as_ptr(), &mut to_caller, &mut total, &mut free)
        });
        (ok != 0 && total > 0).then_some(VolumeSpace { total, free })
    }

    /// The volume's label and file system name.
    fn info_of(root: &[u16]) -> (Option<String>, Option<String>) {
        let mut name = [0u16; 261];
        let mut fs_name = [0u16; 261];
        // SAFETY: `root` is NUL-terminated; `name` and `fs_name` are live
        // buffers of the lengths given; the other out-pointers may be null.
        let ok = quietly(|| unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        });
        if ok == 0 {
            return (None, None);
        }
        let text = |buffer: &[u16]| {
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            let value = String::from_utf16_lossy(&buffer[..len]).trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        (text(&name), text(&fs_name))
    }

    pub fn list() -> Vec<Volume> {
        // SAFETY: takes nothing, returns a bit mask.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|bit| mask & (1 << bit) != 0)
            .filter_map(|bit| {
                let root = PathBuf::from(format!("{}:\\", (b'A' + bit) as char));
                let root_wide = wide(root.as_os_str());
                // SAFETY: `root_wide` is NUL-terminated.
                let kind = match unsafe { GetDriveTypeW(root_wide.as_ptr()) } {
                    DRIVE_FIXED => VolumeKind::Fixed,
                    DRIVE_REMOVABLE => VolumeKind::Removable,
                    DRIVE_RAMDISK => VolumeKind::Ram,
                    _ => return None,
                };
                let space = space_of(&root)?;
                let (label, file_system) = info_of(&root_wide);
                Some(Volume {
                    label,
                    root,
                    kind,
                    space,
                    file_system,
                })
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::{Volume, VolumeSpace};

    pub fn space_of(_path: &Path) -> Option<VolumeSpace> {
        None
    }

    pub fn list() -> Vec<Volume> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_volume_of_an_existing_directory_on_windows() {
        let here = std::env::temp_dir();
        let space = space_of(&here);
        if cfg!(windows) {
            let space = space.expect("Windows reports the temp directory's volume");
            assert!(space.total > 0 && space.free <= space.total, "{space:?}");
        } else {
            assert!(space.is_none());
        }
    }

    #[test]
    fn a_missing_path_reports_nothing() {
        let missing = std::env::temp_dir()
            .join("diskdrift-no-such-dir-7f3a")
            .join("x");
        assert!(space_of(&missing).is_none());
    }

    #[test]
    fn the_list_holds_the_temp_directorys_drive_on_windows() {
        let volumes = list();
        if cfg!(windows) {
            let temp = std::env::temp_dir().to_string_lossy().into_owned();
            let drive = drive_of(&temp).expect("the temp directory has a drive letter");
            let found = volumes
                .iter()
                .find(|v| drive_of(&v.root.to_string_lossy()).as_deref() == Some(drive.as_str()))
                .expect("its drive is listed");
            assert!(found.space.total >= found.space.free);
        } else {
            assert!(volumes.is_empty());
        }
    }

    #[test]
    fn drive_letters_are_read_from_windows_paths() {
        assert_eq!(drive_of(r"c:\Users\lin").as_deref(), Some("C:"));
        assert_eq!(drive_of("D:").as_deref(), Some("D:"));
        assert_eq!(drive_of(r"\\server\share"), None);
        assert_eq!(drive_of("relative"), None);
        assert_eq!(drive_of("1:"), None);
        assert_eq!(drive_of(""), None);
    }
}
