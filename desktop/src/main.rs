//! DiskDrift desktop app — a thin Tauri shell over the `diskdrift` library.
//!
//! The commands call the library directly (no CLI subprocess, no output
//! parsing) and use the same data directory as the CLI, so both read and
//! write the same database. Nothing here talks to the network.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod messages;
mod overview;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use diskdrift::config;
use diskdrift::error::Result as LibResult;
use diskdrift::json::JsonSnapshotReportV1;
use diskdrift::since;
use diskdrift::snapshot::service::SnapshotService;
use tauri::ipc::Channel;
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// How often a running scan reports its progress to the page.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Default)]
struct AppState {
    /// One scan at a time: a second one would only fight the first for the disk.
    scanning: Arc<AtomicBool>,
}

/// Everything the Overview page shows. `since` uses the CLI's `--since`
/// syntax (`24h`, `7d`, `30d`).
#[tauri::command(async)]
fn overview(root: Option<String>, since: String) -> Result<overview::Overview, String> {
    let build = || -> LibResult<overview::Overview> {
        let window = since::parse(&since)?;
        let data_dir = config::data_dir(None)?;
        overview::build(&data_dir, root.as_deref(), window)
    };
    build().map_err(|e| messages::describe(&e))
}

/// Record a snapshot of `path` on a background thread. `on_progress` receives
/// the number of entries visited so far; the result is the same document as
/// `diskdrift snapshot --json`.
#[tauri::command]
async fn take_snapshot(
    state: State<'_, AppState>,
    path: String,
    on_progress: Channel<u64>,
) -> Result<JsonSnapshotReportV1, String> {
    let scanning = state.scanning.clone();
    if scanning.swap(true, Ordering::SeqCst) {
        return Err("已经有一个快照在进行，等它完成再试。".to_string());
    }
    let outcome =
        tauri::async_runtime::spawn_blocking(move || run_snapshot(Path::new(&path), &on_progress))
            .await;
    scanning.store(false, Ordering::SeqCst);

    match outcome {
        Ok(result) => result.map_err(|e| messages::describe(&e)),
        Err(e) => Err(format!("快照意外中断：{e}")),
    }
}

fn run_snapshot(path: &Path, on_progress: &Channel<u64>) -> LibResult<JsonSnapshotReportV1> {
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
    let outcome = service.run_snapshot(path, &mut report)?;
    Ok(JsonSnapshotReportV1::build(&outcome))
}

/// Let the user pick a folder to track. `None` when the dialog is cancelled.
#[tauri::command]
async fn pick_folder(window: WebviewWindow, start_dir: Option<String>) -> Option<String> {
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("选择要跟踪的目录");
    if let Some(dir) = start_dir.filter(|d| Path::new(d).is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    let picked = dialog.blocking_pick_folder()?;
    let path = picked.into_path().ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// A sensible folder to offer for the very first snapshot: the user's home.
#[tauri::command]
fn suggested_root() -> Option<String> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let home = PathBuf::from(home);
    home.is_dir().then(|| home.to_string_lossy().into_owned())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            overview,
            take_snapshot,
            pick_folder,
            suggested_root
        ])
        .run(tauri::generate_context!())
        .expect("error while running DiskDrift");
}
