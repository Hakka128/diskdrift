# DiskDrift desktop

A desktop window for DiskDrift, built with [Tauri 2](https://tauri.app). Since
v0.2.0 its Windows installer, `DiskDrift_<version>_x64-setup.exe`, is attached
to every [GitHub release](https://github.com/Hakka128/diskdrift/releases) next
to the CLI archive. How to use it, step by step, is in the Chinese manual,
[`docs/README.zh-CN.md`](../docs/README.zh-CN.md#桌面应用).

It calls the `diskdrift` library directly — no CLI subprocess — and uses the
same data directory as the CLI, so both see the same snapshots. The page is
plain HTML/CSS/JS bundled into the binary, with system fonts only, and a
content security policy that refuses anything that is not local. The one
network request, the optional update check, is made by the Rust side.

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
  largest files the snapshot recorded (`src/space.rs`, `ui/space.js`). A
  click on a tile goes into that directory in place; the trail, a 返回上一级
  (up one level) button, Alt+Up and Backspace come back up. A right-click
  on a tile or a file shows it in File Explorer, copies its path, opens it
  in the drill-down, or moves it to the Recycle Bin.
- **Recycle Bin** (`src/recycle.rs`): never a permanent delete. The
  confirmation shows the item's size, place and time and warns about items
  people regret (virtual disks, mail archives, a Git history, AppData).
  Anything outside the tracked directories, a tracked directory itself, a
  whole drive, system and program folders, users' own folders, DiskDrift's
  data, system files and links are refused, and so is a file that changed
  since the confirmation opened.
- **Replay** (`src/rewind.rs`, `ui/rewind.js`): a folder's direct
  subfolders across the root's snapshots, as tiles coloured by their change
  since the previous snapshot or a reference one the user picks, with a size
  line to scrub or play. Ghost mode lays the tiles out by each folder's
  largest size, so a deleted folder keeps its place. The `rewind` command
  reads one level of one scan method's snapshots from the database (pages of
  120 snapshots that overlap by one, the 256 subfolders that were ever
  largest, the rest grouped), never the live file system; a missing record
  (null) stays apart from an empty folder (0). The space page opens a folder
  in it with "回放这个目录".
- **Drill-down**: click a directory to see which of its subdirectories
  changed, level by level, with its size at each snapshot; open it in the
  file manager.
- **Snapshots**: every snapshot of the root; tick two to compare them; clean
  up old ones by the same three-tier retention policy as `diskdrift prune`
  (previewed, then confirmed); compact the database. Every page that shows
  one root can switch to another.
- **Settings**: fast scans, the tracked directories (adding one, or removing
  one with all its snapshots after a confirmation, never the last), the
  theme and the language, where the data lives, and the version with the
  update check.
- **Updates** (`src/update.rs`, `ui/update.js`), through Tauri's updater
  plugin. Nothing goes online until the user allows it, on a guide page or
  in the settings; then the app fetches
  `releases/latest/download/latest.json` from GitHub at most once a day when
  it opens (or on 检查更新). A new version shows a bar; it downloads only
  after a confirmation, the plugin checks its minisign signature against the
  public key in `tauri.conf.json`, and installing (refused while a snapshot,
  clean-up or compaction runs) closes the app and runs the installer in
  update mode, which keeps the scheduled task, the start-up entry and the
  fast-scan helper. The helper counts as current by its protocol, not the
  app's version, so an update does not ask for administrator rights again.
  A build whose updater has no public key shows none of this, and a
  development build only talks to a test server on 127.0.0.1.
- **Fast scans** (`src/fastscan.rs`): snapshots built from the NTFS volume
  index instead of walking the tree. The app runs without administrator
  rights, so once, with the user's permission, Windows copies a small
  helper to `Program Files\DiskDrift Fast Scan` and registers a task with
  no trigger that runs it elevated. The helper only reads the requested
  drives' index into files there; the app builds its snapshots from them
  and walks whenever that does not work. Uninstalling removes both.
- **Automatic snapshots**: taken by Windows Task Scheduler, not by a process
  that stays running. Switching them on in the settings registers one task
  for the current user (no administrator rights) that starts
  `diskdrift-desktop --scheduled-snapshot` daily or weekly, also catching up
  after a start missed while the computer was off; switching them off deletes
  the task. Each tracked directory can be left out. The settings page shows
  the task as the system really has it, so a task deleted or disabled in Task
  Scheduler shows as off.
- **Clean-up** (`src/clean.rs`, `ui/clean.js`): after a snapshot (and at
  start), the overview's card shows how much junk could go: old files in
  fixed folders of the user's AppData\Local (Temp, the Chromium and Firefox
  caches, npm, pip, crash dumps, user error reports, shader caches) and,
  only when switched on, the Recycle Bin. "清理…" opens a confirmation listing
  each kind with its size and its change over 7 days, taken from the
  snapshots of a tracked folder that holds it. Confirmed kinds are deleted for
  good, file by file, with progress and a stop button. A kind's folder is
  cleaned only when every folder on the way from AppData\Local is a plain
  one (its real path matches), and each file is opened, its real path
  checked, and deleted through that same handle, so no link or junction is
  ever followed, even one put there meanwhile. Stop is honoured before the
  Recycle Bin is emptied. Left alone: files changed in the last 24 hours,
  reparse points (links, junctions, cloud placeholders) and what lies behind
  them, DiskDrift's data directory, a browser's cache while it runs (from
  `tasklist`), and new or non-empty directories. It holds the one-writer
  lock, so it never runs during a snapshot. Settings › 清理 has the check's
  switch and one per kind.
- **Snapshot now**: scans on a background thread, can be cancelled, and
  refreshes when done.
- **First run**: an opening animation (a click or a key skips it), then, with
  no snapshots yet, one page per step: the language, fast scans (when they
  can be set up), a folder (home, the system drive, or any other) and its
  first snapshot, whether to take one every day, and whether to check for
  new versions. Someone who used an older version sees, once, only the new
  settings that apply.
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

The interface is in Simplified Chinese or English (following Windows unless
chosen), light or dark (likewise). The page's wording is keyed by its
Chinese text: `t('…')` looks the English up in `ui/i18n.js`, and
`node scripts/check-i18n.mjs` (run in CI) fails when any text has no
English. The backend's own messages, dialogs and tray menu pick their
language with `tr!` (`src/lang.rs`).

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

In a development build `DISKDRIFT_CLEAN_HOME` points the clean-up at another
folder, used in place of AppData\Local, and leaves the Recycle Bin out, so
trying it never touches your own files.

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
NSIS installer in Simplified Chinese or English, following the Windows
display language.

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
  installer downloads Microsoft's bootstrapper to install it. Apart from
  that, only the app's optional update check goes online.

The first build downloads the NSIS toolchain and Tauri's NSIS helper plugin
from Tauri's GitHub releases into `%LOCALAPPDATA%\tauri` and checks their
hashes.

Tagged releases build the installer the same way and attach it to the GitHub
release, after installing it, starting it once and uninstalling it on the
build machine (`.github/workflows/release.yml`). With the updater's signing
key in the repository secrets (`TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, made with `cargo tauri signer
generate`), the build also signs the installer and the release gets
`latest.json`: the version, the notes (this version's `CHANGELOG.md`
section, and `release-notes/zh-CN/<version>.md` in Chinese when it exists),
the installer's address, signature and size. Once `tauri.conf.json` carries
the public key, a tag build without the secret fails rather than publish a
release installed copies could not update to.

## Layout

- `src/overview.rs`, `src/drill.rs`, `src/snapshots.rs`, `src/rewind.rs` —
  build each page's document from the library's API; `src/choice.rs`
  resolves which two snapshots a page compares.
- `src/settings.rs` — the app's own settings, a `key=value` file
  (`desktop.conf`) in the data directory. `src/scheduler.rs` — the scheduled
  task, through `schtasks.exe`. `src/auto.rs` — the headless scheduled run and
  the state the settings page shows. `src/lock.rs` — one writer at a time
  across processes (a locked file in the data directory), so a manual
  snapshot and the scheduled run never collide.
- `src/tray.rs` — the optional tray icon and its menu.
- `src/clean.rs` — junk cleaning: the kinds, what each holds now, its week
  from the snapshots, and deleting the confirmed ones.
- `src/update.rs` — checking for, downloading and installing updates, and
  when the automatic check is due.
- `src/fastscan.rs` — fast scans: setting the helper up and removing it, the
  helper itself, and the app's side. `src/recycle.rs` — moving to the
  Recycle Bin and what it refuses. `src/lang.rs` — the backend's language.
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
- `ui/` — the page. No framework and no build step: `i18n.js` (the English),
  `app.js` (shared state, helpers, the overview) plus one script per page,
  loaded in order by `index.html`. Every colour is a CSS variable at the top
  of `ui/styles.css`, with the dark theme's values right below.
- `scripts/check-i18n.mjs` — checks that every text of the page has its
  English.
- `installer-hooks.nsh` — what the uninstaller does beyond Tauri's default.
- `icons/` — generated from `icon.svg` with `cargo tauri icon`; the 16-32 px
  sizes come from `icon-small.svg`, which has a heavier ring.
