//! User-facing (Simplified Chinese) wording for library errors.
//!
//! The library's own `Display` text is written for the terminal ("run
//! `diskdrift snapshot <path>` first"); the app needs sentences that make
//! sense next to a button.

use diskdrift::error::DiskDriftError;

/// A sentence the app can show as-is.
pub fn describe(err: &DiskDriftError) -> String {
    match err {
        DiskDriftError::DataDir(_) => {
            "找不到存放数据的位置。可以用环境变量 DISKDRIFT_DATA_DIR 指定一个目录。".to_string()
        }
        DiskDriftError::RootUnavailable { path, reason } => {
            format!("读不了这个目录：{}（{reason}）", path.display())
        }
        DiskDriftError::RootNotADirectory(path) => {
            format!("{} 不是一个目录。", path.display())
        }
        DiskDriftError::RootInsideDataDir(path) => format!(
            "{} 在 DiskDrift 自己的数据目录里，扫描它会把正在变大的数据库也记进去。请换一个目录。",
            path.display()
        ),
        DiskDriftError::Cancelled => "快照已取消，没有保存任何内容。".to_string(),
        DiskDriftError::NotInitialized | DiskDriftError::NoSnapshots => "还没有快照。".to_string(),
        DiskDriftError::BadPolicy(_) => "三个天数要一个比一个大，而且第一个至少是 1。".to_string(),
        DiskDriftError::PruneSafety(detail) => {
            format!("为了安全没有清理：{detail}")
        }
        DiskDriftError::NewerSchema => {
            "这个数据库是更新版本的 DiskDrift 建的，请先升级 DiskDrift。".to_string()
        }
        DiskDriftError::Database(e) => format!("数据库出错：{e}"),
        DiskDriftError::Migration(detail) => format!("数据库升级失败：{detail}"),
        DiskDriftError::CorruptData(detail) => format!("数据库里的内容不对：{detail}"),
        DiskDriftError::Io(e) => format!("读写文件出错：{e}"),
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
