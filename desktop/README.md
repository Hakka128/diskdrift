# DiskDrift desktop

A desktop window for DiskDrift, built with [Tauri 2](https://tauri.app). It is
an early first cut and is not part of the `diskdrift` CLI releases yet.

It calls the `diskdrift` library directly — no CLI subprocess — and uses the
same data directory as the CLI, so both see the same snapshots. Like the CLI it
makes no network requests: the page is plain HTML/CSS/JS bundled into the
binary, with system fonts only, and a content security policy that refuses
anything that is not local.

## What works

- **Overview**: pick a tracked root and a range (24 hours / 7 days / 30 days)
  and see the total change, the change each snapshot brought, and the
  directories that grew and shrank.
- **Snapshot now**: scans on a background thread, can be cancelled, and
  refreshes when done.
- **First run**: with no snapshots yet, a three-step screen picks a folder
  (home, the system drive, or any other), scans it, and leads into the overview.
- **Own title bar**: the window has no system title bar. The page draws the
  minimize / maximize / close buttons and a drag strip, so its colours run to
  the window's top edge. The window keeps the standard resizable styles, so
  edge resizing and Win + arrow snapping are left to Windows. For the
  Windows 11 snap-layout flyout, an invisible native child window sits over
  the page's maximize button and answers the system's hit test as a maximize
  button (`src/snap_layout.rs`); it also relays hover and click to the page.

Directory drill-down, the snapshot list and settings (automatic snapshots,
start with Windows, tray) are placeholders for now. The interface is in
Simplified Chinese.

## Run it

Windows is the supported platform. You need the Rust toolchain and the
[WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/)
(preinstalled on Windows 11).

```
cargo install tauri-cli --version "^2" --locked
cargo tauri dev
```

or, without the Tauri CLI:

```
cargo run -p diskdrift-desktop
```

`DISKDRIFT_DATA_DIR` is honoured exactly as in the CLI, which is handy for
trying the app against a scratch database.

The desktop crate is a workspace member but not a default one: plain
`cargo build` / `cargo test` at the repository root only touch the CLI. Use
`-p diskdrift-desktop` to build, test or lint the app.

## Layout

- `src/overview.rs` — builds the Overview document from the library's read API.
- `src/main.rs` — the Tauri commands (`overview`, `take_snapshot`,
  `cancel_snapshot`, `pick_folder`, `first_run_roots`,
  `set_maximize_button_area`).
- `src/snap_layout.rs` — the native hit area over the maximize button
  (Windows only; a no-op elsewhere). Its few Win32 declarations are written
  out by hand, so it adds no dependency.
- `capabilities/default.json` — the only permissions the page has: drag,
  toggle maximize, minimize, close, and listening for the maximize button's
  hover state.
- `ui/` — the page. No framework and no build step. Every colour is a CSS
  variable at the top of `ui/styles.css`.
- `icons/` — generated from `icon.svg` with `cargo tauri icon`; the 16-32 px
  sizes come from `icon-small.svg`, which has a heavier ring.
