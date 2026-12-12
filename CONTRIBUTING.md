# Contributing to DiskDrift

Thanks for helping make DiskDrift trustworthy and useful. This is a small,
local-first project; keep changes focused and review-friendly.

## Ground rules

- **No feature creep outside the roadmap.** DiskDrift is a disk growth
  *debugger*: it records, compares, and explains. It does not clean users'
  computers, read file contents, or phone home.
- Feature-frozen during release hardening: branding/docs/release changes take
  priority over new product functionality.

## Getting started

```console
git clone https://github.com/Hakka128/diskdrift
cd diskdrift
cargo build
cargo test
```

Use `cargo run -- release`-style demos via `examples/demo.rs` and benchmarks
via `examples/bench` (`BENCHMARKS.md`).

## Before opening a PR

1. `cargo fmt --all --check`
2. `cargo clippy --all-targets --all-features -- -D warnings`
3. `cargo test`
4. For behavior changes: **add a failing test first**, then implement.
5. Update `CHANGELOG.md` under `[Unreleased]` where user-visible, and adjust
   docs/README if commands or defaults change.

Steps 2 and 3 run at the repository root and cover the CLI only. For changes
under `desktop/` (Windows), also run
`cargo clippy -p diskdrift-desktop --all-targets -- -D warnings` and
`cargo test -p diskdrift-desktop`; see `desktop/README.md`. CI runs all of
these: the CLI on Ubuntu and Windows, the desktop app on Windows. Code behind
`#[cfg(windows)]` is only compiled on Windows, so make sure the Linux build
has no variable, import or `mut` that only Windows code uses.

## Testing guidance

- Filesystem tests use `tempfile`; big-file tests stay modest (Windows
  `set_len` allocates real space — see notes in tests).
- `--json` changes must keep stdout a single JSON document (no progress bars,
  warnings only on stderr); add golden assertions in `tests/json_golden.rs`.
- Keep integration tests independent of the real data directory (use
  `--data-dir` / temp dirs).

## Branches / releases

- `main` is the default branch; PRs target `main`.
- Releases are tagged `vX.Y.Z` on `main` (release candidates
  `vX.Y.Z-rc.N`), with the same version in `Cargo.toml` and
  `desktop/Cargo.toml`. The release workflow builds the CLI archive and the
  desktop installer, checksums them and attaches them to a draft release.
  Run by hand, the workflow is a dry run that only keeps the files as a
  workflow artifact.

## Code of conduct

Be constructive and respectful. Disagreements are welcome; ad hominem is not.
