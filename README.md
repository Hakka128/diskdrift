<div align="center">

# DiskDrift

**Find what's quietly growing on your disk.**

Disk analyzers tell you what's big.
**DiskDrift tells you what got big.**

*A fast, local-first disk growth debugger that shows what got big over time.*

</div>

**Website:** [hakka128.github.io/diskdrift](https://hakka128.github.io/diskdrift/)

**Documentation:** English | [简体中文](docs/README.zh-CN.md)

---

## Download

For Windows, from the [latest release](https://github.com/Hakka128/diskdrift/releases/latest):

| | File | |
|---|---|---|
| **Desktop app** | `DiskDrift_<version>_x64-setup.exe` | Installs for the current user, no administrator rights. Interface in English or Simplified Chinese. |
| **Command-line tool** | `diskdrift-v<version>-x86_64-pc-windows-msvc.zip` | A single `diskdrift.exe` to run from a terminal. |

Both use the same local database, so snapshots taken with one show up in the
other. The installer is not code-signed: if Windows SmartScreen warns, choose
"More info", then "Run anyway". Details: [Desktop app](#desktop-app),
[Installation](#installation).

The desktop app, here with sample data: what grew in the last 7 days, which
folder it was, and what inside it takes the space.

![DiskDrift desktop app with sample data: the overview shows C:\Users\you up 28.7 GB in 7 days with AppData up 18.4 GB; AppData opens in the drill-down with a bar per snapshot; then the Space page's treemap goes into AppData and Local, where Docker takes up 50% after growing 14.2 GB](docs/images/desktop-demo.gif)

## Why DiskDrift?

`du` shows what's *big right now*. It has no memory, so it cannot tell you
that 17 GB quietly appeared in `~/.docker` over two weeks. DiskDrift records
**directory-level sizes over time** (in a local SQLite file; each path is
stored once, and a repeat snapshot costs about 17 bytes per directory) and answers the questions people actually ask:

- `diskdrift diff` — "between two moments, which top-level directories changed?"
- `diskdrift inspect <dir>` — "inside *that* block, which child grew?"
- `diskdrift history` — "how has this directory trended over time?"
- `diskdrift top` — "who grew the most recently?"

The desktop app answers the same questions on its overview and drill-down
pages.

## Quick Start

With the command-line tool (the desktop app walks you through the same steps
the first time it starts):

```console
$ diskdrift init
$ diskdrift snapshot ~        # record a baseline
# … later …
$ diskdrift snapshot ~        # record another
$ diskdrift diff --since 7d   # what changed in the last ~7 days
```

Keep the history tidy (removes DiskDrift's own snapshots only — never your
files):

```console
$ diskdrift prune             # dry-run preview, deletes nothing
$ diskdrift prune --apply     # apply the retention policy
$ diskdrift compact           # explicitly shrink the SQLite file (VACUUM)
```

## Demo

Real output from `examples/demo.rs` (deterministic fixture, real binary; the
fixture dates its first snapshot three days back so the timestamps differ):

```console
$ diskdrift snapshot ~/demo-root
4 files
7 directories
3.7 KB

Snapshot #1 saved in 0.001s

# … a few days later …

$ diskdrift snapshot ~/demo-root
5 files
5 directories
7.8 KB

Snapshot #2 saved in 0.000s

$ diskdrift diff
Disk Growth
2026-12-09 08:29:21 → 2026-12-12 08:29:21
root: /home/you/demo-root

Total
  before:  3.7 KB
  after:   7.8 KB
  delta:   +4.1 KB

Grew
────────────────────────
       +2.9 KB  docker
       +1.5 KB  downloads

Shrank
────────────────────────
        -300 B  projects

$ diskdrift inspect ~/demo-root/docker
/home/you/demo-root/docker
root: /home/you/demo-root

2026-12-09 08:29:21  1.5 KB  (snapshot 1)
2026-12-12 08:29:21  4.4 KB  (snapshot 2)

Total growth
+2.9 KB

Contributors
────────────────────────
       +2.9 KB  containers/
           0 B  other

$ diskdrift top
Top Disk Growth
Dec 09 → Dec 12

       +2.9 KB  docker
       +1.5 KB  downloads
```

## Commands

| Command | Answers |
|---|---|
| `snapshot <path>` | "What's there now?" — record directory sizes |
| `status` | data dir, DB size, latest snapshot summary |
| `diff [--since 7d \| --from ID --to ID]` | "Between two times, what changed at the top level?" |
| `inspect <path>` | "Inside this block, which child changed?" (plus `other` residual) |
| `history [<path>] [--limit N]` | "How has this grown over time?" |
| `top [<path>] [--shrink]` | "Who grew (or freed) the most recently?" |
| `prune [--apply]` | Preview/apply snapshot retention (dry-run by default) |
| `compact` | Explicitly VACUUM the database file |

Common flags: `--data-dir <dir>`, `--json` (stable output), `--limit N`,
`--since 30m|24h|7d|4w`. Environment: `DISKDRIFT_DATA_DIR`.

## How it works

```
Filesystem → Scanner → SnapshotService → SQLite (directory-level only)
                                ↓
                diff / inspect / history / top → Human or JSON
```

- Scans everything, but **stores only directory aggregates**
  (`size, file_count, dir_count` per directory) — never a row per file.
  Each distinct directory path is stored once and shared by every snapshot.
- Each snapshot write is **one transaction** (no half-snapshots).
- Symlinks are never followed; Unix filesystems (`dev()`) are not crossed.
- Permission-denied / vanished entries become `skipped`, never fatal.
- DiskDrift's own data directory is excluded from any scan it overlaps.
- Sizes are apparent (logical) bytes; `size_kind` reserves `allocated`.
- Retention (`prune`) buckets by **UTC** days/weeks, always keeps each root's
  latest snapshot, deletes in one transaction (FK cascade).
- `--since` uses UTC timestamps and honestly tells you when it fell back to
  the earliest snapshot.

## JSON / scripting

`snapshot`, `status`, `diff`, `inspect`, `history`, `top` and `prune` support
`--json` with a stable, versioned schema (`"schema_version": 1`); stdout
contains exactly one JSON document (no progress bars, no warnings on stdout).
Sizes are integer bytes; timestamps are RFC3339 UTC. Useful for `jq` pipelines
and dashboards.

In JSON, `diff`, `inspect` and `top` always list every entry: `--limit` and
`--all` only shape the human output (`history --limit` applies to both). When a
command fails it prints nothing on stdout and exits non-zero, so check the exit
code.

```console
$ diskdrift top --json | jq '.[]'           # every mode is machine-readable
$ diskdrift snapshot ~ --json               # record + get created_at
```

## Desktop app

`desktop/` holds a Windows desktop app built on the same library and the same
database: an overview of what grew and shrank, a replay of a folder's
history, a directory drill-down, the snapshot list with clean-up and
compaction, and settings. It can take
snapshots automatically through Windows Task Scheduler and can sit in the
tray; both are off until you switch them on. Its interface is in Simplified
Chinese or English, light or dark.

To install it, download `DiskDrift_<version>_x64-setup.exe` from the
[Releases](https://github.com/Hakka128/diskdrift/releases) page (v0.2.0 or
later). It installs for the current user and needs no administrator rights.
The installer is not code-signed, so Windows SmartScreen warns about it:
choose "More info", then "Run anyway". The `.sha256` file next to it holds its
SHA-256.

Using it (the labels in quotes are the app's own):

- **First run**: choose the language, turn on fast scans if you like
  (Windows asks once for administrator rights; a whole system drive then
  takes seconds), pick a folder (your user folder, the whole system drive,
  or another one), take the first snapshot, optionally switch on
  "每天自动拍一张" / "Take a snapshot every day", and say whether the app
  may check for new versions ("自动检查" / "Check automatically"; off unless
  you choose it).
- **Upgrading fast scans** — If Settings shows an outdated helper, choose
  **Settings → Fast scan → Allow again** (设置 → 快速扫描 → 重新授权) and
  approve the Windows administrator prompt once. Until then the old helper
  continues to provide full indexes. A fresh full index establishes the
  checkpoint for subsequent incremental scans.
- **磁盘 (Drives)**: every drive's size and free space, and for the one
  filling up fastest, a free-space line and the day it will be full at the
  recent rate.
- **概览 (Overview)**: what grew and shrank over the last 24 hours, 7 days or
  30 days, or between two snapshots you pick. "立即快照" takes a snapshot now.
  Click a directory to drill into it.
- **清理 (Clean-up)**: after a snapshot the overview shows how much junk
  could go ("可以清理 3.7 GB" / "Can free 3.7 GB") and which kinds grew
  most this week. "清理…" / "Clean…" lists each kind with its size and its
  change over 7 days; untick any, confirm, and they are deleted for good.
  Settings › 清理 chooses which kinds count, or turns the check off.
- **空间占用 (Space usage)**: a treemap of what takes the room now, each
  tile tinted by how it changed over the last 7 or 30 days, and the largest
  files. Click a tile to go into it, "返回上一级" / "Up one level" to come
  back. Right-click a tile or a file to show it in File Explorer, copy its
  path, or move it to the Recycle Bin (after a confirmation; never a
  permanent delete). "回放这个目录" / "Replay this folder" opens the folder
  in 回放.
- **回放 (Replay)**: play a folder's history snapshot by snapshot. Its
  subfolders are tiles, coloured by how each changed since the previous
  snapshot (or a reference snapshot you pick); drag along the size line or
  press "播放" / "Play". With "幽灵模式" / "Ghost mode" on, each tile keeps
  its largest size and fills only what it holds now, so a deleted folder
  stays in place. Click a tile to go into it.
- **目录下钻 (Drill-down)**: which subdirectory changed, level by level, with
  the directory's size at each snapshot.
- **快照 (Snapshots)**: every snapshot; tick two to compare them; clean up old
  ones by a retention policy you set (previewed, then confirmed); compact the
  database.
- **设置 (Settings)**: fast scans; the tracked directories, each with its
  own "自动拍" (automatic) switch and a ⋯ menu that can remove it (its
  snapshots are deleted after a confirmation; your files are not touched);
  automatic snapshots daily or weekly at a time you pick, run by Windows
  Task Scheduler so the app need not be open; the theme and the language;
  the tray and start with Windows; where the data lives; under 关于 (About),
  the version, the automatic update check and "检查更新" / "Check for
  updates".

Updating in the app (0.5.0 and later): when a new version
is out, a bar at the bottom says so. "查看更新" / "See the update" shows
what is new; "下载并更新" / "Download and update" downloads it, checks its
signature, and "重启并更新" / "Restart and update" installs it and opens the
app again, keeping your snapshots and settings, automatic snapshots and the
fast-scan setup included.

Upgrading by hand: run the new installer. When it asks, choose "Do not uninstall"
("请勿卸载" in the Chinese installer); "Uninstall before installing" ("安装前卸载")
switches automatic snapshots and start with Windows off, and you have to
switch them on again in the settings.
Uninstalling removes the program, the start-up entry and the scheduled task,
and keeps the snapshot database, which the CLI shares.

Or run it from source:

```console
cargo run -p diskdrift-desktop
```

[`desktop/README.md`](desktop/README.md) describes what it does, how to build
the Windows installer, and how the code is laid out.

## Storage upgrade

0.6.0 migrates the shared snapshot database to schema v7 the first time it
opens it. 0.5.0 and earlier cannot open v7. If you need to roll
back, close the app and CLI and back up the data directory before upgrading.
Use matching versions of the CLI and desktop app. See the
[backend notes](docs/backend-index.md) for query and recovery details.

## Privacy

- **Local-first.** No cloud, no telemetry, no accounts. The only network
  request is the desktop app's update check, and only if you allow it.
- Reads **filenames and sizes only** — never file contents.
- Stores **directory-level size metadata** in your own SQLite database
  (`diskdrift.db` in the data directory), and with each snapshot the
  **names, folders, sizes and modification times of its largest files**
  (the 200 largest of the tree and the 10 largest below every directory of
  at least 100 MiB). No file contents.
- The optional per-directory summaries of up to 16 direct files, browsed
  listings and cleanup matches stay in memory. Incremental NTFS scans may
  also store directory identifiers, the identifiers of files programs keep
  open (with a time and journal position), a volume and journal identifier, the
  excluded data directory and a journal position. This adds no filenames to
  the snapshot database. DiskDrift never creates or changes the USN journal.
- **Fast scans** (desktop app, optional, off until you allow them): a helper
  running with administrator rights reads the NTFS volume index of the
  drives a snapshot needs into files in `Program Files\DiskDrift Fast
  Scan\index` (the names, folders, sizes and times of everything on the
  drive, no file contents), which only you and administrators can read. The
  app loads and deletes each one as the snapshot is built, removes what a
  cancelled run writes later, and clears anything left over from a run the
  app stopped waiting for. Uninstalling removes the helper and its folder.
- `prune` only deletes **DiskDrift's own historical snapshots**; it never
  deletes or modifies your files.
- Nothing of yours is ever deleted on its own. On the space page the
  desktop app moves a file or directory to the **Recycle Bin**, where it can
  be restored, only when you choose 移到回收站 and confirm.
  It refuses tracked directories themselves and folders holding one, whole
  drives, system and program folders, users' own folders, DiskDrift's data,
  links and paths through a link, anything that is no longer what you
  confirmed, and anything the drive's Recycle Bin would not take (no Recycle
  Bin there, set to delete at once, or too big), so nothing is deleted for
  good there; it says "moved" only when the Recycle Bin got the item.
- **Clean-up** (desktop app) is the one place that deletes **for good**, and
  only junk you confirm: files in fixed places of your own profile
  (`AppData\Local\Temp`, the Chrome, Edge and Firefox caches, the npm and
  pip caches, crash dumps, Windows error reports, the graphics shader cache,
  and the Recycle Bin if you switch it on). It leaves alone files changed in
  the last 24 hours, links and what lies behind them, DiskDrift's data, and a
  browser's cache while that browser runs; a file in use is skipped. It needs
  no administrator rights. The weekly change it shows comes from your
  snapshots.
- No background service, no file watcher, no auto-deletion, no auto-upload.
- The desktop app keeps to the same rules. Its two optional extras are off by
  default: a Windows scheduled task that takes snapshots and exits, and a tray
  icon. Its links open the project's GitHub pages in your browser. It goes
  online only to check for new versions, and only if you allowed it (the
  first-run guide asks; 设置 → 关于 has the switch): at most once a day when
  it opens, or when you click "检查更新", it fetches the newest release's
  manifest (`latest.json`) from GitHub and sends nothing of yours. An update
  downloads only when you confirm it and is installed only if its signature
  matches the key built into the app.

## Performance

Measured on one reference machine (Windows 11, NTFS, Ryzen 7 9800X3D, NVMe,
`--release`): a 1,000,000-file synthetic tree scans in **~1.3 s**, two
snapshot writes ~0.5 s, and the resulting database is **~0.5 MB** because only
directory aggregates are stored.

Database size grows with the number of **directories**, not files. On a real
home folder on the same machine (~320,000 directories, 286 GB), the first
snapshot takes **~79 MB** (mostly the path list) and each later snapshot adds
**~5.5 MB**.

Results vary significantly by filesystem, hardware, cache state, antivirus,
directory layout, and OS — see [`BENCHMARKS.md`](BENCHMARKS.md) for the full
methodology and raw numbers.

## Installation

From a release binary (recommended): download the Windows archive
(`diskdrift-v<version>-x86_64-pc-windows-msvc.zip`) from the
[Releases](https://github.com/Hakka128/diskdrift/releases) page. The `.sha256`
file next to it holds the archive's SHA-256; compare it with the output of
`Get-FileHash` on the zip. The desktop app has its own installer on the same
page; see [Desktop app](#desktop-app).

From source:

```console
cargo build --release
./target/release/diskdrift --help
```

*(`cargo install diskdrift` will be listed here once the crate is published.)*

Officially supported: **Windows** (Rust stable, edition 2021); Ubuntu CI
runs as a portability/compatibility check.

## Limitations

- Sizes are **directory-level**: DiskDrift tells you which directory grew, not
  which individual file (by design — see Roadmap).
- Windows junctions / reparse points are treated like symlinks: they are
  **not followed and not counted** (a junction into another volume is skipped,
  not traversed).
- Non-UTF-8 filenames are stored as **deterministic lossy UTF-8** keys.
- Windows Unicode case-folding has edge cases: a differently-cased path that
  no longer exists may read as 0 in history.
- **No file-level historical attribution**; only directory aggregates persist.
- `--since` accepts whole units (`m`/`h`/`d`/`w`) only — no calendar math.
- Filesystem snapshots are **best-effort, not atomic**: sizes are a point-in-
  time sample; racing scans may miss a concurrent change (documented).

## Roadmap

- **v0.1.0**: snapshot · status · diff · inspect · history · top · prune ·
  compact · JSON API v1 · benchmark framework.
- **v0.2.0**: the Windows desktop app and its installer.
- **v0.2.1**: fixes from an external code audit (clean-up,
  case-only renames on Windows, the desktop app's automatic snapshots),
  updated SQLite and serde_json, CI for the desktop app.
- **v0.3.0**: the desktop app's drives page (free-space trend and "full in N
  days") and space usage page (a change-tinted treemap and the largest
  files); snapshots record volume space and the largest files.
- **v0.4.0**: scans read the NTFS volume index (seconds for a
  whole drive), including the desktop app's fast scans after one permission;
  the space page drills down in place and can move things to the Recycle
  Bin; English and a dark theme; a first run of one page per step; removing
  a tracked folder.
- **v0.4.1**: fixes from an external code audit (the Recycle
  Bin moves only what was confirmed and only into the Recycle Bin, stale
  clean-up plans, fast-scan leftovers, comparisons across scan methods,
  case-only renames).
- **v0.5.0**: updates from inside the desktop app (opt-in:
  it checks GitHub at most once a day only if you allow it; signed
  updates, installed after a confirmation).
- **v0.6.0**: faster pages; fast scans that take up from the
  last one through the NTFS change journal; fixes for the window opened from
  the tray and for the space page. Upgrades the database, one way.
- **v0.6.1**: the desktop app's replay page (a folder's
  subfolders across its snapshots, deleted ones kept in place).
- **v0.7.0**: the desktop app's clean-up: junk found after
  each snapshot, with what grew this week, and deleted for good only after
  you confirm it.
- **v0.7.1 (this release)**: fixes to the clean-up: no link or junction is
  followed, DiskDrift's data is recognized through any path, and Stop is
  honoured before the Recycle Bin is emptied.
- Next: notifications when something grows fast or a drive is nearly full;
  automatic, opt-in snapshot retention; opt-in file-level attribution for small directories; more `--since`
  units; scheduled retention (explicit, user-approved); Windows
  mount-boundary support.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Report security issues per
[`SECURITY.md`](SECURITY.md).

## License

MIT — see [`LICENSE`](LICENSE).

---

DiskDrift records, compares, and explains disk growth. It does not clean your
computer, read your file contents, or send data anywhere.
