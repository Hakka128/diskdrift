# DiskDrift desktop

A desktop window for DiskDrift, built with [Tauri 2](https://tauri.app). Since
v0.2.0 its Windows installer, `DiskDrift_<version>_x64-setup.exe`, is attached
to every [GitHub release](https://github.com/Hakka128/diskdrift/releases) next
to the CLI archive. How to use it, step by step, is in the Chinese manual,
[`docs/README.zh-CN.md`](../docs/README.zh-CN.md#桌面应用).

It calls the `diskdrift` library directly — no CLI subprocess — and uses the
same data directory as the CLI, so both see the same snapshots. Like the CLI it
makes no network requests: the page is plain HTML/CSS/JS bundled into the
binary, with system fonts only, and a content security policy that refuses
anything that is not local.

## What works

- **Drives**: every local and removable drive with its size and free space;
  for the one filling up fastest, a free-space line over 7 / 30 / 90 days and
  when it will be full at that rate (`src/drives.rs`, from the volume figures
  each snapshot records); the tracked directories on each drive; drives a
  tracked directory lives on that are not connected, with what their last
  snapshot found. Network drives are left out, as a disconnected one can
  hang the query.
- **Overview**: pick a tracked root and a range (24 hours / 7 days / 30 days,
  or two snapshots picked by hand) and see the total change, the change each
  snapshot brought, and the directories that grew and shrank.
- **Space usage**: what takes the room in a tracked directory at its latest
  snapshot, as a squarified treemap of its direct children (the smallest
  grouped as one tile) tinted by their change over 7 or 30 days, and the
  largest files the snapshot recorded, each with a button that opens its
  folder (`src/space.rs`, `ui/space.js`).
- **Drill-down**: click a directory to see which of its subdirectories
  changed, level by level, with its size at each snapshot; open it in the
  file manager.
- **Snapshots**: every snapshot of the root; tick two to compare them; clean
  up old ones by the same three-tier retention policy as `diskdrift prune`
  (previewed, then confirmed); compact the database.
- **Settings**: the tracked directories, adding one, and where the data lives.
- **Automatic snapshots**: taken by Windows Task Scheduler, not by a process
  that stays running. Switching them on in the settings registers one task
  for the current user (no administrator rights) that starts
  `diskdrift-desktop --scheduled-snapshot` daily or weekly, also catching up
  after a start missed while the computer was off; switching them off deletes
  the task. Each tracked directory can be left out. The settings page shows
  the task as the system really has it, so a task deleted or disabled in Task
  Scheduler shows as off.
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

- **Tray** (off by default): with "keep in the tray" on, closing the window
  hides it and a tray icon offers open / snapshot now / last snapshot / quit;
  "start with Windows" registers a start-up entry that launches the app
  hidden. The tray is only an entry point: it never takes snapshots on a
  timer, that is the scheduled task's job alone. Starting the program while
  it is already running brings the existing window to the front.

The interface is in Simplified Chinese.

The scheduled task points at the program file that registered it. A
development build therefore registers a task under its own name
("… (development build)") that breaks when the file moves; an installed
build points at the install location.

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

## Build the installer

From `desktop/`:

```
cargo tauri build
```

writes `target/release/bundle/nsis/DiskDrift_<version>_x64-setup.exe`, an
NSIS installer in Simplified Chinese, the app's only language. (With a second
language in the list the installer follows the Windows display language, so
an English Windows would get an English installer for a Chinese app.)

- It installs for the current user only and needs no administrator rights.
- Uninstalling removes the program, its shortcuts, the start-up entry and
  the scheduled task for automatic snapshots (`installer-hooks.nsh`). The
  snapshot database stays: the command-line tool shares it. The uninstaller's
  "delete application data" box only clears the app's WebView cache.
- Installing over an existing copy keeps the scheduled task and the start-up
  entry when the installer runs silently (`/S`) or the user picks "do not
  uninstall". Its "uninstall before installing" choice is a real uninstall:
  both are removed, and the settings page then shows them off until they
  are switched on again.
- `/S` installs silently and `/D=<folder>` (last on the line, unquoted)
  picks the folder; `uninstall.exe /S` removes it silently.
- The installer is not code-signed, so Windows SmartScreen warns about it
  when it has been downloaded from the internet.
- If the WebView2 runtime is missing (it ships with Windows 11), the
  installer downloads Microsoft's bootstrapper to install it. That is the
  only time anything here goes online; the app itself never does.

The first build downloads the NSIS toolchain and Tauri's NSIS helper plugin
from Tauri's GitHub releases into `%LOCALAPPDATA%\tauri` and checks their
hashes.

Tagged releases build the installer the same way and attach it to the GitHub
release, after installing it, starting it once and uninstalling it on the
build machine (`.github/workflows/release.yml`).

## Layout

- `src/overview.rs`, `src/drill.rs`, `src/snapshots.rs` — build each page's
  document from the library's API; `src/choice.rs` resolves which two
  snapshots a page compares.
- `src/settings.rs` — the app's own settings, a `key=value` file
  (`desktop.conf`) in the data directory. `src/scheduler.rs` — the scheduled
  task, through `schtasks.exe`. `src/auto.rs` — the headless scheduled run and
  the state the settings page shows. `src/lock.rs` — one writer at a time
  across processes (a locked file in the data directory), so a manual
  snapshot and the scheduled run never collide.
- `src/tray.rs` — the optional tray icon and its menu.
- `src/main.rs` — the Tauri commands: reading (`overview`, `inspect`,
  `snapshots`, `auto_state`, `tray_state`), writing (`take_snapshot`,
  `cancel_snapshot`, `clean_up_snapshots`, `compact_database`; one writer at a
  time), settings (`set_auto_snapshot`, `set_root_auto`, `set_tray`), and the
  window's own needs
  (`pick_folder`, `open_folder`, `first_run_roots`,
  `set_maximize_button_area`). With `--scheduled-snapshot` the program takes
  the scheduled snapshots and exits without opening a window.
- `src/snap_layout.rs` — the native hit area over the maximize button
  (Windows only; a no-op elsewhere). Its few Win32 declarations are written
  out by hand, so it adds no dependency.
- `capabilities/default.json` — the only permissions the page has: drag,
  toggle maximize, minimize, close, and listening for the maximize button's
  hover state.
- `ui/` — the page. No framework and no build step: `app.js` (shared state,
  helpers, the overview) plus one script per page, loaded in order by
  `index.html`. Every colour is a CSS variable at the top of `ui/styles.css`.
- `installer-hooks.nsh` — what the uninstaller does beyond Tauri's default.
- `icons/` — generated from `icon.svg` with `cargo tauri icon`; the 16-32 px
  sizes come from `icon-small.svg`, which has a heavier ring.
