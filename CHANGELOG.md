# Changelog

All notable changes to DiskDrift are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

No unreleased changes yet.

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

[Unreleased]: https://github.com/Hakka128/diskdrift/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.2.0
[0.1.0]: https://github.com/Hakka128/diskdrift/releases/tag/v0.1.0
