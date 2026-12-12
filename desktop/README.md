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
- **Snapshot now**: scans on a background thread and refreshes when done.
- **First run**: with no snapshots yet, choose a folder and record the first one.

Directory drill-down and the snapshot list are placeholders for now. The
interface is in Simplified Chinese.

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
  `pick_folder`, `suggested_root`).
- `ui/` — the page. No framework and no build step.
