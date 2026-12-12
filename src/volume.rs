//! Size and free space of the volume that holds a path.
//!
//! Windows only for now (`GetDiskFreeSpaceExW`, declared here: no extra
//! dependency). Elsewhere [`space_of`] returns `None` and snapshots simply
//! record no volume figures.

use std::path::Path;

pub use crate::storage::models::VolumeSpace;

/// The size and free space of the volume holding `path` (any directory on it).
/// Free space counts every free byte of the volume, not only those quotas
/// leave to the current user. `None` when the system cannot tell.
pub fn space_of(path: &Path) -> Option<VolumeSpace> {
    imp::space_of(path)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::VolumeSpace;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    pub fn space_of(path: &Path) -> Option<VolumeSpace> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut to_caller, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated and outlives the call; the three
        // out-pointers point at live u64s.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut to_caller, &mut total, &mut free) };
        (ok != 0 && total > 0).then_some(VolumeSpace { total, free })
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::VolumeSpace;

    pub fn space_of(_path: &Path) -> Option<VolumeSpace> {
        None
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
}
