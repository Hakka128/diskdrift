//! DiskDrift desktop app — a thin Tauri shell over the `diskdrift` library.
//!
//! The commands call the library directly (no CLI subprocess, no output
//! parsing) and use the same data directory as the CLI, so both read and
//! write the same database. Nothing here talks to the network.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auto;
mod choice;
mod clean;
mod drill;
mod drives;
mod fastscan;
mod ipc;
mod lang;
mod lock;
mod messages;
mod overview;
mod recycle;
mod rewind;
mod scheduler;
mod settings;
mod snap_layout;
mod snapshots;
mod space;
mod tray;
mod update;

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
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::lang::tr;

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
    /// A junk clean is running, and `cancel_clean` asks it to stop.
    cleaning: Arc<AtomicBool>,
    clean_cancel: Arc<AtomicBool>,
}

/// Held for as long as one command writes to the database; released on drop,
/// whichever way the command ends. It excludes the app's other commands
/// (the flag) and other DiskDrift processes, such as the scheduled snapshot
/// run (the lock file).
struct Writing {
    flag: Arc<AtomicBool>,
    _lock: lock::WriterLock,
}

impl Writing {
    fn begin(state: &AppState) -> Result<Self, String> {
        if state.writing.swap(true, Ordering::SeqCst) {
            return Err(tr!(
                "正在拍快照、清理或压缩，等它结束再试。",
                "A snapshot, clean-up or compaction is running. Try again when it is done."
            )
            .to_string());
        }
        let release = |message: String| {
            state.writing.store(false, Ordering::SeqCst);
            message
        };
        let data_dir = data_dir().map_err(|e| release(messages::describe(&e)))?;
        match lock::WriterLock::try_acquire(&data_dir) {
            Ok(Some(lock)) => Ok(Self {
                flag: state.writing.clone(),
                _lock: lock,
            }),
            Ok(None) => Err(release(
                tr!("另一个 DiskDrift 正在写数据库（多半是到点的自动快照），等它结束再试。", "Another DiskDrift is writing to the database (most likely a scheduled snapshot). Try again when it is done.").to_string(),
            )),
            Err(e) => Err(release(tr!(format!("数据目录用不了：{e}"), format!("The data folder cannot be used: {e}")))),
        }
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// The data directory, as an absolute path: the scheduled task is given this
/// path and runs with another working directory and environment.
fn data_dir() -> LibResult<PathBuf> {
    let dir = config::data_dir(None)?;
    Ok(std::path::absolute(&dir).unwrap_or(dir))
}

/// Automatic snapshots as they really are: the settings, the tracked roots
/// and the scheduled task as the system has it.
fn auto_state_now() -> Result<auto::AutoState, String> {
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    let settings = settings::load(&data_dir);
    let roots = auto::tracked_roots(&data_dir).map_err(|e| messages::describe(&e))?;
    let task = scheduler::query().map_err(|e| {
        tr!(
            format!("读不了任务计划：{e}"),
            format!("Could not read Task Scheduler: {e}")
        )
    })?;
    // Only when the settings expect a task is "not found" worth the slower
    // check that the scheduler answers at all.
    let scheduler_answers = task.is_some() || !settings.auto_snapshot || scheduler::reachable();
    let program = std::env::current_exe().map_err(|e| {
        tr!(
            format!("找不到程序自己的位置：{e}"),
            format!("Could not find where the program itself is: {e}")
        )
    })?;
    Ok(auto::describe(
        &settings,
        &roots,
        task.as_ref(),
        scheduler_answers,
        &program,
        &data_dir,
        auto::last_run(&data_dir),
    ))
}

/// What the settings page shows about automatic snapshots.
#[tauri::command(async)]
fn auto_state() -> Result<auto::AutoState, String> {
    auto_state_now()
}

/// Switch automatic snapshots on (create or update the scheduled task) or
/// off (delete it). The task is the current user's and needs no
/// administrator rights. The settings are saved only once the system agreed.
#[tauri::command(async)]
fn set_auto_snapshot(
    enabled: bool,
    frequency: String,
    time: String,
) -> Result<auto::AutoState, String> {
    let frequency = settings::Frequency::parse(&frequency).ok_or(tr!(
        "频率只能是每天或每周。",
        "The frequency can only be daily or weekly."
    ))?;
    let time = settings::TimeOfDay::parse(&time)
        .ok_or(tr!("时间要写成 HH:MM。", "Write the time as HH:MM."))?;
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;

    if enabled {
        let program = std::env::current_exe().map_err(|e| {
            tr!(
                format!("找不到程序自己的位置：{e}"),
                format!("Could not find where the program itself is: {e}")
            )
        })?;
        let schedule = scheduler::Schedule { frequency, time };
        scheduler::register(&program, &data_dir, schedule).map_err(|e| {
            tr!(
                format!("创建自动快照任务没有成功：{e}"),
                format!("Could not create the automatic snapshot task: {e}")
            )
        })?;
    } else {
        scheduler::remove().map_err(|e| {
            tr!(
                format!("删除自动快照任务没有成功：{e}"),
                format!("Could not delete the automatic snapshot task: {e}")
            )
        })?;
    }

    let mut settings = settings::load(&data_dir);
    settings.auto_snapshot = enabled;
    settings.frequency = frequency;
    settings.time = time;
    settings::save(&data_dir, &settings).map_err(|e| save_failed(&e))?;
    auto_state_now()
}

/// Include a tracked root in the automatic snapshots, or leave it out. Its
/// existing snapshots are untouched either way.
#[tauri::command(async)]
fn set_root_auto(root: String, automatic: bool) -> Result<auto::AutoState, String> {
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&data_dir);
    settings.set_root_automatic(&root, automatic);
    settings::save(&data_dir, &settings).map_err(|e| save_failed(&e))?;
    auto_state_now()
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

/// Everything the drive overview page shows: the drives connected now, any
/// drive a tracked directory lives on, and how fast each is filling up over
/// the last `window_days`.
#[tauri::command(async)]
fn drives(window_days: u32) -> Result<drives::DrivesPage, String> {
    let build = || -> LibResult<drives::DrivesPage> {
        let data_dir = data_dir()?;
        let volumes = diskdrift::volume::list();
        drives::build(&data_dir, &volumes, window_days.clamp(1, 3650), now_ms())
    };
    build().map_err(|e| messages::describe(&e))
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
        let data_dir = data_dir()?;
        overview::build(&data_dir, root.as_deref(), choice)
    };
    build().map_err(|e| messages::describe(&e))
}

#[tauri::command(async)]
fn rewind(
    root: Option<String>,
    dir: Option<String>,
    method: Option<String>,
    page: usize,
) -> Result<Option<rewind::Page>, String> {
    data_dir()
        .and_then(|data| {
            rewind::build(
                &data,
                root.as_deref(),
                dir.as_deref(),
                method.as_deref(),
                page,
            )
        })
        .map_err(|e| messages::describe(&e))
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
        let data_dir = data_dir()?;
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
        let data_dir = data_dir()?;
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
        let data_dir = data_dir()?;
        let policy = retention_policy(recent_days, daily_days, weekly_days);
        snapshots::clean_up(&data_dir, policy, &previewed, now_ms())
    };
    match run() {
        Ok(snapshots::CleanUp::Removed(count)) => Ok(count),
        Ok(snapshots::CleanUp::Stale) => {
            Err(tr!("要清理的快照和刚才预览的不一样了，没有删除任何东西。请再看一遍预览。", "The snapshots to clean up are no longer the ones previewed, so nothing was deleted. Please look at the preview again.").to_string())
        }
        Err(e) => Err(messages::describe(&e)),
    }
}

