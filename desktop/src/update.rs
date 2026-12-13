//! In-app updates.
//!
//! The official updater plugin does the work: it asks the release endpoint
//! (GitHub) which version is newest, downloads the installer, verifies its
//! signature with the public key the app carries, and runs it. DiskDrift
//! adds when that happens: an automatic check only when the user allowed
//! it, at most once a day; a manual check from the settings; the download
//! only when the user asks, in the background, with progress, cancellable;
//! and the install only when the user says so, never while a snapshot runs.
//!
//! The check is the app's only network request. It sends nothing of the
//! user's: it fetches the release manifest.

use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::lang::tr;
use crate::overview::rfc3339_utc;
use crate::settings;

/// An automatic check waits this long after the last one: "at most once a
/// day", with room for opening the app at about the same hour every day.
const CHECK_EVERY_MS: i64 = 20 * 60 * 60 * 1000;

/// What this run of the app knows about a newer version.
#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Update>>,
    /// The verified installer, once downloaded.
    bytes: Mutex<Option<Vec<u8>>>,
    downloading: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

/// A newer version, as the page shows it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    /// The release notes, as published (English).
    pub notes: Option<String>,
    /// The same in Chinese, when the release has them.
    pub notes_zh: Option<String>,
    /// RFC3339 UTC.
    pub date: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Everything the page needs about updates.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateState {
    /// This build can update itself (it carries the signing key's public half).
    pub supported: bool,
    /// The setting: check by itself; `None` until the user answered.
    pub automatic: Option<bool>,
    /// The version running.
    pub current: String,
    /// When the last check ran, RFC3339 UTC.
    pub last_check: Option<String>,
    pub available: Option<Available>,
    /// The newer version is downloaded and verified: it installs on restart.
    pub downloaded: bool,
}

/// Updates are possible in this build: it carries the public key updates are
/// signed with, and a development build only ever asks a local test server.
pub fn supported(app: &AppHandle) -> bool {
    let Some(config) = app.config().plugins.0.get("updater") else {
        return false;
    };
    let key = config.get("pubkey").and_then(|v| v.as_str()).unwrap_or("");
    if key.trim().is_empty() {
        return false;
    }
    let endpoints: Vec<&str> = config
        .get("endpoints")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(|e| e.as_str()).collect())
        .unwrap_or_default();
    !endpoints.is_empty() && (!cfg!(debug_assertions) || endpoints.iter().all(|e| is_local(e)))
}

fn is_local(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")
}

/// An automatic check is due: allowed, and the last one is a day old (or
/// in the future: the clock was changed).
pub fn due(automatic: Option<bool>, last_ms: Option<i64>, now_ms: i64) -> bool {
    automatic == Some(true)
        && last_ms.is_none_or(|last| now_ms < last || now_ms - last >= CHECK_EVERY_MS)
}

fn available_of(update: &Update) -> Available {
    // The manifest's entry for the file the plugin chose (its platform key
    // is not `target`, which is only the system's name): matched by address.
    let size_bytes = update
        .raw_json
        .get("platforms")
        .and_then(|platforms| platforms.as_object())
        .and_then(|platforms| {
            platforms.values().find(|platform| {
                platform.get("url").and_then(|u| u.as_str()) == Some(update.download_url.as_str())
            })
        })
        .and_then(|platform| platform.get("size"))
        .and_then(|size| size.as_u64());
    let notes_zh = update
        .raw_json
        .get("notes_zh")
        .and_then(|notes| notes.as_str())
        .map(str::to_string)
        .filter(|notes| !notes.trim().is_empty());
    Available {
        version: update.version.clone(),
        notes: update.body.clone().filter(|notes| !notes.trim().is_empty()),
        notes_zh,
        date: update
            .date
            .map(|at| rfc3339_utc(at.unix_timestamp() * 1000)),
        size_bytes,
    }
}

