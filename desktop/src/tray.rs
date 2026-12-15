//! The optional tray icon.
//!
//! Off by default. When the user turns on "keep in the tray", closing the
//! window hides it instead of quitting, and this icon is the way back: open
//! the window, take a snapshot now, see when the last one was, quit.
//!
//! The tray is only an entry point. It never takes snapshots on a timer:
//! automatic snapshots belong to the scheduled task alone (see `scheduler`),
//! so the two can never each take one.

use std::sync::{Arc, Mutex};

use chrono::{Local, TimeZone};
use diskdrift::storage::Storage;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::lang::tr;

const TRAY_ID: &str = "diskdrift";
const MAIN_WINDOW: &str = "main";

/// The mark as drawn for small sizes (a heavier ring) on its light tile,
/// readable on a dark and on a light taskbar alike. Not the window icon: that
/// is the 256-pixel drawing, whose ring turns thin and grey at tray size.
const TRAY_ICON: Image<'static> = tauri::include_image!("icons/32x32.png");

/// Sent to the page when "take a snapshot now" is chosen from the tray; the
/// page runs the same code as its own button.
pub const SNAPSHOT_EVENT: &str = "tray-snapshot";

/// Sent to the page when the window is brought back, so that it loads what
/// changed meanwhile (an automatic snapshot). The page's own `focus` event
/// does not always come then.
pub const SHOWN_EVENT: &str = "window-shown";

/// The tray menu's items, kept so their text can be brought up to date: the
/// "last snapshot" line, and all of them when the language changes.
#[derive(Default)]
pub struct TrayMenu {
    items: Mutex<Option<TrayItems>>,
}

struct TrayItems {
    open: MenuItem<Wry>,
    snapshot: MenuItem<Wry>,
    last: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

fn open_text() -> &'static str {
    tr!("打开 DiskDrift", "Open DiskDrift")
}

fn snapshot_text() -> &'static str {
    tr!("立即快照", "Take snapshot now")
}

fn quit_text() -> &'static str {
    tr!("退出", "Quit")
}

/// Bring the main window back: from the tray, or when a second copy of the
/// program was started.
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        if window.show().is_ok() {
            app.state::<Arc<crate::ipc::Queries>>().set_in_tray(false);
            let _ = app.emit_to(MAIN_WINDOW, SHOWN_EVENT, ());
        }
        let _ = window.set_focus();
    }
}

/// Show or remove the tray icon. Call on the main thread.
pub fn set_visible(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    let menu_state = app.state::<TrayMenu>();
    let mut items = menu_state.items.lock().unwrap_or_else(|e| e.into_inner());

    if !visible {
        app.remove_tray_by_id(TRAY_ID);
        *items = None;
        return Ok(());
    }
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }

    let open = MenuItem::with_id(app, "open", open_text(), true, None::<&str>)?;
    let snapshot = MenuItem::with_id(app, "snapshot", snapshot_text(), true, None::<&str>)?;
    let last = MenuItem::with_id(app, "last", last_snapshot_text(), false, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", quit_text(), true, None::<&str>)?;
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
    *items = Some(TrayItems {
        open,
        snapshot,
        last,
        quit,
    });
    Ok(())
}

/// Put the menu in the language now on; does nothing while the tray is off.
pub fn relabel(app: &AppHandle) {
    let menu_state = app.state::<TrayMenu>();
    let items = menu_state.items.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(items) = items.as_ref() {
        let _ = items.open.set_text(open_text());
        let _ = items.snapshot.set_text(snapshot_text());
        let _ = items.last.set_text(last_snapshot_text());
        let _ = items.quit.set_text(quit_text());
    }
}

/// Update the "last snapshot" line; does nothing while the tray is off.
pub fn refresh_last_snapshot(app: &AppHandle) {
    let menu_state = app.state::<TrayMenu>();
    let items = menu_state.items.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(items) = items.as_ref() {
        let _ = items.last.set_text(last_snapshot_text());
    }
}

fn last_snapshot_text() -> String {
    let latest = crate::data_dir()
        .ok()
        .and_then(|dir| Storage::open_if_exists(&dir).ok().flatten())
        .and_then(|storage| storage.latest_snapshot().ok().flatten());
    match latest.and_then(|snapshot| Local.timestamp_millis_opt(snapshot.created_at_ms).single()) {
        Some(at) => {
            let at = at.format("%m/%d %H:%M");
            tr!(format!("上次快照：{at}"), format!("Last snapshot: {at}"))
        }
        None => tr!("还没有快照", "No snapshots yet").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page listens for these by name; nothing else would tell when the
    /// two no longer match.
    #[test]
    fn the_page_listens_for_what_the_tray_sends() {
        for (event, page) in [
            (SNAPSHOT_EVENT, include_str!("../ui/settings.js")),
            (SHOWN_EVENT, include_str!("../ui/app.js")),
        ] {
            assert!(page.contains(&format!("listen('{event}'")), "{event}");
        }
    }
}
