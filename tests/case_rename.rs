//! A directory renamed only in letter case (`Cache` → `cache`) is the same
//! directory on Windows, where folders are case-insensitive. `diff`, `top`,
//! `inspect` and `history` must not report it as one directory vanishing and
//! another of the same size appearing. Elsewhere names are case-sensitive, so
//! these tests are Windows-only.
#![cfg(windows)]

use std::fs;
use std::process::Command;

use diskdrift::diff;
use diskdrift::storage::models::{EntryToWrite, NewSnapshot};
use diskdrift::storage::Storage;
use tempfile::TempDir;

fn run_json(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_diskdrift"))
        .args(args)
        .output()
        .expect("binary runs");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON on stdout")
}

#[test]
fn case_only_rename_is_not_growth_in_any_command() {
    let td = TempDir::new().unwrap();
    let root = td.path().join("root");
    let data = td.path().join("data");
    fs::create_dir_all(root.join("Cache").join("sub")).unwrap();
    fs::write(root.join("Cache").join("sub").join("a.bin"), vec![1u8; 40]).unwrap();
    fs::write(root.join("Cache").join("b.bin"), vec![1u8; 60]).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    fs::write(root.join("other").join("c.bin"), vec![1u8; 10]).unwrap();
    let (root_s, data_s) = (root.to_str().unwrap(), data.to_str().unwrap());

    run_json(&["--data-dir", data_s, "snapshot", root_s, "--json"]);
    fs::rename(root.join("Cache"), root.join("cache")).unwrap();
    // A real change elsewhere, so the comparison is not trivially empty.
    fs::write(root.join("other").join("d.bin"), vec![1u8; 5]).unwrap();
    run_json(&["--data-dir", data_s, "snapshot", root_s, "--json"]);

    let d = run_json(&["--data-dir", data_s, "diff", "--json"]);
    assert_eq!(d["delta_bytes"], 5, "{d}");
    assert_eq!(d["grew"].as_array().unwrap().len(), 1, "only other/: {d}");
    assert!(d["grew"][0]["path"].as_str().unwrap().ends_with("other"));
    assert_eq!(d["shrank"], serde_json::json!([]), "{d}");

    let t = run_json(&["--data-dir", data_s, "top", "--json"]);
    assert_eq!(t["entries"].as_array().unwrap().len(), 1, "{t}");

    let cache = root.join("cache");
    let i = run_json(&[
        "--data-dir",
        data_s,
        "inspect",
        cache.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(i["target_delta_bytes"], 0, "{i}");
    assert_eq!(i["contributors"], serde_json::json!([]), "{i}");

    for spelling in ["cache", "Cache"] {
        let target = root.join(spelling);
        let h = run_json(&[
            "--data-dir",
            data_s,
            "history",
            target.to_str().unwrap(),
            "--json",
        ]);
        let sizes: Vec<u64> = h["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["size_bytes"].as_u64().unwrap())
            .collect();
        assert_eq!(sizes, vec![100, 100], "history {spelling}: {h}");
    }
}

fn save(storage: &mut Storage, created_ms: i64, entries: &[(&str, u64)]) -> i64 {
    storage
        .save_snapshot(&NewSnapshot {
            created_at_ms: created_ms,
            root_path: "R".to_string(),
            total_size: entries.iter().map(|e| e.1).sum(),
            file_count: 1,
            dir_count: 0,
            scan_duration_ms: 1,
            skipped_count: 0,
            entries: entries
                .iter()
                .map(|(path, size)| EntryToWrite {
                    path: path.to_string(),
                    size: *size,
                    file_count: 1,
                    dir_count: 0,
                })
                .collect(),
        })
        .unwrap()
}

#[test]
fn names_differing_only_in_case_within_one_snapshot_stay_apart() {
    // A case-sensitive folder can hold `Foo` and `foo` side by side; each
    // keeps its own numbers.
    let td = TempDir::new().unwrap();
    let mut storage = Storage::init(td.path()).unwrap();
    let before = save(
        &mut storage,
        1_000,
        &[("R", 30), ("R\\Foo", 10), ("R\\foo", 20)],
    );
    let after = save(
        &mut storage,
        2_000,
        &[("R", 35), ("R\\Foo", 15), ("R\\foo", 20)],
    );
    let b = storage.get_snapshot(before).unwrap().unwrap();
    let a = storage.get_snapshot(after).unwrap().unwrap();

    let d = diff::compute(&storage, &b, &a, "R").unwrap();
    let grew: Vec<(&str, i128)> = d.grew.iter().map(|e| (e.path.as_str(), e.delta)).collect();
    assert_eq!(grew, vec![("R\\Foo", 5)]);
    assert!(d.shrank.is_empty());

    let foo: Vec<u64> = storage
        .get_history_series("R", "R\\foo", 10)
        .unwrap()
        .into_iter()
        .map(|p| p.2)
        .collect();
    assert_eq!(foo, vec![20, 20], "exact spelling wins");
}

/// Audit 06: a name with non-ASCII letters renamed only in case (`Été` →
/// `été`) is one folder too; SQLite's NOCASE folds ASCII only.
#[test]
fn a_non_ascii_name_renamed_only_in_case_keeps_its_history() {
    let td = TempDir::new().unwrap();
    let mut storage = Storage::init(td.path()).unwrap();
    let first = save(&mut storage, 1_000, &[("R", 100), ("R\\Été", 100)]);
    let second = save(&mut storage, 2_000, &[("R", 100), ("R\\été", 100)]);
    for spelling in ["R\\été", "R\\Été", "R\\ÉTÉ"] {
        let sizes: Vec<u64> = storage
            .get_history_series("R", spelling, 10)
            .unwrap()
            .iter()
            .map(|point| point.2)
            .collect();
        assert_eq!(sizes, vec![100, 100], "history of {spelling}");
    }
    let found = storage.get_entry_case_insensitive(first, "R\\été").unwrap();
    assert_eq!(found.map(|e| e.size), Some(100));
    let b = storage.get_snapshot(first).unwrap().unwrap();
    let a = storage.get_snapshot(second).unwrap().unwrap();
    let d = diff::compute(&storage, &b, &a, "R").unwrap();
    assert_eq!(d.total_delta, 0);
    assert!(d.grew.is_empty() && d.shrank.is_empty(), "{d:?}");
    // Other names stay apart: `Etude` is not `Été`.
    let other = storage
        .get_entry_case_insensitive(first, "R\\Etude")
        .unwrap();
    assert!(other.is_none());
}

/// Audit 06: the root itself renamed only in case keeps one history, under
/// the spelling it was first stored with.
#[test]
fn a_root_renamed_only_in_case_keeps_one_history() {
    let td = TempDir::new().unwrap();
    let parent = td.path().join("parent");
    let data = td.path().join("data");
    fs::create_dir_all(parent.join("Shared")).unwrap();
    fs::write(parent.join("Shared").join("a.bin"), vec![1u8; 100]).unwrap();
    let data_s = data.to_str().unwrap();
    run_json(&[
        "--data-dir",
        data_s,
        "snapshot",
        parent.join("Shared").to_str().unwrap(),
        "--json",
    ]);
    fs::rename(parent.join("Shared"), parent.join("shared")).unwrap();
    fs::write(parent.join("shared").join("b.bin"), vec![1u8; 1]).unwrap();
    run_json(&[
        "--data-dir",
        data_s,
        "snapshot",
        parent.join("shared").to_str().unwrap(),
        "--json",
    ]);

    let storage = Storage::open(&data).unwrap();
    let roots = storage.root_paths().unwrap();
    assert_eq!(roots.len(), 1, "{roots:?}");
    assert!(roots[0].ends_with("Shared"), "{roots:?}");
    let d = run_json(&["--data-dir", data_s, "diff", "--json"]);
    assert_eq!(d["delta_bytes"], 1, "{d}");
}