/// What removing a tracked root would delete, for the confirmation.
#[tauri::command(async)]
fn root_removal(root: String) -> Result<Option<snapshots::RootRemoval>, String> {
    let run = || -> LibResult<Option<snapshots::RootRemoval>> {
        snapshots::root_removal(&data_dir()?, &root)
    };
    run().map_err(|e| messages::describe(&e))
}

/// Stop tracking `root`: delete its snapshots, which must be exactly
/// `previewed` (what the confirmation showed). Its "automatic" switch is
/// forgotten too. Returns how many snapshots were deleted.
#[tauri::command(async)]
fn remove_root(
    state: State<'_, AppState>,
    root: String,
    previewed: Vec<i64>,
) -> Result<i64, String> {
    let _writing = Writing::begin(&state)?;
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    match snapshots::remove_root(&data_dir, &root, &previewed) {
        Ok(snapshots::RemoveRoot::Removed(count)) => {
            let mut settings = settings::load(&data_dir);
            if !settings.root_is_automatic(&root) {
                settings.set_root_automatic(&root, true);
                let _ = settings::save(&data_dir, &settings);
            }
            Ok(count)
        }
        Ok(snapshots::RemoveRoot::Stale) => Err(
            tr!("这个目录的快照和刚才看到的不一样了，没有删除任何东西。请再确认一次。", "This folder's snapshots are no longer the ones shown, so nothing was deleted. Please confirm again.").to_string(),
        ),
        Ok(snapshots::RemoveRoot::OnlyRoot) => {
            Err(tr!("这是唯一追踪的目录，不能移除。", "This is the only tracked folder, so it cannot be removed.").to_string())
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
        let data_dir = data_dir()?;
        snapshots::compact(&data_dir)
    })
    .await;
    match outcome {
        Ok(result) => result.map_err(|e| messages::describe(&e)),
        Err(e) => Err(tr!(
            format!("压缩意外中断：{e}"),
            format!("Compacting stopped unexpectedly: {e}")
        )),
    }
}

