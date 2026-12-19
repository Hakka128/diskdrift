# Changelog

All notable changes to DiskDrift are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.1] — 2026-12-19

Fixes to the clean-up added in 0.7.0; if you use 0.7.0, update before you
clean again. No database change: 0.6.x and 0.7.x share the database.

### Fixed

- Desktop app, clean-up: a junk folder reached through a link or junction
  anywhere on the way (for example Chrome's `User Data` or the `pip`
  folder moved to another drive) is no longer cleaned. 0.7.0 checked only
  the last folder and could delete files behind such a junction for good.
- Clean-up: each file is opened, its real location checked and only then
  deleted through the same handle, so a junction put in place during a clean
  is not followed either.
- Clean-up: DiskDrift's data folder is recognized also when the path that
  names it is a junction or other alias, so the snapshot database is never
  cleaned.
- Clean-up: Stop is honoured before the Recycle Bin is emptied, also when
  it was pressed while the junk was still being looked for, or when only
  the Recycle Bin was chosen.

## [0.7.0] — 2026-12-19

The desktop app finds junk and cleans it after you confirm. No database
change: 0.6.x and 0.7.0 share the database.

### Added

- Desktop app: clean-up. After a snapshot the overview shows how much junk
  could go, such as temporary files and browser caches, and which kinds grew
  most this week.
- Clean… lists each kind with its size and its change over 7 days. Untick
  any you want to keep, and confirm to delete the rest for good.
- Files changed in the last 24 hours, files in use, links, DiskDrift's own
  data and the cache of a browser that is open are left alone.
- Settings › 清理 (Clean-up) chooses which kinds count, or turns the check off.
  The Recycle Bin counts only if you switch it on.

## [0.6.1] — 2026-12-18

A replay page in the desktop app. No database change: 0.6.0 and 0.6.1 share
the database.

### Added

- Desktop app: a new 回放 (Replay) page plays a folder's history snapshot
  by snapshot. Drag along the size line or press 播放 (Play).
- Each subfolder is coloured by how it changed since the previous snapshot,
  or since a reference snapshot you pick.
- Ghost mode (幽灵模式) keeps folders that were deleted in place, so you can
  see what is gone.
- 空间占用 (Space) has a 回放这个目录 (Replay this folder) button.

## [0.6.0] — 2026-12-15

Faster pages and, for many folders, snapshots in milliseconds. **The first
start upgrades the database to schema v7, and 0.5.0 and earlier can no longer
open it.** Your snapshots are kept. To be able to go back, close DiskDrift
and copy the data folder first (设置 → 数据 shows where it is).

### Changed

- Pages open faster. On a database of 800,000 folders and 15 snapshots,
  comparing two snapshots went from 435 ms to 7 ms and drilling into a folder
  from 295 ms to 8 ms.
- The first start upgrades the database once (1.7 s for 291 MB, which grew to
  321 MB). Earlier versions cannot open it afterwards, so update the desktop
  app and the command-line tool together.
- Desktop app: fast scans ask for administrator rights once more (设置 →
  快速扫描 → 重新授权). Until then they go on reading the whole drive index.
- Folders with thousands of direct subfolders open faster: working out what
  grew in one with 34,000 takes about half the time.

### Added

- Fast scans take up where the last one ended: Windows' own change journal
  (the NTFS USN journal) names the folders that changed, and only those are
  read again. A snapshot of such a folder takes milliseconds instead of
  seconds. Files that programs keep open, such as logs, databases and disk
  images, are measured again each time, and the whole index is still read at
  least once a day. Folders holding hard-linked files, which package managers
  like npm and pnpm make in large numbers, are read in full as before.
  DiskDrift only reads the journal and never creates or changes it. See
  [the backend notes](docs/backend-index.md).

### Fixed

- Desktop app: opened from the tray, the window could go on showing the
  snapshot from before it was closed, although a newer automatic one was
  there. It now loads the newest every time.
- Desktop app: in the space view, a folder with a tiny share no longer
  sticks out past the right or bottom edge of the map.
- Fast scans: a folder made just after the drive index was read could, in
  rare cases, be taken for a deleted one that had the same number. It is now
  scanned folder by folder.
- Release workflow: the command-line tool's Windows download is a real zip.
  Up to 0.4.1 it was a tar file named `.zip`, which File Explorer and
  PowerShell cannot open; the 0.5.0 zip was repackaged from the same
  program before that release was published.

### For developers

- Desktop backend: paged directory, file, cleanup candidate and history
  queries and a bounded space summary. No page uses them yet.
