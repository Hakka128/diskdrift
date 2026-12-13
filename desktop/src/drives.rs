//! The drive overview page: every drive, how full it is, how fast it is
//! filling up, and which tracked directories live on it.
//!
//! Drives come from the system as they are now ([`diskdrift::volume::list`]),
//! plus any drive a tracked directory lives on that is not connected, shown
//! with what its last snapshot found. The free-space line and the forecast
//! come from the volume figures every snapshot records (schema v4), merged
//! over all the tracked directories of a drive, with the live figure as the
//! newest point.

use std::path::Path;

use diskdrift::error::Result;
use diskdrift::forecast;
use diskdrift::pathutil::{is_under, paths_equal};
use diskdrift::storage::models::SnapshotRecord;
use diskdrift::storage::Storage;
use diskdrift::volume::{drive_of, Volume, VolumeKind};
use serde::Serialize;

use crate::overview::rfc3339_utc;

const DAY_MS: i64 = 86_400_000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// Volume points read per tracked directory: a year of daily snapshots.
const SERIES_LIMIT: i64 = 400;

/// Everything the drive overview page shows.
#[derive(Debug, Clone, Serialize)]
pub struct DrivesPage {
    /// The window the free-space line and the forecast use.
    pub window_days: u32,
    /// RFC3339 UTC: the time the page was built.
    pub now: String,
    /// Connected drives by letter, then drives that are not connected.
    pub drives: Vec<Drive>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Drive {
    /// `C:`.
    pub drive: String,
    /// `C:\`.
    pub root: String,
    /// The name the drive was given, if any.
    pub label: Option<String>,
    /// `fixed`, `removable`, `ram`, or `unknown` for a drive not connected.
    pub kind: &'static str,
    pub connected: bool,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    /// RFC3339 UTC: when `total_bytes` and `free_bytes` were measured (now
    /// for a connected drive, its last snapshot otherwise).
    pub measured_at: Option<String>,
    /// The tracked directories on this drive, biggest first.
    pub tracked: Vec<TrackedRoot>,
    /// Their size, a directory inside another tracked one counted once.
    pub tracked_bytes: u64,
    /// The whole drive is one of the tracked directories.
    pub whole_drive_tracked: bool,
    /// Free space over the window, oldest first.
    pub history: Vec<FreePoint>,
    pub forecast: Option<ForecastDoc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackedRoot {
    pub root: String,
    /// Size at its latest snapshot.
    pub size_bytes: u64,
    /// Change since the latest snapshot at least a week older; `None`
    /// without one.
    pub change_7d_bytes: Option<i128>,
    /// RFC3339 UTC of its latest snapshot.
    pub latest_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FreePoint {
    /// RFC3339 UTC.
    pub at: String,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForecastDoc {
    /// Change of free space per day: negative while the drive fills up.
    pub free_bytes_per_day: f64,
    /// RFC3339 UTC: when free space runs out at that rate; `None` while it
    /// is not shrinking.
    pub full_at: Option<String>,
    pub points: usize,
}

/// Build the page from the volumes connected now, the snapshots in
/// `data_dir`, a window of `window_days` and the time `now_ms`.
pub fn build(
    data_dir: &Path,
    volumes: &[Volume],
    window_days: u32,
    now_ms: i64,
) -> Result<DrivesPage> {
    let window_ms = i64::from(window_days) * DAY_MS;
    let storage = Storage::open_if_exists(data_dir)?;
    let snapshots = match &storage {
        Some(storage) => storage.list_snapshots()?,
        None => Vec::new(),
    };
    let roots = tracked_roots(&snapshots);

    let mut drives: Vec<Drive> = volumes
        .iter()
        .filter_map(|volume| {
            let root = volume.root.to_string_lossy().into_owned();
            let drive = drive_of(&root)?;
            Some(Drive {
                drive,
                root,
                label: volume.label.clone(),
                kind: match volume.kind {
                    VolumeKind::Fixed => "fixed",
                    VolumeKind::Removable => "removable",
                    VolumeKind::Ram => "ram",
                },
                connected: true,
                total_bytes: Some(volume.space.total),
                free_bytes: Some(volume.space.free),
                measured_at: Some(rfc3339_utc(now_ms)),
                tracked: Vec::new(),
                tracked_bytes: 0,
                whole_drive_tracked: false,
                history: Vec::new(),
                forecast: None,
            })
        })
        .collect();
    drives.sort_by(|a, b| a.drive.cmp(&b.drive));

    // Drives a tracked directory lives on that are not connected now.
    let mut missing: Vec<String> = roots
        .iter()
        .filter_map(|r| drive_of(&r.root))
        .filter(|d| !drives.iter().any(|drive| &drive.drive == d))
        .collect();
    missing.sort();
    missing.dedup();
    for drive in missing {
        drives.push(Drive {
            root: format!("{drive}\\"),
            drive,
            label: None,
            kind: "unknown",
            connected: false,
            total_bytes: None,
            free_bytes: None,
            measured_at: None,
            tracked: Vec::new(),
            tracked_bytes: 0,
            whole_drive_tracked: false,
            history: Vec::new(),
            forecast: None,
        });
    }

    for drive in &mut drives {
        let mut on_drive: Vec<&RootInfo> = roots
            .iter()
            .filter(|r| drive_of(&r.root).as_deref() == Some(drive.drive.as_str()))
            .collect();
        on_drive.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.root.cmp(&b.root)));

        drive.whole_drive_tracked = on_drive
            .iter()
            .any(|r| r.root.trim_end_matches(['\\', '/']).len() == 2);
        // Counted once: a root inside another is in the outer one's size, and
        // two spellings of one folder (renamed only in case, on Windows) are
        // the same folder: the more recent one counts.
        drive.tracked_bytes = on_drive
            .iter()
            .filter(|r| {
                !on_drive.iter().any(|other| {
                    other.root != r.root
                        && is_under(Path::new(&r.root), Path::new(&other.root))
                        && (!paths_equal(Path::new(&r.root), Path::new(&other.root))
                            || (other.latest_ms, &other.root) > (r.latest_ms, &r.root))
                })
            })
            .map(|r| r.size)
            .sum();
        drive.tracked = on_drive
            .iter()
            .map(|r| TrackedRoot {
                root: r.root.clone(),
                size_bytes: r.size,
                change_7d_bytes: r.change_7d,
                latest_at: rfc3339_utc(r.latest_ms),
            })
            .collect();

        // Free space as each snapshot on this drive found it, then now.
        let mut points: Vec<(i64, u64)> = Vec::new();
        let mut last_seen: Option<(i64, u64, u64)> = None;
        if let Some(storage) = &storage {
            for root in &on_drive {
                for point in storage.volume_series(&root.root, SERIES_LIMIT)? {
                    points.push((point.created_at_ms, point.space.free));
                    if last_seen.is_none_or(|(at, _, _)| point.created_at_ms > at) {
                        last_seen =
                            Some((point.created_at_ms, point.space.total, point.space.free));
                    }
                }
            }
        }
        if !drive.connected {
            if let Some((at, total, free)) = last_seen {
                drive.total_bytes = Some(total);
                drive.free_bytes = Some(free);
                drive.measured_at = Some(rfc3339_utc(at));
            }
        }
        if drive.connected {
            if let Some(free) = drive.free_bytes {
                points.push((now_ms, free));
            }
        }
        points.sort_by_key(|(at, _)| *at);
        points.dedup_by_key(|(at, _)| *at);

        drive.forecast = forecast::forecast(&points, window_ms).map(|f| ForecastDoc {
            free_bytes_per_day: f.free_bytes_per_day,
            full_at: f.full_at_ms.map(rfc3339_utc),
            points: f.points,
        });
        let newest = points.last().map_or(now_ms, |(at, _)| *at);
        drive.history = points
            .iter()
            .filter(|(at, _)| *at >= newest - window_ms)
            .map(|(at, free)| FreePoint {
                at: rfc3339_utc(*at),
                free_bytes: *free,
            })
            .collect();
    }

    Ok(DrivesPage {
        window_days,
        now: rfc3339_utc(now_ms),
        drives,
    })
}

struct RootInfo {
    root: String,
    size: u64,
    latest_ms: i64,
    change_7d: Option<i128>,
}

/// Each tracked root's latest size and its change over the last week.
/// `snapshots` is oldest first.
fn tracked_roots(snapshots: &[SnapshotRecord]) -> Vec<RootInfo> {
    let mut names: Vec<&str> = Vec::new();
    for s in snapshots {
        if !names.contains(&s.root_path.as_str()) {
            names.push(&s.root_path);
        }
    }
    names
        .into_iter()
        .filter_map(|name| {
            let of_root: Vec<&SnapshotRecord> =
                snapshots.iter().filter(|s| s.root_path == name).collect();
            let latest = *of_root.iter().max_by_key(|s| s.id)?;
            // Only a snapshot read the same way (volume index or walk) compares.
            let week_before = of_root
                .iter()
                .filter(|s| s.created_at_ms <= latest.created_at_ms - WEEK_MS)
                .filter(|s| s.scan_method == latest.scan_method)
                .max_by_key(|s| s.created_at_ms);
            Some(RootInfo {
                root: name.to_string(),
                size: latest.total_size_u64(),
                latest_ms: latest.created_at_ms,
                change_7d: week_before.map(|old| {
                    i128::from(latest.total_size_u64()) - i128::from(old.total_size_u64())
                }),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskdrift::storage::models::{EntryToWrite, NewSnapshot, SnapshotExtras, VolumeSpace};
    use tempfile::TempDir;

    /// 2026-12-01T09:00:00Z.
    const NOW: i64 = 1_796_115_600_000;
    const GB: u64 = 1 << 30;

    fn save(storage: &mut Storage, root: &str, at: i64, size: u64, volume: Option<(u64, u64)>) {
        save_read(storage, root, at, size, volume, None);
    }

    fn save_read(
        storage: &mut Storage,
        root: &str,
        at: i64,
        size: u64,
        volume: Option<(u64, u64)>,
        method: Option<&str>,
    ) {
        storage
            .save_snapshot_with(
                &NewSnapshot {
                    created_at_ms: at,
                    root_path: root.to_string(),
                    total_size: size,
                    file_count: 1,
                    dir_count: 1,
                    scan_duration_ms: 1,
                    skipped_count: 0,
                    entries: vec![EntryToWrite {
                        path: root.to_string(),
                        size,
                        file_count: 1,
                        dir_count: 1,
                    }],
                },
                &SnapshotExtras {
                    volume: volume.map(|(total, free)| VolumeSpace { total, free }),
                    large_files: Vec::new(),
                    scan_method: method.map(str::to_string),
                },
            )
            .unwrap();
    }

    fn volume(root: &str, label: Option<&str>, total: u64, free: u64) -> Volume {
        Volume {
            root: root.into(),
            label: label.map(str::to_string),
            kind: VolumeKind::Fixed,
            space: VolumeSpace { total, free },
            file_system: Some("NTFS".into()),
        }
    }

    #[test]
    fn no_database_lists_the_drives_alone() {
        let data = TempDir::new().unwrap();
        let page = build(
            data.path(),
            &[
                volume("D:\\", None, 100, 60),
                volume("C:\\", Some("系统"), 50, 10),
            ],
            30,
            NOW,
        )
        .unwrap();
        let letters: Vec<&str> = page.drives.iter().map(|d| d.drive.as_str()).collect();
        assert_eq!(letters, ["C:", "D:"]);
        assert_eq!(page.drives[0].label.as_deref(), Some("系统"));
        assert!(page
            .drives
            .iter()
            .all(|d| d.tracked.is_empty() && d.forecast.is_none()));
    }

    #[test]
    fn a_filling_drive_gets_its_line_its_forecast_and_its_directories() {
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        // C: loses 1 GB of free space a day over ten days, seen through two
        // tracked directories; one is inside the other.
        for day in 0..10 {
            let at = NOW - (10 - day) * DAY_MS;
            let free = (60 - day as u64) * GB;
            save(
                &mut storage,
                r"C:\Users\lin",
                at,
                (200 + day as u64) * GB,
                Some((500 * GB, free)),
            );
            save(
                &mut storage,
                r"C:\Users\lin\Videos",
                at + 60_000,
                40 * GB,
                Some((500 * GB, free)),
            );
        }
        save(
            &mut storage,
            r"E:\Backup",
            NOW - 3 * DAY_MS,
            300 * GB,
            Some((900 * GB, 600 * GB)),
        );
        drop(storage);

        let page = build(
            data.path(),
            &[volume("C:\\", None, 500 * GB, 50 * GB)],
            30,
            NOW,
        )
        .unwrap();
        assert_eq!(page.drives.len(), 2);

        let c = &page.drives[0];
        assert_eq!(c.drive, "C:");
        assert!(c.connected);
        assert_eq!(c.tracked.len(), 2);
        assert_eq!(c.tracked[0].root, r"C:\Users\lin");
        assert_eq!(
            c.tracked_bytes,
            209 * GB,
            "Videos is inside lin: counted once"
        );
        assert!(!c.whole_drive_tracked);
        assert_eq!(c.tracked[0].change_7d_bytes, Some(i128::from(7 * GB)));
        assert_eq!(c.history.len(), 21, "twenty snapshots and now");
        let forecast = c.forecast.as_ref().unwrap();
        assert!(forecast.free_bytes_per_day < 0.0, "{forecast:?}");
        assert!(forecast.full_at.is_some());

        let e = &page.drives[1];
        assert_eq!(e.drive, "E:");
        assert!(!e.connected);
        assert_eq!(e.free_bytes, Some(600 * GB), "what its last snapshot found");
        assert_eq!(
            e.measured_at.as_deref(),
            Some(rfc3339_utc(NOW - 3 * DAY_MS).as_str())
        );
        assert_eq!(e.tracked[0].root, r"E:\Backup");
    }

    #[test]
    fn the_7_day_change_compares_snapshots_read_the_same_way() {
        let space = Some((900 * GB, 500 * GB));
        let change = |reads: &[(i64, u64, &str)]| {
            let data = TempDir::new().unwrap();
            let mut storage = Storage::init(data.path()).unwrap();
            for &(days_ago, size, method) in reads {
                save_read(
                    &mut storage,
                    r"D:\",
                    NOW - days_ago * DAY_MS,
                    size * GB,
                    space,
                    Some(method),
                );
            }
            drop(storage);
            let page = build(
                data.path(),
                &[volume("D:\\", None, 900 * GB, 500 * GB)],
                30,
                NOW,
            )
            .unwrap();
            page.drives[0].tracked[0].change_7d_bytes
        };
        // The first index read after walks: nothing to compare it with.
        assert_eq!(change(&[(9, 100, "walk"), (0, 83, "index")]), None);
        // An index read a week earlier compares; the walk before it does not.
        assert_eq!(
            change(&[(9, 100, "walk"), (8, 90, "index"), (0, 83, "index")]),
            Some(-i128::from(7 * GB))
        );
    }

    #[test]
    #[cfg(windows)]
    fn two_spellings_of_one_root_are_counted_once() {
        // Audit 06: stored before the root's spelling was kept on renames.
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        let space = Some((900, 500));
        save(&mut storage, r"Q:\Archive", NOW - DAY_MS, 100, space);
        save(&mut storage, r"Q:\archive", NOW, 101, space);
        save(&mut storage, r"Q:\archive\inner", NOW, 40, space);
        drop(storage);
        let page = build(data.path(), &[volume("Q:\\", None, 900, 500)], 30, NOW).unwrap();
        assert_eq!(page.drives[0].tracked_bytes, 101);
    }

    #[test]
    fn the_window_bounds_the_line() {
        let data = TempDir::new().unwrap();
        let mut storage = Storage::init(data.path()).unwrap();
        for day in 0..60 {
            save(
                &mut storage,
                "C:\\",
                NOW - (60 - day) * DAY_MS,
                100,
                Some((1000, 900 - day as u64)),
            );
        }
        drop(storage);
        let week = build(data.path(), &[volume("C:\\", None, 1000, 840)], 7, NOW).unwrap();
        assert_eq!(
            week.drives[0].history.len(),
            8,
            "seven daily points and now"
        );
        assert!(week.drives[0].whole_drive_tracked);
        assert_eq!(week.drives[0].tracked_bytes, 100);
    }
}