/// What could be cleaned now, kind by kind (see `clean`). With
/// `when_checking`, `None` if the user switched the check off. Reads only.
#[tauri::command]
async fn junk_summary(when_checking: bool) -> Result<Option<clean::Summary>, String> {
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
        let settings = settings::load(&data_dir);
        if when_checking && !settings.clean_check {
            return Ok(None);
        }
        let places = clean::Places::of_this_user(&data_dir)?;
        let running = clean::running_programs();
        Ok(Some(clean::summary(
            &places,
            &settings,
            &running,
            std::time::SystemTime::now(),
        )))
    })
    .await;
    outcome.unwrap_or_else(|e| {
        Err(tr!(
            format!("检查意外中断：{e}"),
            format!("The check stopped unexpectedly: {e}")
        ))
    })
}

/// Delete the old-enough junk of `kinds` (ids), for good, after the user
/// confirmed them. Not while a snapshot, clean-up or compaction runs.
#[tauri::command]
async fn clean_junk(
    state: State<'_, AppState>,
    kinds: Vec<String>,
    on_progress: Channel<clean::Progress>,
) -> Result<clean::Outcome, String> {
    let _writing = Writing::begin(&state)?;
    let cleaning = state.cleaning.clone();
    let cancel = state.clean_cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    cleaning.store(true, Ordering::SeqCst);
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
        let places = clean::Places::of_this_user(&data_dir)?;
        let running = clean::running_programs();
        let outcome = clean::clean(
            &clean::chosen(&kinds),
            &places,
            &running,
            std::time::SystemTime::now(),
            &cancel,
            &mut |progress| {
                // The page may be gone (window closed); the clean finishes.
                let _ = on_progress.send(progress);
            },
        );
        if outcome.freed > 0 {
            let mut settings = settings::load(&data_dir);
            settings.clean_last_ms = Some(now_ms());
            settings.clean_last_bytes = Some(outcome.freed);
            let _ = settings::save(&data_dir, &settings);
        }
        Ok(outcome)
    })
    .await;
    cleaning.store(false, Ordering::SeqCst);
    outcome.unwrap_or_else(|e| {
        Err(tr!(
            format!("清理意外中断：{e}"),
            format!("The clean stopped unexpectedly: {e}")
        ))
    })
}

/// Ask the running clean to stop; it ends after the file it is on.
#[tauri::command]
fn cancel_clean(state: State<'_, AppState>) {
    if state.cleaning.load(Ordering::SeqCst) {
        state.clean_cancel.store(true, Ordering::SeqCst);
    }
}

/// The settings' switch: check for junk after each snapshot.
#[tauri::command]
fn set_clean_check(enabled: bool) -> Result<(), String> {
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&data_dir);
    settings.clean_check = enabled;
    settings::save(&data_dir, &settings).map_err(|e| e.to_string())
}

/// The settings' switch for one kind of junk: whether it counts.
#[tauri::command]
fn set_clean_kind(id: String, enabled: bool) -> Result<(), String> {
    let kind = clean::Kind::from_id(&id).ok_or_else(|| format!("unknown kind: {id}"))?;
    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&data_dir);
    settings.set_clean_on(kind, enabled);
    settings::save(&data_dir, &settings).map_err(|e| e.to_string())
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
        return Err(tr!(
            format!("这个目录现在不存在：{path}"),
            format!("This folder does not exist now: {path}")
        ));
    }
    std::process::Command::new(system_opener())
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            tr!(
                format!("打不开文件管理器：{e}"),
                format!("Could not open File Explorer: {e}")
            )
        })
}

