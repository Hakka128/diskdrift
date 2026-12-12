//! Windows 11 snap layouts for the page's own maximize button.
//!
//! The window has no system title bar and the page fills it, so Windows has no
//! idea where "the maximize button" is. It offers the snap-layout flyout only
//! where a window answers `HTMAXBUTTON` to `WM_NCHITTEST`. This module lays an
//! invisible native child window exactly over the page's maximize button to
//! give that answer.
//!
//! The child window then receives the mouse there instead of the page, so it
//! also does what the page's button no longer can: it tells the page when to
//! draw the button hovered or pressed (`maximize-button` event) and performs
//! the click.
//!
//! This is the "input sink" technique Windows Terminal uses for its custom
//! title bar (<https://github.com/microsoft/terminal>, MIT); the code is ours.
//! The Win32 declarations are written out by hand to keep the crate free of
//! extra dependencies; they match `windows-sys`.
//!
//! On other platforms, and on Windows versions without the flyout, nothing
//! changes: the button behaves as before.

use serde::Deserialize;
use tauri::WebviewWindow;

/// Event sent to the page with the button state to draw: `idle`, `hover` or
/// `pressed`.
pub const STATE_EVENT: &str = "maximize-button";

/// The maximize button's box in CSS pixels. `right` is the gap between the
/// button's right edge and the window's right edge: the buttons are anchored
/// to the top-right corner, so this box survives any resize unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct ButtonArea {
    pub right: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// A rectangle in physical pixels of the window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where the hit area goes for a client area `client_width` physical pixels
/// wide at `scale` (1.0 = 96 dpi). `None` when the box is unusable or does not
/// fit (a minimized window has no client area).
pub fn place(area: ButtonArea, client_width: i32, scale: f64) -> Option<PixelRect> {
    let values = [area.right, area.top, area.width, area.height, scale];
    if values.iter().any(|v| !v.is_finite()) || scale <= 0.0 {
        return None;
    }
    if area.right < 0.0 || area.top < 0.0 || area.width <= 0.0 || area.height <= 0.0 {
        return None;
    }
    // Round the edges, not the sizes, so neighbours never overlap or gap.
    let client = f64::from(client_width);
    let left = (client - (area.right + area.width) * scale).round();
    let right = (client - area.right * scale).round();
    let top = (area.top * scale).round();
    let bottom = ((area.top + area.height) * scale).round();
    if left < 0.0 || right <= left || bottom <= top {
        return None;
    }
    Some(PixelRect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as i32,
        height: (bottom - top) as i32,
    })
}

/// Create the (still hidden) hit area for `window`. Call once, on the main
/// thread, after the window exists.
pub fn attach(window: &WebviewWindow) {
    imp::attach(window);
}

/// The page reports where its maximize button is; the hit area moves there
/// and follows the window from then on. Call on the main thread.
pub fn set_button_area(area: ButtonArea) {
    imp::set_button_area(area);
}

#[cfg(not(windows))]
mod imp {
    use super::{ButtonArea, WebviewWindow};

