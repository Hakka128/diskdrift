//! DiskDrift desktop app — a thin Tauri shell over the `diskdrift` library.
//!
//! The commands call the library directly (no CLI subprocess, no output
//! parsing) and use the same data directory as the CLI, so both read and
//! write the same database. Nothing here talks to the network.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod choice;
mod drill;
mod messages;
mod overview;
mod snap_layout;
mod snapshots;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use diskdrift::config;
use diskdrift::error::{DiskDriftError, Result as LibResult};
use diskdrift::json::JsonSnapshotReportV1;
use diskdrift::retention::RetentionPolicy;
use diskdrift::since;
use diskdrift::snapshot::service::SnapshotService;
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// How often a running scan reports its progress to the page.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Default)]
struct AppState {
    /// One writer at a time: a snapshot, a clean-up or a compaction. They
    /// would only fight each other for the disk and the database lock.
    writing: Arc<AtomicBool>,
    /// A scan is running (so there is something for `cancel_snapshot` to stop).
    scanning: Arc<AtomicBool>,
    /// Set by `cancel_snapshot`; the running scan checks it before every entry.
    cancel: Arc<AtomicBool>,
}

/// Held for as long as one command writes to the database; released on drop,
/// whichever way the command ends.
struct Writing(Arc<AtomicBool>);

impl Writing {
    fn begin(state: &AppState) -> Result<Self, String> {
        if state.writing.swap(true, Ordering::SeqCst) {
            return Err("正在拍快照、清理或压缩，等它结束再试。".to_string());
        }
        Ok(Self(state.writing.clone()))
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The comparison a page asks for: `since` uses the CLI's `--since` syntax
/// (`24h`, `7d`, `30d`); `pair` is two snapshot ids picked by hand, which win
/// over the window while both still exist for the root.
fn choice_of(since: &str, pair: Option<(i64, i64)>) -> LibResult<choice::Choice> {
    Ok(choice::Choice {
        window: since::parse(since)?,
        pair,
    })
}

/// Everything the Overview page shows.
#[tauri::command(async)]
fn overview(
    root: Option<String>,
    since: String,
    pair: Option<(i64, i64)>,
) -> Result<overview::Overview, String> {
    let build = || -> LibResult<overview::Overview> {
        let choice = choice_of(&since, pair)?;
        let data_dir = config::data_dir(None)?;
        overview::build(&data_dir, root.as_deref(), choice)
    };
    build().map_err(|e| messages::describe(&e))
}

/// Everything the drill-down page shows for `path` (the root when `None`).
/// `None` when there are no snapshots at all.
#[tauri::command(async)]
fn inspect(
    root: Option<String>,
    path: Option<String>,
    since: String,
    pair: Option<(i64, i64)>,
) -> Result<Option<drill::Drill>, String> {
    let build = || -> LibResult<Option<drill::Drill>> {
        let choice = choice_of(&since, pair)?;
        let data_dir = config::data_dir(None)?;
        drill::build(&data_dir, root.as_deref(), path.as_deref(), choice)
    };
    build().map_err(|e| messages::describe(&e))
}

fn retention_policy(recent_days: u32, daily_days: u32, weekly_days: u32) -> RetentionPolicy {
    RetentionPolicy {
        recent_days,
        daily_days,
        weekly_days,
    }
}

/// Everything the snapshots page shows: the root's snapshots and what the
/// three-tier retention policy would clean up. `None` without any snapshot.
#[tauri::command(async)]
fn snapshots(
    root: Option<String>,
    recent_days: u32,
    daily_days: u32,
    weekly_days: u32,
) -> Result<Option<snapshots::SnapshotList>, String> {
    let build = || -> LibResult<Option<snapshots::SnapshotList>> {
        let data_dir = config::data_dir(None)?;
        let policy = retention_policy(recent_days, daily_days, weekly_days);
        snapshots::list(&data_dir, root.as_deref(), policy, now_ms())
    };
    build().map_err(|e| messages::describe(&e))
}

/// Delete the snapshots the policy no longer keeps. `previewed` must be the
/// ids the page showed as "will be cleaned up": if the plan has changed since,
/// nothing is deleted and the page is told to look again. Returns how many
/// snapshots were deleted.
#[tauri::command(async)]
fn clean_up_snapshots(
    state: State<'_, AppState>,
    recent_days: u32,
    daily_days: u32,
    weekly_days: u32,
    previewed: Vec<i64>,
) -> Result<i64, String> {
    let _writing = Writing::begin(&state)?;
    let run = || -> LibResult<snapshots::CleanUp> {
        let data_dir = config::data_dir(None)?;
        let policy = retention_policy(recent_days, daily_days, weekly_days);
        snapshots::clean_up(&data_dir, policy, &previewed, now_ms())
    };
    match run() {
        Ok(snapshots::CleanUp::Removed(count)) => Ok(count),
        Ok(snapshots::CleanUp::Stale) => {
            Err("要清理的快照和刚才预览的不一样了，没有删除任何东西。请再看一遍预览。".to_string())
        }
        Err(e) => Err(messages::describe(&e)),
    }
}

/// Shrink the database file. Can take a while on a large database, so it runs
/// off the main thread.
#[tauri::command]
async fn compact_database(state: State<'_, AppState>) -> Result<snapshots::Compacted, String> {
    let _writing = Writing::begin(&state)?;
    let outcome = tauri::async_runtime::spawn_blocking(|| -> LibResult<snapshots::Compacted> {
        let data_dir = config::data_dir(None)?;
        snapshots::compact(&data_dir)
    })
    .await;
    match outcome {
        Ok(result) => result.map_err(|e| messages::describe(&e)),
        Err(e) => Err(format!("压缩意外中断：{e}")),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Show a directory in the system file manager. Only existing directories
/// are opened; the path is passed as one argument, never through a shell.
#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let dir = PathBuf::from(&path);
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(format!("这个目录现在不存在：{path}"));
    }
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打不开文件管理器：{e}"))
}

/// Record a snapshot of `path` on a background thread. `on_progress` receives
/// the number of entries visited so far; the result is the same document as
/// `diskdrift snapshot --json`, or `None` when `cancel_snapshot` stopped the
/// scan (nothing is stored then).
#[tauri::command]
async fn take_snapshot(
    state: State<'_, AppState>,
    path: String,
    on_progress: Channel<u64>,
) -> Result<Option<JsonSnapshotReportV1>, String> {
    let _writing = Writing::begin(&state)?;
    let scanning = state.scanning.clone();
    scanning.store(true, Ordering::SeqCst);
    let cancel = state.cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        run_snapshot(Path::new(&path), &on_progress, &cancel)
    })
    .await;
    scanning.store(false, Ordering::SeqCst);