/// The tracked roots, from the snapshots.
fn tracked_roots(data_dir: &Path) -> LibResult<Vec<String>> {
    let Some(storage) = diskdrift::storage::Storage::open_if_exists(data_dir)? else {
        return Ok(Vec::new());
    };
    let mut roots: Vec<String> = storage
        .list_snapshots()?
        .into_iter()
        .map(|s| s.root_path)
        .collect();
    roots.sort();
    roots.dedup();
    Ok(roots)
}

/// What the confirmation shows before moving `path` to the Recycle Bin.
#[tauri::command(async)]
fn recycle_preview(path: String) -> Result<recycle::Preview, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let roots = tracked_roots(&dir).map_err(|e| messages::describe(&e))?;
    Ok(recycle::preview(
        Path::new(&path),
        &roots,
        &recycle::Protected::here(&dir),
    ))
}

/// Move `path` to the Recycle Bin, after checking it is what the user saw
/// (`is_dir`, `identity`, and a file's size and time from the preview;
/// `bytes`, how big it is as far as known). `moved` when the Recycle Bin got
/// it, `kept` when it is still there (the user said no to Windows' own
/// question), `unclear` when it is gone and the Recycle Bin could not be
/// seen to get it.
#[allow(clippy::too_many_arguments)]
#[tauri::command(async)]
fn move_to_recycle_bin(
    window: WebviewWindow,
    path: String,
    is_dir: bool,
    identity: Option<String>,
    size_bytes: Option<u64>,
    modified_ms: Option<i64>,
    bytes: Option<u64>,
) -> Result<&'static str, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let roots = tracked_roots(&dir).map_err(|e| messages::describe(&e))?;
    #[cfg(windows)]
    let handle = window.hwnd().map(|h| h.0 as isize).unwrap_or(0);
    #[cfg(not(windows))]
    let handle = {
        let _ = &window;
        0
    };
    let seen = recycle::Seen {
        is_dir,
        identity,
        size_bytes,
        modified_ms,
        bytes,
    };
    Ok(
        match recycle::move_to_recycle_bin(
            Path::new(&path),
            &roots,
            &recycle::Protected::here(&dir),
            &seen,
            handle,
        )? {
            recycle::Outcome::Moved => "moved",
            recycle::Outcome::Kept => "kept",
            recycle::Outcome::Unclear => "unclear",
        },
    )
}

/// Show a file or directory selected in File Explorer.
#[tauri::command]
fn show_in_explorer(path: String) -> Result<(), String> {
    recycle::show_in_explorer(Path::new(&path))
}

/// The program that hands a directory or a web address to the system.
fn system_opener() -> &'static str {
    if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// The project's page on GitHub, linked from the settings page.
const PROJECT_PAGE: &str = "https://github.com/Hakka128/diskdrift";

/// Open the project's GitHub page in the default browser. The address is
/// fixed here, so the page cannot ask for any other one; the browser loads
/// it, not the app.
#[tauri::command]
fn open_project_page() -> Result<(), String> {
    std::process::Command::new(system_opener())
        .arg(PROJECT_PAGE)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            tr!(
                format!("打不开浏览器：{e}"),
                format!("Could not open the browser: {e}")
            )
        })
}

/// Open the release page of `version` in the browser. Only a version number
/// is taken: the address is built here, under the project page.
#[tauri::command]
fn open_release_page(version: String) -> Result<(), String> {
    let plain = !version.is_empty()
        && version.len() <= 32
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !plain {
        return Err(format!("not a version: {version}"));
    }
    std::process::Command::new(system_opener())
        .arg(format!("{PROJECT_PAGE}/releases/tag/v{version}"))
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            tr!(
                format!("打不开浏览器：{e}"),
                format!("Could not open the browser: {e}")
            )
        })
}