- Library: `rules` explains matches against a Windows file subset of Winapp2
  and CleanerML. The [rule import example](docs/rules.md) reports unsupported
  entries without scanning the machine. Nothing is cleaned up.

### Documentation

- A website for the project, in English and Simplified Chinese (`site/`):
  what the app shows, how it works, what stays on your computer, and the
  downloads of the newest release. GitHub Pages publishes it from
  `.github/workflows/site.yml` at <https://hakka128.github.io/diskdrift/>,
  and the README and the Chinese manual link to it.
- The website shows the 45-second film of the app, in each language, above
  the screenshots.
- README: an animated demo of the desktop app (sample data) replaces the
  overview screenshot, and the download table no longer says the app is in
  Simplified Chinese only: it is in English too, since 0.4.0.

## [0.5.0] — 2026-12-13

Updates from inside the desktop app. No schema change: 0.4.x and 0.5.0 share
the database. 0.5.0 is the first version that can update itself; earlier
versions update to it by running its installer.

### Added

- Desktop app: updates from inside the app. The first-run guide, and the
  guide after an upgrade, ask whether to check for new versions; with that
  allowed, the app asks GitHub at most once a day when it opens (设置 → 关于
  has the switch and a 检查更新 button). A new version shows a bar at the
  bottom; it downloads only when you confirm, is installed only if its
  signature matches the key built into the app, and the app opens again on
  the new version with snapshots and settings kept. This is DiskDrift's
  first network access, and it is off until you allow it.

### Changed

- Desktop app: the fast-scan helper counts as current by its protocol, not
  the app version, so an update no longer asks for administrator rights to
  set it up again.
- Release workflow: signs the installer for the updater and publishes
  `latest.json` with each release.

## [0.4.1] — 2026-12-13

Fixes from an external code audit of 0.4.0, and clearer pages after the
switch to fast scans. No schema change: 0.4.0 and 0.4.1 share the database.

### Fixed

- Desktop app: after the first snapshot read another way (fast scan or
  not), 概览 says there is nothing to compare yet and that the next snapshot
  brings the changes (it showed only the size), and 目录下钻 no longer says
  the root has a single snapshot.
- Desktop app: changes compare snapshots read the same way (walk or fast
  scan), as the totals already did: the overview's per-snapshot chart, the
  快照 page's change since the previous snapshot (now against the previous
  one read the same way) and the 磁盘 page's 7-day change. A hand-picked
  pair read different ways is still compared, and its caption says so.
- Desktop app, Recycle Bin (from an external code audit):
  - an item is moved only if it is still the one confirmed: another file or
    directory in its place, a file now a directory, or a changed file is
    refused (type and identity are checked, directories too);
  - refused as well: a folder holding another tracked directory, anything
    inside DiskDrift's data folder, and a path reached through a link;
  - and anything the drive's Recycle Bin would not take (no Recycle Bin on
    the drive, set to delete at once, or too big), so nothing is deleted for
    good; "moved" is reported only when the Recycle Bin got the item,
    otherwise the page says it could not be confirmed;
  - a file restored from the Recycle Bin gets its actions back once a newer
    snapshot shows it.
- Desktop app, 空间占用: a directory whose files are all too small for the
  recorded largest files says so instead of "no files", and a snapshot of
  only empty files no longer reads as taken before the update.
- Desktop app: a fast scan cancelled or timed out leaves no volume index
  behind: what the helper writes after the app stopped waiting is removed,
  and leftovers older than 15 minutes are cleared before the next request.