pub fn state(app: &AppHandle, data_dir: &Path) -> UpdateState {
    let settings = settings::load(data_dir);
    let updates = app.state::<Updates>();
    let available = updates
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(available_of);
    let downloaded = updates
        .bytes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    UpdateState {
        supported: supported(app),
        automatic: settings.update_check,
        current: app.package_info().version.to_string(),
        last_check: settings.update_checked_ms.map(rfc3339_utc),
        available,
        downloaded,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Ask the release endpoint for a newer version: when `manual`, now; else
/// only when an automatic check is due. Remembers what it found.
pub async fn check(app: &AppHandle, data_dir: &Path, manual: bool) -> Result<UpdateState, String> {
    if !supported(app) {
        return Ok(state(app, data_dir));
    }
    let mut settings = settings::load(data_dir);
    let now = now_ms();
    if !manual && !due(settings.update_check, settings.update_checked_ms, now) {
        return Ok(state(app, data_dir));
    }
    let unreachable = |e: tauri_plugin_updater::Error| match e {
        tauri_plugin_updater::Error::Reqwest(_) | tauri_plugin_updater::Error::Network(_) => tr!(
            "没能检查：连不上 GitHub。",
            "Could not check: GitHub cannot be reached."
        )
        .to_string(),
        other => tr!(
            format!("没能检查：{other}"),
            format!("Could not check: {other}")
        ),
    };
    let found = app
        .updater()
        .map_err(unreachable)?
        .check()
        .await
        .map_err(unreachable)?;
    settings.update_checked_ms = Some(now);
    let _ = settings::save(data_dir, &settings);

    let updates = app.state::<Updates>();
    let mut known = updates.found.lock().unwrap_or_else(|e| e.into_inner());
    let same = known.as_ref().map(|u| &u.version) == found.as_ref().map(|u| &u.version);
    if !same {
        *updates.bytes.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    *known = found;
    drop(known);
    Ok(state(app, data_dir))
}

/// Download the newer version found by [`check`] and verify its signature;
/// `progress` hears (bytes so far, total when known). Ends with an error
/// when cancelled ([`cancel_download`]).
pub async fn download(
    app: &AppHandle,
    progress: Channel<(u64, Option<u64>)>,
) -> Result<(), String> {
    let updates = app.state::<Updates>();
    let update = updates
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| {
            tr!(
                "没有可以下载的新版本。",
                "There is no new version to download."
            )
            .to_string()
        })?;
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let task = tauri::async_runtime::spawn(async move {
        let mut got: u64 = 0;
        let result = update
            .download(
                |chunk, total| {
                    got += chunk as u64;
                    let _ = progress.send((got, total));
                },
                || {},
            )
            .await;
        let _ = done_tx.send(result);
    });
    *updates
        .downloading
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(task);
    let finished = tauri::async_runtime::spawn_blocking(move || done_rx.recv()).await;
    updates
        .downloading
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let failed = |why: String| {
        tr!(
            format!("更新没有成功：{why}"),
            format!("The update did not work: {why}")
        )
    };
    match finished {
        Ok(Ok(Ok(bytes))) => {
            *updates.bytes.lock().unwrap_or_else(|e| e.into_inner()) = Some(bytes);
            Ok(())
        }
        Ok(Ok(Err(tauri_plugin_updater::Error::Minisign(_)))) => Err(failed(
            tr!(
                "下载的文件签名不对，已经放弃。",
                "the downloaded file's signature is wrong; it was discarded."
            )
            .to_string(),
        )),
        Ok(Ok(Err(e))) => Err(failed(e.to_string())),
        // The task was aborted: cancelled.
        Ok(Err(_)) | Err(_) => Err(tr!("已取消下载。", "Download cancelled.").to_string()),
    }
}

/// Stop a running download.
pub fn cancel_download(app: &AppHandle) {
    if let Some(task) = app
        .state::<Updates>()
        .downloading
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        task.abort();
    }
}

/// Install the downloaded version: the installer runs and the app quits
/// (Windows); the installer opens it again when done.
pub fn install(app: &AppHandle) -> Result<(), String> {
    let updates = app.state::<Updates>();
    let update = updates
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| {
            tr!(
                "没有可以安装的新版本。",
                "There is no new version to install."
            )
            .to_string()
        })?;
    let bytes = updates
        .bytes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| {
            tr!(
                "新版本还没有下载好。",
                "The new version is not downloaded yet."
            )
            .to_string()
        })?;
    update.install(&bytes).map_err(|e| {
        // Keep the download for another try.
        *updates.bytes.lock().unwrap_or_else(|e| e.into_inner()) = Some(bytes.clone());
        tr!(
            format!("更新没有成功：{e}"),
            format!("The update did not work: {e}")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    #[test]
    fn an_automatic_check_is_due_once_a_day_and_only_when_allowed() {
        let now = 1_797_000_000_000;
        assert!(!due(None, None, now), "not asked yet");
        assert!(!due(Some(false), None, now), "said no");
        assert!(due(Some(true), None, now), "never checked");
        assert!(!due(Some(true), Some(now - 2 * HOUR), now));
        assert!(!due(Some(true), Some(now - 19 * HOUR), now));
        assert!(
            due(Some(true), Some(now - 20 * HOUR), now),
            "the next day, about the same hour"
        );
        assert!(
            due(Some(true), Some(now + HOUR), now),
            "the clock went back"
        );
    }

    #[test]
    fn only_a_local_test_server_counts_for_a_development_build() {
        assert!(is_local("http://127.0.0.1:8765/latest.json"));
        assert!(is_local("http://localhost:8765/latest.json"));
        assert!(!is_local(
            "https://github.com/Hakka128/diskdrift/releases/latest/download/latest.json"
        ));
        assert!(!is_local("http://127.0.0.1.example.com/latest.json"));
    }
}