/// Record a snapshot of `path` on a background thread. `on_progress` receives
/// the number of entries visited so far; the result is the same document as
/// `diskdrift snapshot --json`, or `None` when `cancel_snapshot` stopped the
/// scan (nothing is stored then).
#[tauri::command]
async fn take_snapshot(
    queries: State<'_, Arc<ipc::Queries>>,
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    on_progress: Channel<u64>,
) -> Result<Option<JsonSnapshotReportV1>, String> {
    let _writing = Writing::begin(&state)?;
    let scanning = state.scanning.clone();
    scanning.store(true, Ordering::SeqCst);
    let cancel = state.cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    let queries = Arc::clone(&queries);
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        run_snapshot(Path::new(&path), &on_progress, &cancel, &queries)
    })
    .await;
    scanning.store(false, Ordering::SeqCst);

    match outcome {
        Ok(Ok(report)) => {
            tray::refresh_last_snapshot(&app);
            Ok(Some(report))
        }
        Ok(Err(DiskDriftError::Cancelled)) => Ok(None),
        Ok(Err(e)) => Err(messages::describe(&e)),
        Err(e) => Err(tr!(
            format!("快照意外中断：{e}"),
            format!("The snapshot stopped unexpectedly: {e}")
        )),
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
    queries: &ipc::Queries,
) -> LibResult<JsonSnapshotReportV1> {
    let data_dir = data_dir()?;
    let indexes = fastscan::indexes_for(&data_dir, &[path.to_path_buf()], cancel);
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
    let outcome = fastscan::snapshot(&mut service, path, &indexes, &mut report, cancel)?;
    if let Some(direct) = service.take_direct() {
        queries.publish(outcome.snapshot_id, direct);
    } else if let Some(previous) = service.unchanged_from() {
        queries.reuse(previous, outcome.snapshot_id);
    }
    Ok(JsonSnapshotReportV1::build(&outcome))
}

/// Let the user pick a folder to track. `None` when the dialog is cancelled.
#[tauri::command]
async fn pick_folder(window: WebviewWindow, start_dir: Option<String>) -> Option<String> {
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(tr!("选择要追踪的目录", "Choose a folder to track"));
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

/// Passed by Windows when it starts the program at log-on: stay in the tray.
const TRAY_ARGUMENT: &str = "--tray";

fn hide_in_tray(window: &WebviewWindow) {
    if window.hide().is_ok() {
        window.state::<Arc<ipc::Queries>>().set_in_tray(true);
    }
}

/// While "keep in the tray" is on, closing the window hides it instead of
/// quitting. The first time, say so, or the program would seem to be gone.
fn keep_in_tray_on_close(window: &WebviewWindow) {
    let handle = window.clone();
    window.on_window_event(move |event| {
        let tauri::WindowEvent::CloseRequested { api, .. } = event else {
            return;
        };
        let Ok(dir) = data_dir() else {
            return;
        };
        let mut settings = settings::load(&dir);
        if !settings.keep_in_tray {
            return;
        }
        api.prevent_close();
        if settings.tray_hint_shown {
            hide_in_tray(&handle);
            return;
        }
        settings.tray_hint_shown = true;
        let _ = settings::save(&dir, &settings);
        let window = handle.clone();
        handle
            .dialog()
            .message(tr!(
                "DiskDrift 还在运行，收在任务栏右下角的托盘里。点托盘图标可以再打开，右键可以退出。不想让它留在托盘，可以在“设置”里关掉。",
                "DiskDrift is still running, in the tray at the bottom right of the taskbar. Click the tray icon to open it again, or right-click it to quit. To stop it staying in the tray, turn that off in Settings."
            ))
            .title("DiskDrift")
            .parent(&handle)
            .show(move |_| {
                hide_in_tray(&window);
            });
    });
}

/// The tray settings as they really are: "start with Windows" is read from
/// the system's start-up entry, not from the settings file.
#[derive(Debug, Clone, Serialize)]
struct TrayState {
    keep_in_tray: bool,
    start_in_tray: bool,
    /// Something went wrong reading or changing the start-up entry.
    problem: Option<String>,
    development_build: bool,
    program: String,
}

fn tray_state_now(app: &AppHandle) -> TrayState {
    use tauri_plugin_autostart::ManagerExt;
    let settings = data_dir()
        .map(|dir| settings::load(&dir))
        .unwrap_or_default();
    let (start_in_tray, problem) = match app.autolaunch().is_enabled() {
        Ok(enabled) => (enabled, None),
        Err(e) => (
            false,
            Some(tr!(
                format!("读不了开机启动项：{e}"),
                format!("Could not read the start-up entry: {e}")
            )),
        ),
    };
    TrayState {
        keep_in_tray: settings.keep_in_tray,
        start_in_tray,
        problem,
        development_build: cfg!(debug_assertions),
        program: std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

#[tauri::command]
fn tray_state(app: AppHandle) -> TrayState {
    tray_state_now(&app)
}

/// Turn the tray and "start with Windows" on or off. Starting into the tray
/// needs the tray, so asking for the second turns the first on as well. Not
/// `async`: the tray icon is created on the main thread.
#[tauri::command]
fn set_tray(app: AppHandle, keep_in_tray: bool, start_in_tray: bool) -> Result<TrayState, String> {
    use tauri_plugin_autostart::ManagerExt;
    let keep_in_tray = keep_in_tray || start_in_tray;

    let launcher = app.autolaunch();
    let registered = launcher.is_enabled().unwrap_or(false);
    if start_in_tray && !registered {
        launcher.enable().map_err(|e| {
            tr!(
                format!("登记开机启动没有成功：{e}"),
                format!("Could not set DiskDrift to start with Windows: {e}")
            )
        })?;
    } else if !start_in_tray && registered {
        launcher.disable().map_err(|e| {
            tr!(
                format!("撤销开机启动没有成功：{e}"),
                format!("Could not stop DiskDrift starting with Windows: {e}")
            )
        })?;
    }
    tray::set_visible(&app, keep_in_tray).map_err(|e| {
        tr!(
            format!("托盘图标没有显示出来：{e}"),
            format!("The tray icon did not appear: {e}")
        )
    })?;

    let data_dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&data_dir);
    settings.keep_in_tray = keep_in_tray;
    settings.start_in_tray = start_in_tray;
    settings::save(&data_dir, &settings).map_err(|e| save_failed(&e))?;
    Ok(tray_state_now(&app))
}

/// How the program was started: whether the window is to be seen.
struct Launch {
    /// Not started hidden into the tray.
    show: bool,
    /// The page has shown the window once already.
    shown: AtomicBool,
}

/// The page is ready: show the window, the first time, unless the program
/// started hidden into the tray. True when the page should play the opening
/// animation: on the start-up that shows the window, not on a reload nor
/// when the window comes out of the tray later.
#[tauri::command]
fn window_ready(window: WebviewWindow, launch: State<'_, Launch>) -> bool {
    if !launch.show || launch.shown.swap(true, Ordering::SeqCst) {
        return false;
    }
    let _ = window.show();
    let _ = window.set_focus();
    true
}

#[tauri::command]
fn fast_scan_state() -> Result<fastscan::FastScanState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    Ok(fastscan::state(&dir))
}

/// The settings switch. Off, snapshots walk; the helper stays set up.
#[tauri::command]
fn set_fast_scan(enabled: bool) -> Result<fastscan::FastScanState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&dir);
    settings.fast_scan = enabled;
    settings::save(&dir, &settings).map_err(|e| save_failed(&e))?;
    Ok(fastscan::state(&dir))
}