    match outcome {
        Ok(Ok(report)) => Ok(Some(report)),
        Ok(Err(DiskDriftError::Cancelled)) => Ok(None),
        Ok(Err(e)) => Err(messages::describe(&e)),
        Err(e) => Err(format!("快照意外中断：{e}")),
    }
}

/// Ask the running scan to stop. It ends within one entry; `take_snapshot`
/// then resolves with `None`. Does nothing when no scan is running.
#[tauri::command]
fn cancel_snapshot(state: State<'_, AppState>) {
    if state.scanning.load(Ordering::SeqCst) {
        state.cancel.store(true, Ordering::SeqCst);
    }
}

fn run_snapshot(
    path: &Path,
    on_progress: &Channel<u64>,
    cancel: &AtomicBool,
) -> LibResult<JsonSnapshotReportV1> {
    let data_dir = config::data_dir(None)?;
    let mut service = SnapshotService::new(data_dir)?;

    let mut last_report = Instant::now();
    let mut report = |visited: u64| {
        // Look at the clock only every few hundred entries.
        if visited.is_multiple_of(256) && last_report.elapsed() >= PROGRESS_INTERVAL {
            last_report = Instant::now();
            // The page may be gone (window closed); the scan still finishes.
            let _ = on_progress.send(visited);
        }
    };
    let outcome = service.run_snapshot_cancellable(path, &mut report, cancel)?;
    Ok(JsonSnapshotReportV1::build(&outcome))
}

/// Let the user pick a folder to track. `None` when the dialog is cancelled.
#[tauri::command]
async fn pick_folder(window: WebviewWindow, start_dir: Option<String>) -> Option<String> {
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("选择要追踪的目录");
    if let Some(dir) = start_dir.filter(|d| Path::new(d).is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    let picked = dialog.blocking_pick_folder()?;
    let path = picked.into_path().ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// The folders the first-run screen offers without opening a dialog.
#[derive(Debug, Serialize)]
struct FirstRunRoots {
    /// The user's home folder.
    home: Option<String>,
    /// The system drive root (`C:\`); Windows only.
    system_drive: Option<String>,
}

#[tauri::command]
fn first_run_roots() -> FirstRunRoots {
    let existing_dir = |path: PathBuf| path.is_dir().then(|| path.to_string_lossy().into_owned());
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .and_then(|home| existing_dir(PathBuf::from(home)));
    let system_drive = if cfg!(windows) {
        std::env::var("SystemDrive")
            .ok()
            .and_then(|drive| existing_dir(PathBuf::from(format!("{drive}\\"))))
    } else {
        None
    };
    FirstRunRoots { home, system_drive }
}

/// The page reports where its maximize button is (CSS pixels, anchored to the
/// window's top-right corner) so the native hit area that brings back the
/// Windows 11 snap-layout flyout can sit exactly on it. Not `async`: it must
/// run on the main thread, which owns the window.
#[tauri::command]
fn set_maximize_button_area(area: snap_layout::ButtonArea) {
    snap_layout::set_button_area(area);
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                snap_layout::attach(&window);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            inspect,
            open_folder,
            snapshots,
            clean_up_snapshots,
            compact_database,
            take_snapshot,
            cancel_snapshot,
            pick_folder,
            first_run_roots,
            set_maximize_button_area
        ])
        .run(tauri::generate_context!())
        .expect("error while running DiskDrift");
}
