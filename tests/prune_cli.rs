//! CLI regressions around clean-up, compaction and `--since`: the preview's
//! apply command, the JSON receipt when applying fails, the size `compact`
//! reports, and non-ASCII duration units.

use std::fs;
use std::path::Path;
use std::process::Command;

use chrono::Utc;
use diskdrift::storage::models::{EntryToWrite, NewSnapshot};
use diskdrift::storage::Storage;
use tempfile::TempDir;

const DAY_MS: i64 = 86_400_000;

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_diskdrift"))
        .args(args)
        .output()
        .expect("binary runs");
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn save(storage: &mut Storage, root: &str, created_ms: i64) -> i64 {
    storage
        .save_snapshot(&NewSnapshot {
            created_at_ms: created_ms,
            root_path: root.to_string(),
            total_size: 5,
            file_count: 1,
            dir_count: 0,
            scan_duration_ms: 1,
            skipped_count: 0,
            entries: vec![EntryToWrite {
                path: format!("{root}/a"),
                size: 5,
                file_count: 1,
                dir_count: 0,
            }],
        })
        .unwrap()
}

/// A database with two snapshots of one root, both ten days old and on the
/// same UTC day, plus a current one. The default policy removes the older of
/// the two; `--recent-days 14` removes nothing.
fn seeded(data: &Path) {
    let mut storage = Storage::init(data).unwrap();
    let now = Utc::now().timestamp_millis();
    let day = (now - 10 * DAY_MS).div_euclid(DAY_MS) * DAY_MS;
    save(&mut storage, "R", day + 3_600_000);
    save(&mut storage, "R", day + 2 * 3_600_000);
    save(&mut storage, "R", now);
}

fn count(data: &Path) -> i64 {
    Storage::open(data).unwrap().count_snapshots().unwrap()
}

#[test]
fn preview_prints_the_command_that_applies_exactly_this_plan() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data dir with spaces");
    seeded(&data);
    let data_s = data.to_str().unwrap();

    let preview = run(&["--data-dir", data_s, "prune", "--recent-days", "5"]);
    assert_eq!(preview.code, Some(0), "stderr: {}", preview.stderr);
    let expected = format!("diskdrift --data-dir \"{data_s}\" prune --recent-days 5 --apply");
    assert!(
        preview.stdout.contains(&expected),
        "missing `{expected}` in:\n{}",
        preview.stdout
    );
    assert!(preview.stdout.contains("Database: "), "{}", preview.stdout);
    assert!(
        preview.stdout.contains("keep all from the last 5 days"),
        "{}",
        preview.stdout
    );
    assert_eq!(count(&data), 3, "a preview deletes nothing");
}

#[test]
fn preview_with_nothing_to_remove_prints_no_command() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data");
    seeded(&data);

    let preview = run(&[
        "--data-dir",
        data.to_str().unwrap(),
        "prune",
        "--recent-days",
        "14",
    ]);
    assert_eq!(preview.code, Some(0), "stderr: {}", preview.stderr);
    assert!(
        preview.stdout.contains("Nothing to remove"),
        "{}",
        preview.stdout
    );
    assert!(!preview.stdout.contains("--apply"), "{}", preview.stdout);
}

#[test]
fn json_apply_that_fails_reports_nothing_and_exits_non_zero() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data");
    seeded(&data);
    Storage::open(&data)
        .unwrap()
        .connection()
        .execute_batch(
            "CREATE TRIGGER block_prune BEFORE DELETE ON snapshots \
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();

    let r = run(&[
        "--data-dir",
        data.to_str().unwrap(),
        "prune",
        "--apply",
        "--json",
    ]);
    assert_eq!(r.code, Some(1), "stderr: {}", r.stderr);
    assert!(
        r.stdout.trim().is_empty(),
        "no receipt on failure: {}",
        r.stdout
    );
    assert!(r.stderr.contains("injected"), "{}", r.stderr);
    assert_eq!(count(&data), 3, "rolled back");
}

#[test]
fn json_apply_that_succeeds_reports_applied() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data");
    seeded(&data);

    let r = run(&[
        "--data-dir",
        data.to_str().unwrap(),
        "prune",
        "--apply",
        "--json",
    ]);
    assert_eq!(r.code, Some(0), "stderr: {}", r.stderr);
    let v: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(v["applied"], true);
    assert_eq!(v["snapshots_remove"], 1);
    assert_eq!(count(&data), 2);
}

#[test]
fn compact_reports_the_size_of_the_file_it_leaves() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data");
    let tree = td.path().join("tree");
    for i in 0..2000 {
        fs::create_dir_all(tree.join(format!("d{i}"))).unwrap();
    }
    let data_s = data.to_str().unwrap();
    let tree_s = tree.to_str().unwrap();
    for _ in 0..3 {
        let r = run(&["--data-dir", data_s, "snapshot", tree_s]);
        assert_eq!(r.code, Some(0), "stderr: {}", r.stderr);
    }
    // Free some pages so VACUUM has something to give back.
    {
        let mut storage = Storage::open(&data).unwrap();
        let ids: Vec<i64> = storage
            .list_snapshots()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect();
        storage.delete_snapshots(&ids[..2]).unwrap();
    }

    let r = run(&["--data-dir", data_s, "compact"]);
    assert_eq!(r.code, Some(0), "stderr: {}", r.stderr);
    let on_disk = fs::metadata(data.join("diskdrift.db")).unwrap().len();
    let expected = format!("after:  {}", diskdrift::output::size::format(on_disk));
    assert!(
        r.stdout.contains(&expected),
        "expected `{expected}` (file is {on_disk} bytes):\n{}",
        r.stdout
    );
}

#[test]
fn since_with_a_non_ascii_unit_is_an_error_not_a_crash() {
    let td = TempDir::new().unwrap();
    let data = td.path().join("data");
    seeded(&data);
    let data_s = data.to_str().unwrap();

    for cmd in ["diff", "top"] {
        let r = run(&["--data-dir", data_s, cmd, "--since", "7天"]);
        assert_eq!(r.code, Some(1), "{cmd}: stderr: {}", r.stderr);
        assert!(!r.stderr.contains("panicked"), "{cmd}: {}", r.stderr);
    }
}