/// Set fast scans up: Windows asks the user for administrator rights once.
#[tauri::command]
async fn set_up_fast_scan() -> Result<fastscan::FastScanState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let asked = dir.clone();
    let result = tauri::async_runtime::spawn_blocking(move || fastscan::set_up(&asked))
        .await
        .map_err(|e| {
            tr!(
                format!("设置意外中断：{e}"),
                format!("Setting up stopped unexpectedly: {e}")
            )
        })?;
    match result {
        Ok(()) => {
            let mut settings = settings::load(&dir);
            settings.fast_scan = true;
            settings.fast_scan_declined = false;
            settings::save(&dir, &settings).map_err(|e| save_failed(&e))?;
            Ok(fastscan::state(&dir))
        }
        Err(failure) => {
            // Asked once is enough: the offer does not come back by itself;
            // the settings page keeps a button for another try.
            let mut settings = settings::load(&dir);
            settings.fast_scan_declined = true;
            let _ = settings::save(&dir, &settings);
            Err(match failure {
                fastscan::SetupError::Declined => tr!(
                    "没有获得授权，仍逐个目录扫描。",
                    "Permission was not given; snapshots still scan folder by folder."
                )
                .to_string(),
                fastscan::SetupError::Failed(why) => tr!(
                    format!("快速扫描没有设好：{why}"),
                    format!("Fast scan was not set up: {why}")
                ),
            })
        }
    }
}

/// What the page needs about updates (no network).
#[tauri::command]
fn update_state(app: AppHandle) -> Result<update::UpdateState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    Ok(update::state(&app, &dir))
}

/// Check for a new version: `manual` from the settings' button; otherwise
/// only when an automatic check is allowed and due (at most once a day).
#[tauri::command]
async fn check_for_update(app: AppHandle, manual: bool) -> Result<update::UpdateState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    update::check(&app, &dir, manual).await
}

/// The guide's answer, or the settings' switch.
#[tauri::command]
fn set_update_check(app: AppHandle, enabled: bool) -> Result<update::UpdateState, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&dir);
    settings.update_check = Some(enabled);
    settings::save(&dir, &settings).map_err(|e| save_failed(&e))?;
    Ok(update::state(&app, &dir))
}

