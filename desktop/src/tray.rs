//! The optional tray icon.
//!
//! Off by default. When the user turns on "keep in the tray", closing the
//! window hides it instead of quitting, and this icon is the way back: open
//! the window, take a snapshot now, see when the last one was, quit.
//!
//! The tray is only an entry point. It never takes snapshots on a timer:
//! automatic snapshots belong to the scheduled task alone (see `scheduler`),
//! so the two can never each take one.

use std::sync::Mutex;

use chrono::{Local, TimeZone};
use diskdrift::storage::Storage;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

const TRAY_ID: &str = "diskdrift";
const MAIN_WINDOW: &str = "main";

/// The mark as drawn for small sizes (a heavier ring) on its light tile,
/// readable on a dark and on a light taskbar alike. Not the window icon: that
/// is the 256-pixel drawing, whose ring turns thin and grey at tray size.
const TRAY_ICON: Image<'static> = tauri::include_image!("icons/32x32.png");

/// Sent to the page when "take a snapshot now" is chosen from the tray; the
/// page runs the same code as its own button.
pub const SNAPSHOT_EVENT: &str = "tray-snapshot";

/// The read-only "last snapshot" line of the tray menu, kept so its text can
/// be brought up to date.
#[derive(Default)]
pub struct TrayMenu {
    last_snapshot: Mutex<Option<MenuItem<Wry>>>,
}

/// Bring the main window back: from the tray, or when a second copy of the
/// program was started.
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Show or remove the tray icon. Call on the main thread.
pub fn set_visible(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    let menu_state = app.state::<TrayMenu>();
    let mut last_snapshot = menu_state
        .last_snapshot
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    if !visible {
        app.remove_tray_by_id(TRAY_ID);
        *last_snapshot = None;
        return Ok(());
    }
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }

    let open = MenuItem::with_id(app, "open", "打开 DiskDrift", true, None::<&str>)?;
    let snapshot = MenuItem::with_id(app, "snapshot", "立即快照", true, None::<&str>)?;
    let last = MenuItem::with_id(app, "last", last_snapshot_text(), false, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &snapshot, &last, &separator, &quit])?;

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("DiskDrift")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "snapshot" => {
                let _ = app.emit_to(MAIN_WINDOW, SNAPSHOT_EVENT, ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            // Left click opens the window; the menu is on the right button.
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => show_main_window(tray.app_handle()),
            // The pointer arrives: the menu may open next, so make its
            // "last snapshot" line current (the scheduled task may have run).
            TrayIconEvent::Enter { .. } => refresh_last_snapshot(tray.app_handle()),
            _ => {}
        })
        .icon(TRAY_ICON);
    tray.build(app)?;
    *last_snapshot = Some(last);
    Ok(())
}

/// Update the "last snapshot" line; does nothing while the tray is off.
pub fn refresh_last_snapshot(app: &AppHandle) {
    let menu_state = app.state::<TrayMenu>();
    let last_snapshot = menu_state
        .last_snapshot
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(item) = last_snapshot.as_ref() {
        let _ = item.set_text(last_snapshot_text());
    }
}

fn last_snapshot_text() -> String {
    let latest = crate::data_dir()
        .ok()
        .and_then(|dir| Storage::open_if_exists(&dir).ok().flatten())
        .and_then(|storage| storage.latest_snapshot().ok().flatten());
    match latest.and_then(|snapshot| Local.timestamp_millis_opt(snapshot.created_at_ms).single()) {
        Some(at) => format!("上次快照：{}", at.format("%m/%d %H:%M")),
        None => "还没有快照".to_string(),
    }
}
