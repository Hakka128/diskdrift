//! User-facing wording (Simplified Chinese or English) for library errors.
//!
//! The library's own `Display` text is written for the terminal ("run
//! `diskdrift snapshot <path>` first"); the app needs sentences that make
//! sense next to a button.

use diskdrift::error::DiskDriftError;

use crate::lang::tr;

/// A sentence the app can show as-is.
pub fn describe(err: &DiskDriftError) -> String {
    match err {
        DiskDriftError::DataDir(_) => {
            tr!(
                "找不到存放数据的位置。可以用环境变量 DISKDRIFT_DATA_DIR 指定一个目录。",
                "There is nowhere to keep the data. Set the DISKDRIFT_DATA_DIR environment variable to a folder."
            )
            .to_string()
        }
        DiskDriftError::RootUnavailable { path, reason } => {
            let path = path.display();
            tr!(
                format!("读不了这个目录：{path}（{reason}）"),
                format!("Cannot read this folder: {path} ({reason})")
            )
        }
        DiskDriftError::RootNotADirectory(path) => {
            let path = path.display();
            tr!(format!("{path} 不是一个目录。"), format!("{path} is not a folder."))
        }
        DiskDriftError::RootInsideDataDir(path) => {
            let path = path.display();
            tr!(
                format!("{path} 在 DiskDrift 自己的数据目录里，扫描它会把正在变大的数据库也记进去。请换一个目录。"),
                format!("{path} is inside DiskDrift's own data folder; scanning it would count the growing database too. Please choose another folder.")
            )
        }
        DiskDriftError::Cancelled => tr!(
            "快照已取消，没有保存任何内容。",
            "The snapshot was cancelled; nothing was saved."
        )
        .to_string(),
        DiskDriftError::NotInitialized | DiskDriftError::NoSnapshots => {
            tr!("还没有快照。", "No snapshots yet.").to_string()
        }
        DiskDriftError::BadPolicy(_) => tr!(
            "三个天数要一个比一个大，而且第一个至少是 1。",
            "Each of the three day counts must be larger than the one before, and the first must be at least 1."
        )
        .to_string(),
        DiskDriftError::PruneSafety(detail) => {
            tr!(
                format!("为了安全没有清理：{detail}"),
                format!("Nothing was cleaned up, to be safe: {detail}")
            )
        }
        DiskDriftError::NewerSchema => {
            tr!(
                "这个数据库是更新版本的 DiskDrift 建的，请先升级 DiskDrift。",
                "This database was made by a newer DiskDrift. Please update DiskDrift first."
            )
            .to_string()
        }
        DiskDriftError::Database(e) => tr!(format!("数据库出错：{e}"), format!("Database error: {e}")),
        DiskDriftError::Migration(detail) => tr!(
            format!("数据库升级失败：{detail}"),
            format!("Upgrading the database failed: {detail}")
        ),
        DiskDriftError::CorruptData(detail) => tr!(
            format!("数据库里的内容不对：{detail}"),
            format!("The database holds something wrong: {detail}")
        ),
        DiskDriftError::Io(e) => tr!(
            format!("读写文件出错：{e}"),
            format!("Error reading or writing a file: {e}")
        ),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn names_the_path_that_could_not_be_scanned() {
        let err = DiskDriftError::RootNotADirectory(PathBuf::from("C:\\data\\file.txt"));
        assert_eq!(describe(&err), "C:\\data\\file.txt 不是一个目录。");

        let err = DiskDriftError::RootInsideDataDir(PathBuf::from("C:\\data"));
        assert!(describe(&err).starts_with("C:\\data 在 DiskDrift 自己的数据目录里"));
    }

    #[test]
    fn unmapped_errors_keep_the_library_wording() {
        let err = DiskDriftError::SnapshotNotFound(7);
        assert_eq!(describe(&err), "snapshot 7 not found");
    }
}