/// Download the new version and verify it; progress as (bytes, total).
#[tauri::command]
async fn download_update(
    app: AppHandle,
    on_progress: Channel<(u64, Option<u64>)>,
) -> Result<(), String> {
    update::download(&app, on_progress).await
}

#[tauri::command]
fn cancel_update_download(app: AppHandle) {
    update::cancel_download(&app);
}

/// Install the downloaded version: the app quits and comes back updated.
/// Not while a snapshot, a clean-up or a compaction runs.
#[tauri::command]
fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let _writing = Writing::begin(&state)?;
    update::install(&app)
}

/// The look and the language of the app, as the page needs them.
#[derive(Debug, Serialize)]
struct Appearance {
    /// `system`, `light` or `dark`.
    theme: &'static str,
    /// The setting: `system`, `zh-CN` or `en`.
    language: &'static str,
    /// What the setting means here now: `zh` or `en`.
    lang: &'static str,
    /// The system's own language, for "follow the system (…)".
    system_lang: &'static str,
}

fn appearance_of(settings: &settings::Settings) -> Appearance {
    Appearance {
        theme: settings.theme.as_str(),
        language: settings.language.as_str(),
        lang: lang::resolve(settings.language).code(),
        system_lang: lang::system().code(),
    }
}

#[tauri::command]
fn appearance() -> Result<Appearance, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    Ok(appearance_of(&settings::load(&dir)))
}

/// Change the theme and the language. The backend's own wording (the tray,
/// messages) follows at once; the page redraws itself.
#[tauri::command]
fn set_appearance(
    app: AppHandle,
    window: WebviewWindow,
    theme: String,
    language: String,
) -> Result<Appearance, String> {
    let theme = settings::Theme::parse(&theme).ok_or_else(|| format!("unknown theme: {theme}"))?;
    let language = settings::Language::parse(&language)
        .ok_or_else(|| format!("unknown language: {language}"))?;
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&dir);
    settings.theme = theme;
    settings.language = language;
    lang::set(lang::resolve(language));
    settings::save(&dir, &settings).map_err(|e| save_failed(&e))?;
    tray::relabel(&app);
    paint_background(&window, theme);
    Ok(appearance_of(&settings))
}

/// The window's own background, under the page: dark with the dark theme, so
/// nothing light shows before the page has drawn.
fn paint_background(window: &WebviewWindow, theme: settings::Theme) {
    let dark = match theme {
        settings::Theme::Dark => true,
        settings::Theme::Light => false,
        settings::Theme::System => window.theme().is_ok_and(|t| t == tauri::Theme::Dark),
    };
    let color = if dark {
        tauri::window::Color(0x1B, 0x1A, 0x18, 0xFF)
    } else {
        tauri::window::Color(0xF8, 0xF6, 0xF0, 0xFF)
    };
    let _ = window.set_background_color(Some(color));
}

/// The message when desktop.conf could not be written.
fn save_failed(e: &std::io::Error) -> String {
    tr!(
        format!("保存设置没有成功：{e}"),
        format!("Could not save the settings: {e}")
    )
}

/// Whether the guide has been shown (see `Settings::guide_seen`).
#[tauri::command]
fn guide_seen() -> Result<bool, String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    Ok(settings::load(&dir).guide_seen)
}

/// The guide was shown: not again.
#[tauri::command]
fn mark_guide_seen() -> Result<(), String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&dir);
    if settings.guide_seen {
        return Ok(());
    }
    settings.guide_seen = true;
    settings::save(&dir, &settings).map_err(|e| save_failed(&e))
}

/// "以后再说": do not offer fast scans again by ourselves.
#[tauri::command]
fn decline_fast_scan() -> Result<(), String> {
    let dir = data_dir().map_err(|e| messages::describe(&e))?;
    let mut settings = settings::load(&dir);
    settings.fast_scan_declined = true;
    settings::save(&dir, &settings).map_err(|e| save_failed(&e))
}

/// The data directory given after `--data-dir`, if any.
fn data_dir_argument(arguments: &[String]) -> Option<PathBuf> {
    arguments
        .iter()
        .position(|argument| argument == scheduler::DATA_DIR_ARGUMENT)
        .and_then(|at| arguments.get(at + 1))
        .map(PathBuf::from)
}