    pub fn attach(_window: &WebviewWindow) {}
    pub fn set_button_area(_area: ButtonArea) {}
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};

    use tauri::{AppHandle, Emitter, Manager, WebviewWindow, WindowEvent};

    use super::{place, ButtonArea, STATE_EVENT};

    // ── Win32, as declared in windows-sys ────────────────────────────────

    type Hwnd = *mut c_void;
    type Wparam = usize;
    type Lparam = isize;
    type Lresult = isize;
    type WndProc = unsafe extern "system" fn(Hwnd, u32, Wparam, Lparam) -> Lresult;

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        wnd_proc: Option<WndProc>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: *mut c_void,
        icon: *mut c_void,
        cursor: *mut c_void,
        background: *mut c_void,
        menu_name: *const u16,
        class_name: *const u16,
        icon_small: *mut c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct TrackMouseEventW {
        cb_size: u32,
        flags: u32,
        hwnd_track: Hwnd,
        hover_time: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(class: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Hwnd,
            menu: *mut c_void,
            instance: *mut c_void,
            param: *const c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> Lresult;
        fn SetWindowPos(
            hwnd: Hwnd,
            insert_after: Hwnd,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
        fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn IsZoomed(hwnd: Hwnd) -> i32;
        fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> i32;
        fn TrackMouseEvent(event: *mut TrackMouseEventW) -> i32;
        fn GetDpiForWindow(hwnd: Hwnd) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    }

    const CS_DBLCLKS: u32 = 0x0008;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    const HWND_TOP: Hwnd = null_mut();
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const SWP_HIDEWINDOW: u32 = 0x0080;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_NCMOUSEMOVE: u32 = 0x00A0;
    const WM_NCLBUTTONDOWN: u32 = 0x00A1;
    const WM_NCLBUTTONUP: u32 = 0x00A2;
    const WM_NCLBUTTONDBLCLK: u32 = 0x00A3;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const WM_NCMOUSELEAVE: u32 = 0x02A2;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const SC_MAXIMIZE: usize = 0xF030;
    const SC_RESTORE: usize = 0xF120;
    const HTTRANSPARENT: Lresult = -1;
    const HTMAXBUTTON: usize = 9;
    const TME_LEAVE: u32 = 0x0002;
    const TME_NONCLIENT: u32 = 0x0010;
    const SM_CYFRAME: i32 = 33;
    const DEFAULT_DPI: f64 = 96.0;

    // ── state ────────────────────────────────────────────────────────────

    const IDLE: u8 = 0;
    const HOVER: u8 = 1;
    const PRESSED: u8 = 2;

    /// The one hit area of the one window. Window handles are kept as integers
    /// so the struct can live in a static; they are only used on the main
    /// thread, which owns both windows.
    struct HitArea {
        child: isize,
        parent: isize,
        app: AppHandle,
        window_label: String,
        area: Mutex<Option<ButtonArea>>,
        hovered: AtomicBool,
        pressed: AtomicBool,
        /// A `WM_NCMOUSELEAVE` has been requested and not yet delivered.
        tracking: AtomicBool,
        /// The state the page was last told to draw.
        shown: AtomicU8,
    }

    static HIT_AREA: OnceLock<HitArea> = OnceLock::new();

    impl HitArea {
        /// Tell the page which state to draw, if it changed.
        fn publish(&self) {
            let state = if self.pressed.load(Ordering::Relaxed) {
                PRESSED
            } else if self.hovered.load(Ordering::Relaxed) {
                HOVER
            } else {
                IDLE
            };
            if self.shown.swap(state, Ordering::Relaxed) == state {
                return;
            }
            let name = match state {
                PRESSED => "pressed",
                HOVER => "hover",
                _ => "idle",
            };
            // A page that is gone has nothing to redraw.
            let _ = self
                .app
                .emit_to(self.window_label.as_str(), STATE_EVENT, name);
        }

        fn release(&self) {
            self.hovered.store(false, Ordering::Relaxed);
            self.pressed.store(false, Ordering::Relaxed);
            self.publish();
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn attach(window: &WebviewWindow) {
        if HIT_AREA.get().is_some() {
            return;
        }
        let Ok(parent) = window.hwnd() else {
            return;
        };
        let parent = parent.0 as Hwnd;

        // SAFETY: plain window-class registration and child-window creation
        // with valid, NUL-terminated strings that outlive the calls. A zero
        // size and no WS_VISIBLE keep the window out of the way until the page
        // reports where the button is.
        let child = unsafe {
            let instance = GetModuleHandleW(null());
            let class_name = wide("DiskDriftMaximizeHitArea");
            let class = WndClassExW {
                cb_size: std::mem::size_of::<WndClassExW>() as u32,
                style: CS_DBLCLKS,
                wnd_proc: Some(hit_area_proc),
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: null_mut(),
                cursor: null_mut(),
                background: null_mut(),
                menu_name: null(),
                class_name: class_name.as_ptr(),
                icon_small: null_mut(),
            };
            RegisterClassExW(&class);
            // A plain child window with no background brush that never paints,
            // like Tauri's own resize-border window: the webview's content is
            // composed over it, so the page's button stays visible, while the
            // mouse goes to this window. (A layered child would need a
            // Windows 8+ compatibility entry in the application manifest.)
            let child = CreateWindowExW(
                0,
                class_name.as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                parent,
                null_mut(),
                instance,
                null(),
            );
            if child.is_null() {
                return;
            }
            child
        };

        let hit_area = HitArea {
            child: child as isize,
            parent: parent as isize,
            app: window.app_handle().clone(),
            window_label: window.label().to_string(),
            area: Mutex::new(None),
            hovered: AtomicBool::new(false),
            pressed: AtomicBool::new(false),
            tracking: AtomicBool::new(false),
            shown: AtomicU8::new(IDLE),
        };
        if HIT_AREA.set(hit_area).is_err() {
            return;
        }

        // Follow the window: resize, maximize / restore, a move to a monitor
        // with another scale.
        window.on_window_event(|event| {
            if matches!(
                event,
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
            ) {
                reposition();
            }
        });
    }

    pub fn set_button_area(area: ButtonArea) {
        let Some(hit_area) = HIT_AREA.get() else {
            return;
        };
        *hit_area.area.lock().unwrap_or_else(PoisonError::into_inner) = Some(area);
        reposition();
    }

    /// Put the hit area over the button for the window's current size and
    /// scale, on top of the webview; hide it when there is nowhere to put it.
    fn reposition() {
        let Some(hit_area) = HIT_AREA.get() else {
            return;
        };
        // Copy out: SetWindowPos below re-enters the window procedure.
        let area = *hit_area.area.lock().unwrap_or_else(PoisonError::into_inner);
        let parent = hit_area.parent as Hwnd;
        let child = hit_area.child as Hwnd;

        // SAFETY: both handles belong to windows this thread owns; the calls
        // only read their geometry and move the child.
        unsafe {
            let mut client = Rect::default();
            let placed = if GetClientRect(parent, &mut client) == 0 {
                None
            } else {
                let scale = f64::from(GetDpiForWindow(parent)) / DEFAULT_DPI;
                area.and_then(|area| place(area, client.right - client.left, scale))
            };
            match placed {
                Some(rect) => SetWindowPos(
                    child,
                    HWND_TOP,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ),
                None => SetWindowPos(
                    child,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW,
                ),
            };
        }
    }

    /// Window procedure of the hit area.
    ///
    /// SAFETY: called by the system on the thread that created the window,
    /// with that window's handle.
    unsafe extern "system" fn hit_area_proc(
        hwnd: Hwnd,
        msg: u32,
        wparam: Wparam,
        lparam: Lparam,
    ) -> Lresult {
        let Some(hit_area) = HIT_AREA.get() else {
            // Messages sent while the window is still being created.
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        let parent = hit_area.parent as Hwnd;

        match msg {
            WM_NCHITTEST => {
                // While not maximized, the top few pixels of the window are
                // its resize edge, served by Tauri's border window under this
                // one. Stay out of its way.
                if IsZoomed(parent) == 0 {
                    let screen_y = i32::from((lparam >> 16) as i16);
                    let mut rect = Rect::default();
                    if GetWindowRect(hwnd, &mut rect) != 0 {
                        let edge = GetSystemMetricsForDpi(SM_CYFRAME, GetDpiForWindow(hwnd));
                        if screen_y < rect.top + edge {
                            return HTTRANSPARENT;
                        }
                    }
                }
                return HTMAXBUTTON as Lresult;
            }

            WM_NCMOUSEMOVE if wparam == HTMAXBUTTON => {
                // Ask for a leave message once, so the hover always ends; a
                // fast mouse can leave without another move reaching us.
                if !hit_area.tracking.swap(true, Ordering::Relaxed) {
                    let mut track = TrackMouseEventW {
                        cb_size: std::mem::size_of::<TrackMouseEventW>() as u32,
                        flags: TME_LEAVE | TME_NONCLIENT,
                        hwnd_track: hwnd,
                        hover_time: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
                hit_area.hovered.store(true, Ordering::Relaxed);
                hit_area.publish();
                // Falls through to the default procedure: the system's own
                // handling of a hovered maximize button includes the flyout.
            }

            WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
                hit_area.tracking.store(false, Ordering::Relaxed);
                hit_area.release();
            }

            // The default procedure would draw a classic caption button and
            // run its own click loop here, so presses are handled by hand.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam == HTMAXBUTTON => {
                hit_area.pressed.store(true, Ordering::Relaxed);
                hit_area.publish();
                return 0;
            }

            WM_NCLBUTTONUP if wparam == HTMAXBUTTON => {
                // Only a press that began on the button counts as a click.
                let clicked = hit_area.pressed.swap(false, Ordering::Relaxed);
                hit_area.publish();
                if clicked {
                    let command = if IsZoomed(parent) != 0 {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    // Posted, not sent: the window resizes after this returns.
                    PostMessageW(parent, WM_SYSCOMMAND, command, 0);
                }
                return 0;
            }

            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUTTON: ButtonArea = ButtonArea {
        right: 46.0,
        top: 0.0,
        width: 46.0,
        height: 36.0,
    };

    #[test]
    fn sits_left_of_the_close_button_at_100_percent() {
        assert_eq!(
            place(BUTTON, 1360, 1.0),
            Some(PixelRect {
                x: 1268,
                y: 0,
                width: 46,
                height: 36
            })
        );
    }

    #[test]
    fn follows_the_right_edge_when_the_window_grows() {
        let wide = place(BUTTON, 2560, 1.0).unwrap();
        assert_eq!((wide.x, wide.width), (2560 - 92, 46));
    }

    #[test]
    fn scales_with_the_monitor() {
        // 150%: the same window is 2040 physical pixels wide.
        assert_eq!(
            place(BUTTON, 2040, 1.5),
            Some(PixelRect {
                x: 1902,
                y: 0,
                width: 69,
                height: 54
            })
        );
    }

    #[test]
    fn fractional_scales_round_edges_so_neighbours_meet() {
        // 125%: 46 CSS px is 57.5 physical px. The maximize button's right
        // edge must be exactly the close button's left edge.
        let maximize = place(BUTTON, 1700, 1.25).unwrap();
        let close = place(
            ButtonArea {
                right: 0.0,
                ..BUTTON
            },
            1700,
            1.25,
        )
        .unwrap();
        assert_eq!(maximize.x + maximize.width, close.x);
        assert_eq!(close.x + close.width, 1700);
        assert_eq!(maximize.height, 45);
    }

    #[test]
    fn nothing_to_place_without_room_or_a_sane_box() {
        // Minimized: no client area.
        assert_eq!(place(BUTTON, 0, 1.0), None);
        // Narrower than the buttons.
        assert_eq!(place(BUTTON, 60, 1.0), None);
        for bad in [
            ButtonArea {
                width: 0.0,
                ..BUTTON
            },
            ButtonArea {
                height: -1.0,
                ..BUTTON
            },
            ButtonArea {
                right: f64::NAN,
                ..BUTTON
            },
            ButtonArea {
                top: f64::INFINITY,
                ..BUTTON
            },
        ] {
            assert_eq!(place(bad, 1360, 1.0), None, "{bad:?}");
        }
        assert_eq!(place(BUTTON, 1360, 0.0), None);
    }
}