- Clean-up (CLI and desktop): a plan is checked inside the transaction that
  deletes, so a plan made before other writes cannot delete another root's
  newer snapshot (SQLite may reuse a deleted snapshot's number); it deletes
  nothing and says to plan again. Removing a tracked folder checks the same
  way.
- Windows: a folder renamed only in letter case keeps one history, also when
  the name has non-ASCII letters (`Été` → `été`), and a tracked root renamed
  only in case keeps its first spelling (two folders really differing in
  case stay apart). The 磁盘 page counts two stored spellings of one root
  once.

### Changed

- Updated `serde` to 1.0.230 and `pin-project-lite` to 0.2.19 (the locked
  versions were yanked) and `rustix` to 1.1.6 (a soundness advisory).
- SECURITY.md lists 0.4.x as supported; the privacy notes describe the
  largest-file records and the fast-scan index files.

## [0.4.0] — 2026-12-12

Scans read the NTFS volume index, and the desktop app can too after one
permission; the space page drills down and moves things to the Recycle Bin;
the app comes in English and in a dark theme. The database schema moves to
version 5: once this version has opened a database, 0.3.x can no longer
open it.

### Added

- Scans read the NTFS volume index (the MFT) when they can: on Windows,
  with administrator rights, on an NTFS drive. On a 480 GB system drive
  with two million files this takes about 4 seconds instead of about 40,
  with the same result. Otherwise, or if reading the index fails for any
  reason, the scan walks the directories as before. The environment
  variable `DISKDRIFT_SCAN_METHOD` set to `walk` or `index` forces one.
- Desktop app: fast scans. The app runs without administrator rights, so
  it offers to set them up (a page of the first run, then a floating bar at
  the bottom on each start until they are): Windows asks once, then a small
  helper is copied to `Program Files\DiskDrift Fast Scan` and a task with
  no trigger is registered to run it with administrator rights. The helper
  only reads the requested drives' index into files there; the app builds
  its snapshots from them, manual and automatic alike, and walks whenever
  that does not work. A 扫描方式 panel in the settings shows the state and
  switches fast scans off. Uninstalling asks Windows once more, to remove
  the helper and the task.
- Desktop app: the first snapshot read another way than the ones before it
  (fast scan or not) is shown as it is on the overview instead of being
  compared with them.
- Desktop app, 空间占用: clicking a tile goes into that directory in place,
  and a trail above the treemap goes back up; the page shows that
  directory's parts, their change and its own largest files. A right-click
  on a tile or a file (or its ⋯ button) can show it in File Explorer, copy
  its path, open it in the drill-down, or move it to the Recycle Bin.
- Desktop app: moving to the Recycle Bin, never deleting for good. A
  confirmation shows the item's size, place and time, warns about items
  people often regret (Docker and WSL disks, virtual machine disks, Outlook
  archives, a Git history, AppData), and says the space returns only once
  the Recycle Bin is emptied. Refused: anything outside the tracked
  directories, the tracked directories themselves, whole drives, system
  and program folders, users' own folders, anything holding DiskDrift's
  data, system files, links, and a file that changed since the
  confirmation opened. Windows itself asks before deleting for good an
  item too big for the Recycle Bin.
- Desktop app: an opening animation (2.5 s; a click or a key skips it) each
  time the window opens at start-up, and a first run of one page per step:
  the language, fast scans, the directory to track and its first snapshot,
  and whether to take one every day.
- Desktop app: someone who used an older version sees, once, a guide with
  only the new settings that apply (the language, fast scans not set up,
  daily snapshots off), one page each; skipping it counts as seen.
- Desktop app: English. The interface, its messages, the tray menu and the
  installer come in Simplified Chinese or English, following Windows unless
  chosen otherwise on the first run or in 设置 › 外观与语言 (Settings ›
  Appearance and language). A check in CI fails when any text has no
  English.
- Desktop app: a dark theme. Light, dark, or as Windows is (the default), in
  the same panel.
- Desktop app: a tracked directory can be removed, from its ⋯ menu in the
  settings. A confirmation says how many snapshots go and about how much of
  the database they take; then exactly those snapshots are deleted, and
  nothing at all if one was taken meanwhile. Never the last tracked
  directory, never a file.
- Desktop app, 空间占用: a 返回上一级 (up one level) button beside the trail;
  Alt+Up and Backspace do the same.
- Desktop app: 快照 and 目录下钻 can switch the tracked directory, like 概览
  and 空间占用.

### Changed

- Each snapshot records how it was read (schema version 5: once this version
  has opened a database, 0.3.x can no longer open it). The volume index also
  counts folders a walk cannot open, so changes are only computed between
  snapshots read the same way, and size histories show the snapshots read
  like the latest one: the first snapshot after a switch starts the
  comparison over instead of showing those folders as growth. `snapshot`
  says which way it read the tree, and its JSON report gains `scan_method`.
- Desktop app: the time of the automatic snapshot is picked in a 24-hour
  field (hours, and minutes in fives) instead of the system's time control,
  which showed AM/PM; the retention day counts get − and + buttons.
- Snapshots record more of the largest files: besides the 200 largest of
  the whole tree, the 10 largest below every directory of at least 100 MiB,
  so a directory deep in the tree has its own list. On a 480 GB system
  drive with two million files this is about 8,400 files a snapshot, and
  the scan takes no measurably longer.

## [0.3.0] — 2026-12-12

Two new pages in the desktop app, 磁盘 and 空间占用, and the data behind
them. The database schema moves to version 4: once this version has opened
a database, 0.2.x can no longer open it.

### Added

- Desktop app: a 空间占用 (space usage) page. A treemap shows what takes the
  room in a tracked directory at its latest snapshot, each tile tinted by how
  that part changed over 7 or 30 days (or not tinted); clicking a tile opens
  its drill-down. Below it, the largest files the snapshot recorded, each
  with a button that opens its folder.
- Desktop app: a 磁盘 (drives) page, first in the sidebar. It lists every
  local and removable drive with its size and free space, leads with the one
  that will be full soonest (a free-space line over 7, 30 or 90 days and the
  day it runs out at that rate), splits it into tracked directories, the rest
  and free space, and lists the tracked directories on each drive. Drives a
  tracked directory lives on that are not connected show what their last
  snapshot found.
- Library: `volume::list` (the computer's local and removable drives) and
  `volume::drive_of`.
- Each snapshot also records the size and free space of the volume holding
  its root (Windows; elsewhere nothing is recorded yet) and its 200 largest
  files (directory, name, size, modification time). Scanning is no slower:
  about 134 ms for a 300,000-file tree, with and without it.
- Library: `Storage::largest_files`, `Storage::volume_series`,
  `Storage::save_snapshot_with`, `volume::space_of`, and
  `forecast::forecast`, which estimates when a volume fills up from the free
  space its snapshots recorded.

### Changed

- The database schema is now version 4. A database opened by this version is
  upgraded automatically and can no longer be opened by 0.2.1 or older.

## [0.2.1] — 2026-12-12

Fixes from an external code audit of 0.2.0, updated SQLite and serde_json,
and CI for the desktop app. The database format is unchanged.

### Fixed

- Clean-up no longer gets stuck after the computer's clock was set back. The
  plan now treats the highest snapshot id as each directory's latest, as the
  rest of DiskDrift does; before, `prune --apply` and the desktop app's
  clean-up refused the whole plan, for every directory, until that directory
  was scanned again.
- `prune` preview: the command it prints to apply the plan now carries the
  same `--data-dir` and retention flags as the preview. It used to print a
  bare `diskdrift prune --apply`, which works on the default database with the
  default policy. The preview also shows the database path and the policy,
  and prints no command when nothing would be removed.
- `prune --apply --json` prints its report only after the snapshots are
  deleted. If the deletion fails, stdout stays empty and the exit code is 1;
  it used to print `"applied": true` first.
- `init` no longer suggests copying old WhyBig data over a database that
  already holds snapshots.
- `--since` with a non-ASCII unit, such as `7天`, is rejected as an invalid
  duration instead of crashing.
- `compact` reports the file size after the write-ahead log is folded back
  in, with the size before; it used to report a size from before the file
  shrank.
- Windows: a directory renamed only in letter case (`Cache` → `cache`) is the
  same directory. `diff`, `top` and `inspect` used to show it as one directory
  gone and another of the same size added (and `top` ranked it as the biggest
  growth); `history` read 0 for every snapshot before the rename. Names that
  differ only in case inside one snapshot (a case-sensitive folder) are still
  kept apart. `history` matches other spellings by ASCII case only.
- Two processes opening a database from an older DiskDrift at the same time,
  such as the desktop app and a scheduled snapshot right after an upgrade, no
  longer make one of them fail with "table paths already exists": each
  upgrade step re-reads the schema version once it holds the write lock.
- A database from a newer DiskDrift is refused before anything in it is
  changed; it used to be switched to WAL mode first.
- Desktop app: switching automatic snapshots off, or a directory's "自动拍"
  switch, while a scheduled run is waiting for the app to finish writing now
  stops that run (or skips that directory). It used to go ahead with the
  settings it had read before waiting.
- Desktop app, settings page, automatic snapshots:
  - the check that the scheduled task points at this program and data
    folder compares whole paths (a task using `D:\data-old` passed as
    `D:\data`) and reads Chinese paths correctly;
  - a task whose only trigger is disabled in Task Scheduler shows as off;
  - only the schedules the app offers (every day, or every week on Monday)
    are shown as such; a task changed to, say, every two weeks on Friday is
    reported instead of being shown as weekly on Monday;
  - when no task is found and Task Scheduler does not answer either, the page
    says it cannot tell instead of calling the task deleted.
- Desktop app: comparing two hand-picked snapshots from early in a long
  history (more than 10,000 snapshots of one directory) shows the size chart;
  it used to be empty.

### Changed

- CI checks the formatting of the whole workspace and runs the desktop app's
  clippy and tests on Windows; before, only the CLI was checked.

### Documentation

- README: lists the seven commands that support `--json` (`init` and
  `compact` do not), and says that in JSON `diff`, `inspect` and `top` list
  every entry whatever `--limit` says.

### Security

- The bundled SQLite is 3.55.0 (rusqlite 0.44, libsqlite3-sys 0.41), which
  includes the fix for RUSTSEC-2026-0459; serde_json is 1.0.157, which fixes
  RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659. DiskDrift only
  reads its own local database and its own JSON, so these were not known to
  be reachable, but the fixed versions are now in use. Databases need no
  change.

## [0.2.0] — 2026-12-12

The first release with the desktop app.

### Added

- A Windows desktop app in `desktop/`, built with Tauri on the same library
  and database as the CLI: an overview of what grew and shrank, a directory
  drill-down, the snapshot list with previewed clean-up and compaction, and
  settings. Its interface is in Simplified Chinese. See `desktop/README.md`.
- Desktop app: automatic snapshots through Windows Task Scheduler, an optional
  tray icon and start with Windows (all off until switched on).
- A Windows installer for the desktop app, `DiskDrift_0.2.0_x64-setup.exe`,
  attached to the release. It installs for the current user without
  administrator rights. It is not code-signed, so Windows SmartScreen warns
  about it.
- Library: `diff::select_pair_for_root` selects the two snapshots to compare
  for a named root, and a scan can be cancelled while it runs
  (`scanner::scan_cancellable`, `SnapshotService::run_snapshot_cancellable`,
  `DiskDriftError::Cancelled`).

### Changed

- The repository is a Cargo workspace now. The CLI is its only default member,
  so `cargo build` and `cargo test` at the root behave as before, and CLI
  commands and output are unchanged.

## [0.1.0] — 2026-12-12

Initial public release.

### Added

- `diskdrift snapshot <path>` — record directory-level disk usage over time
  (apparent sizes, directory aggregates only).
- `diskdrift status` — data directory, database size, latest snapshot summary.
- `diskdrift diff` — compare two snapshots and attribute growth to top-level
  directories (`--from/--to`, `--since 30m|24h|7d|4w`, `--limit`, `--all`).
- `diskdrift inspect <path>` — drill into a directory's direct contributors,
  including the `other` residual.
- `diskdrift history [path]` — a directory's size trend across snapshots.
- `diskdrift top [path]` — rank the biggest growth (or, with `--shrink`, the
  most space freed).
- `diskdrift prune` — dry-run by default; `--apply` enforces a UTC-bucketed
  retention policy (recent daily weekly tiers) that only ever removes
  DiskDrift's own snapshots.
- `diskdrift compact` — explicit `VACUUM` to shrink the SQLite file.
- Stable JSON output (`--json`) for snapshot/status/diff/inspect/history/
  top/prune with `schema_version: 1` and RFC3339 UTC timestamps.
- Officially supported platform: Windows.

### Changed since the release candidates

- Storage schema v3 interns directory paths: each distinct path is stored once
  in a `paths` table instead of in every row of every snapshot. On a real
  ~320k-directory home folder, each snapshot after the first adds ~5.5 MB
  instead of ~114 MB, and the first snapshot takes ~79 MB instead of ~114 MB.
  Repeat snapshots also write faster (~1.7 s → ~0.5 s). Command output is
  unchanged.
- `prune --apply` and `compact` also delete paths that no remaining snapshot
  uses.

### Upgrading from a release candidate

- A database created by `v0.1.0-rc.1`, `v0.1.0-rc.2` or an earlier source
  build is converted automatically the first time 0.1.0 opens it (about 1.5 s
  for 230 MB). The file grows during the conversion. Run `diskdrift compact`
  once afterwards to shrink it.

### Safety

- Local-first: no network, no telemetry, no cloud, no accounts.
- Excludes its own data directory from scans; never deletes user files.

[Unreleased]: https://github.com/Hakka128/diskdrift/compare/v0.7.1...HEAD
[0.7.1]: https://github.com/Hakka128/diskdrift/releases/tag/v0.7.1
[0.7.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.7.0
[0.6.1]: https://github.com/Hakka128/diskdrift/releases/tag/v0.6.1
[0.6.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.6.0
[0.5.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.5.0
[0.4.1]: https://github.com/Hakka128/diskdrift/releases/tag/v0.4.1
[0.4.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.4.0
[0.3.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.3.0
[0.2.1]: https://github.com/Hakka128/diskdrift/releases/tag/v0.2.1
[0.2.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.2.0
[0.1.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.1.0