/// The fast-scan runs (see `fastscan`): the elevated setup and removal,
/// and the helper the task starts. `None` when this is none of them.
fn fast_scan_run(arguments: &[String]) -> Option<i32> {
    let has = |wanted: &str| arguments.iter().any(|argument| argument == wanted);
    if has(fastscan::REMOVE_ARGUMENT) {
        return Some(fastscan::run_remove());
    }
    let setup = has(fastscan::SETUP_ARGUMENT);
    if !setup && !has(fastscan::HELPER_ARGUMENT) {
        return None;
    }
    // Both are given the data directory explicitly; they never guess it.
    let Some(data_dir) = data_dir_argument(arguments) else {
        return Some(2);
    };
    Some(if setup {
        fastscan::run_setup(&data_dir)
    } else {
        fastscan::run_helper(&data_dir)
    })
}

/// The headless run Windows Task Scheduler starts: take the scheduled
/// snapshots, note what happened, and return the exit code. No window, no
/// webview, nothing left running.
fn scheduled_run(arguments: &[String]) -> i32 {
    let data_dir = match data_dir_argument(arguments) {
        Some(dir) => dir,
        None => match data_dir() {
            Ok(dir) => dir,
            Err(_) => return 2,
        },
    };
    lang::set(lang::resolve(settings::load(&data_dir).language));
    let report = auto::run(&data_dir, now_ms(), auto::LOCK_PATIENCE);
    // Best effort: the snapshots are what matters, the note is a courtesy.
    let _ = auto::record(&data_dir, now_ms(), &report);
    report.exit_code()
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = fast_scan_run(&arguments) {
        std::process::exit(code);
    }
    if arguments
        .iter()
        .any(|argument| argument == scheduler::RUN_ARGUMENT)
    {
        std::process::exit(scheduled_run(&arguments));
    }

    let start_in_tray = arguments.iter().any(|argument| argument == TRAY_ARGUMENT);

    tauri::Builder::default()
        // First, so a second copy of the program stops here: it hands over
        // to the one already running, whose window comes to the front.
        .plugin(tauri_plugin_single_instance::init(
            |app, _arguments, _cwd| {
                tray::show_main_window(app);
            },
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![TRAY_ARGUMENT]),
        ))
        .manage(AppState::default())
        .manage(Arc::new(ipc::Queries::default()))
        .manage(tray::TrayMenu::default())
        .manage(update::Updates::default())
        .setup(move |app| {
            let settings = data_dir()
                .map(|dir| settings::load(&dir))
                .unwrap_or_default();
            lang::set(lang::resolve(settings.language));
            tray::set_visible(app.handle(), settings.keep_in_tray)?;
            let show = !(start_in_tray && settings.keep_in_tray);
            app.state::<Arc<ipc::Queries>>().set_in_tray(!show);
            app.manage(Launch {
                show,
                shown: AtomicBool::new(false),
            });
            if let Some(window) = app.get_webview_window("main") {
                paint_background(&window, settings.theme);
                snap_layout::attach(&window);
                keep_in_tray_on_close(&window);
                // The window is created hidden. Started by Windows at log-on
                // with the tray on, it stays hidden. Otherwise the page shows
                // it (`window_ready`) once the opening animation's first
                // frame is there, so it never flashes the empty background;
                // should the page not get that far, it shows anyway.
                if show {
                    let window = window.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(3));
                        if !window.is_visible().unwrap_or(true) && window.show().is_ok() {
                            window.state::<Arc<ipc::Queries>>().set_in_tray(false);
                        }
                    });
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            drives,
            ipc::space,
            rewind,
            ipc::space_summary,
            ipc::directory_children_page,
            ipc::directory_files_page,
            ipc::cleanup_candidates_page,
            ipc::snapshot_history_page,
            overview,
            inspect,
            open_folder,
            show_in_explorer,
            recycle_preview,
            move_to_recycle_bin,
            open_project_page,
            snapshots,
            clean_up_snapshots,
            root_removal,
            remove_root,
            compact_database,
            take_snapshot,
            cancel_snapshot,
            junk_summary,
            clean_junk,
            cancel_clean,
            set_clean_check,
            set_clean_kind,
            pick_folder,
            first_run_roots,
            auto_state,
            set_auto_snapshot,
            set_root_auto,
            tray_state,
            set_tray,
            window_ready,
            fast_scan_state,
            set_fast_scan,
            set_up_fast_scan,
            decline_fast_scan,
            guide_seen,
            mark_guide_seen,
            appearance,
            set_appearance,
            update_state,
            check_for_update,
            set_update_check,
            download_update,
            cancel_update_download,
            install_update,
            open_release_page,
            set_maximize_button_area
        ])
        .run(tauri::generate_context!())
        .expect("error while running DiskDrift");
}
