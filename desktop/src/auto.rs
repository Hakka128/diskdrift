//! Automatic snapshots: the headless run the scheduled task starts, and the
//! state the settings page shows.
//!
//! `diskdrift-desktop --scheduled-snapshot --data-dir <dir>` lands in [`run`]:
//! it never opens a window, records one snapshot of every tracked root whose
//! "automatic" switch is on, writes a one-line record of what happened, and
//! exits. Task Scheduler is the only thing that starts it; the app's tray
//! never takes snapshots on a timer of its own.

use std::fs;
use std::path::Path;
use std::time::Duration;

use diskdrift::snapshot::service::SnapshotService;
use diskdrift::storage::Storage;
use serde::Serialize;

use crate::lang::tr;
use crate::lock::WriterLock;
use crate::messages;
use crate::overview::{rfc3339_utc, summarize_roots};
use crate::scheduler::{self, Schedule};
use crate::settings::{self, Frequency, Settings};

/// File in the data directory that records the last scheduled run.
pub const LAST_RUN_FILE: &str = "auto-snapshot.last";

/// A root snapshotted this recently is left alone: the user (or an earlier
/// start of the task) has just done it.
const RECENT_MS: i64 = 10 * 60 * 1000;

/// How long the scheduled run waits for another DiskDrift that is writing.
pub const LOCK_PATIENCE: Duration = Duration::from_secs(30 * 60);
const LOCK_PAUSE: Duration = Duration::from_secs(2);

/// What one scheduled run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunReport {
    /// Roots that got a new snapshot.
    pub taken: Vec<String>,
    /// Roots left alone: switched off, or snapshotted moments ago.
    pub skipped: Vec<String>,
    /// Roots whose snapshot failed, with why (a sentence for the user).
    pub failed: Vec<(String, String)>,
    /// Why nothing was attempted at all, when that is the case.
    pub note: Option<String>,
}

impl RunReport {
    fn nothing(note: &str) -> Self {
        Self {
            note: Some(note.to_string()),
            ..Self::default()
        }
    }

    /// Process exit code: 0 unless something went wrong.
    pub fn exit_code(&self) -> i32 {
        if self.failed.is_empty() {
            0
        } else {
            1
        }
    }
}

/// Take the scheduled snapshots for `data_dir`.
pub fn run(data_dir: &Path, now_ms: i64, patience: Duration) -> RunReport {
    let settings = settings::load(data_dir);
    if !settings.auto_snapshot {
        // A leftover task: the user switched automatic snapshots off.
        return RunReport::nothing(tr!(
            "自动快照是关着的，这次没有拍。",
            "Automatic snapshots are off, so none was taken this time."
        ));
    }

    // Wait for a manual snapshot, clean-up or compaction in the app to end.
    let waited_since = std::time::Instant::now();
    let lock = match WriterLock::acquire_within(data_dir, patience, LOCK_PAUSE) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            let mut report = RunReport::nothing(tr!(
                "DiskDrift 一直在写数据库，这次没有拍。",
                "DiskDrift kept writing to the database, so none was taken this time."
            ));
            report.failed.push((
                String::new(),
                tr!("等不到数据库空闲", "The database never became free").to_string(),
            ));
            return report;
        }
        Err(e) => {
            let mut report = RunReport::nothing(tr!(
                "数据目录用不了，这次没有拍。",
                "The data folder cannot be used, so none was taken this time."
            ));
            report.failed.push((String::new(), e.to_string()));
            return report;
        }
    };

    // The wait can take minutes, and the user may have switched automatic
    // snapshots off meanwhile: decide on the settings as they are now.
    let now_ms = now_ms + i64::try_from(waited_since.elapsed().as_millis()).unwrap_or(0);
    if !settings::load(data_dir).auto_snapshot {
        return RunReport::nothing(tr!(
            "自动快照在等待期间被关掉了，这次没有拍。",
            "Automatic snapshots were turned off while waiting, so none was taken this time."
        ));
    }

    // Read the roots after the wait: what the app just recorded counts.
    let roots = match Storage::open_if_exists(data_dir).and_then(|storage| match storage {
        Some(storage) => storage.list_snapshots().map(|all| summarize_roots(&all)),
        None => Ok(Vec::new()),
    }) {
        Ok(roots) => roots,
        Err(e) => {
            let mut report = RunReport::nothing(tr!(
                "读不了数据库，这次没有拍。",
                "The database cannot be read, so none was taken this time."
            ));
            report.failed.push((String::new(), messages::describe(&e)));
            return report;
        }
    };
    if roots.is_empty() {
        return RunReport::nothing(tr!(
            "还没有追踪任何目录，这次没有拍。",
            "No folder is tracked yet, so none was taken this time."
        ));
    }

    let latest_ms = |root: &crate::overview::RootSummary| {
        chrono::DateTime::parse_from_rfc3339(&root.latest.created_at)
            .map(|at| at.timestamp_millis())
            .unwrap_or(0)
    };
    // The volumes of every root due, read at once by the fast-scan helper
    // when it is set up (empty otherwise: those roots are walked).
    let due: Vec<std::path::PathBuf> = {
        let settings = settings::load(data_dir);
        roots
            .iter()
            .filter(|r| settings.root_is_automatic(&r.root) && now_ms - latest_ms(r) >= RECENT_MS)
            .map(|r| std::path::PathBuf::from(&r.root))
            .collect()
    };
    let never = std::sync::atomic::AtomicBool::new(false);
    let indexes = crate::fastscan::indexes_for(data_dir, &due, &never);

    let mut report = RunReport::default();
    for root in roots {
        // Each scan can take a while; a switch flipped during one counts for
        // the roots still to come.
        let settings = settings::load(data_dir);
        if !settings.auto_snapshot
            || !settings.root_is_automatic(&root.root)
            || now_ms - latest_ms(&root) < RECENT_MS
        {
            report.skipped.push(root.root);
            continue;
        }
        let outcome = SnapshotService::new(data_dir.to_path_buf()).and_then(|mut service| {
            crate::fastscan::snapshot(
                &mut service,
                Path::new(&root.root),
                &indexes,
                &mut |_| {},
                &never,
            )
        });
        match outcome {
            Ok(_) => report.taken.push(root.root),
            Err(e) => report.failed.push((root.root, messages::describe(&e))),
        }
    }
    drop(lock);
    report
}

/// The record of the last scheduled run, as the settings page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LastRun {
    /// RFC3339 UTC.
    pub at: String,
    pub taken: u32,
    pub skipped: u32,
    pub failed: u32,
    /// Why nothing was attempted, or the first failure.
    pub note: String,
}

/// Remember what a run did. One small file, replaced each time.
pub fn record(data_dir: &Path, now_ms: i64, report: &RunReport) -> std::io::Result<()> {
    let note = report
        .failed
        .first()
        .map(|(root, why)| {
            if root.is_empty() {
                why.clone()
            } else {
                format!("{root}：{why}")
            }
        })
        .or_else(|| report.note.clone())
        .unwrap_or_default();
    let text = format!(
        "at_ms={now_ms}\ntaken={}\nskipped={}\nfailed={}\nnote={}\n",
        report.taken.len(),
        report.skipped.len(),
        report.failed.len(),
        note.replace(['\r', '\n'], " "),
    );
    fs::create_dir_all(data_dir)?;
    fs::write(data_dir.join(LAST_RUN_FILE), text)
}

pub fn last_run(data_dir: &Path) -> Option<LastRun> {
    let text = fs::read_to_string(data_dir.join(LAST_RUN_FILE)).ok()?;
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim_end)
    };
    let count = |key: &str| value(key).and_then(|v| v.parse().ok()).unwrap_or(0);
    let at_ms: i64 = value("at_ms")?.parse().ok()?;
    Some(LastRun {
        at: rfc3339_utc(at_ms),
        taken: count("taken"),
        skipped: count("skipped"),
        failed: count("failed"),
        note: value("note").unwrap_or_default().to_string(),
    })
}

/// Everything the settings page shows about automatic snapshots. The main
/// switch reflects the scheduled task as the system has it, not merely what
/// the settings file says, so a task deleted or disabled in Task Scheduler
/// shows as off here.
#[derive(Debug, Clone, Serialize)]
pub struct AutoState {
    /// Whether this platform can schedule at all (Windows only).
    pub supported: bool,
    /// The task exists and is enabled: snapshots will be taken.
    pub active: bool,
    pub frequency: &'static str,
    /// `HH:MM`.
    pub time: String,
    /// Something the user should know: the task and the settings disagree,
    /// or the task points somewhere else.
    pub problem: Option<String>,
    pub roots: Vec<RootAuto>,
    pub last_run: Option<LastRun>,
    /// The program the task runs.
    pub program: String,
    /// A development build: its path changes with every move or rebuild.
    pub development_build: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootAuto {
    pub root: String,
    pub automatic: bool,
}

/// Put the settings, the tracked roots and the task as found together.
/// `scheduler_answers` is false when no task was found and Task Scheduler
/// did not answer either, so "the task is gone" cannot be told apart from
/// "the scheduler is not running".
pub fn describe(
    settings: &Settings,
    roots: &[String],
    task: Option<&scheduler::TaskInfo>,
    scheduler_answers: bool,
    program: &Path,
    data_dir: &Path,
    last_run: Option<LastRun>,
) -> AutoState {
    let active = task.is_some_and(|task| task.enabled);
    // Show the schedule the system really has when it is one of ours.
    let schedule = task.and_then(|task| task.schedule).unwrap_or(Schedule {
        frequency: settings.frequency,
        time: settings.time,
    });

    let problem = match task {
        None if settings.auto_snapshot && !scheduler_answers => Some(
            tr!(
                "读不了 Windows 的任务计划（任务计划服务可能没有在运行），没法确认自动快照的任务还在不在。",
                "Cannot read Windows Task Scheduler (its service may not be running), so it is unknown whether the automatic snapshot task is still there."
            )
            .to_string(),
        ),
        None if settings.auto_snapshot => Some(
            tr!(
                "任务计划里的自动快照任务不见了（可能被手动删掉了），所以现在不会自动拍。再打开一次开关会重新创建。",
                "The automatic snapshot task is gone from Task Scheduler (perhaps deleted by hand), so no snapshots are taken automatically now. Turning the switch on again creates it again."
            )
            .to_string(),
        ),
        None => None,
        Some(task) if !task.enabled => {
            Some(tr!(
                "自动快照任务在 Windows 的任务计划里被停用了，所以现在不会自动拍。再打开一次开关会重新启用。",
                "The automatic snapshot task was disabled in Windows Task Scheduler, so no snapshots are taken automatically now. Turning the switch on again enables it again."
            ).to_string())
        }
        Some(task) if !task.runs(program, data_dir) => {
            let command = &task.command;
            let data = task
                .data_dir_argument()
                .unwrap_or_else(|| tr!("（没有指定）", "(none given)").to_string());
            Some(tr!(
                format!("自动快照任务指向的是另一个位置的程序或数据：{command}，数据 {data}。再保存一次设置会改成现在这个。"),
                format!("The automatic snapshot task points at a program or data somewhere else: {command}, data {data}. Saving the settings again points it here.")
            ))
        }
        Some(task) if task.schedule.is_none() => {
            Some(tr!(
                "自动快照任务的时间在任务计划里被改成了这里选不了的样子。再保存一次设置会改回每天或每周。",
                "The automatic snapshot task's schedule was changed in Task Scheduler to something this app cannot show. Saving the settings again sets it back to daily or weekly."
            ).to_string())
        }
        Some(_) if !settings.auto_snapshot => {
            Some(tr!(
                "自动快照任务还在任务计划里，但设置里是关着的，到点会直接跳过。再打开一次开关会对上。",
                "The automatic snapshot task is still in Task Scheduler, but automatic snapshots are off in the settings, so each run is skipped. Turning the switch on again makes them agree."
            ).to_string())
        }
        Some(_) => None,
    };

    AutoState {
        supported: scheduler::supported(),
        active,
        frequency: match schedule.frequency {
            Frequency::Daily => "daily",
            Frequency::Weekly => "weekly",
        },
        time: schedule.time.format(),
        problem,
        roots: roots
            .iter()
            .map(|root| RootAuto {
                root: root.clone(),
                automatic: settings.root_is_automatic(root),
            })
            .collect(),
        last_run,
        program: program.to_string_lossy().into_owned(),
        development_build: cfg!(debug_assertions),
    }
}

/// The tracked roots, most recently snapshotted first; empty without a
/// database.
pub fn tracked_roots(data_dir: &Path) -> diskdrift::error::Result<Vec<String>> {
    let Some(storage) = Storage::open_if_exists(data_dir)? else {
        return Ok(Vec::new());
    };
    let roots = summarize_roots(&storage.list_snapshots()?);
    Ok(roots.into_iter().map(|r| r.root).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::TaskInfo;
    use crate::settings::TimeOfDay;
    use tempfile::TempDir;

    const NOW: i64 = 1_796_115_600_000;
    const HOUR_MS: i64 = 3_600_000;
    const NO_WAIT: Duration = Duration::from_millis(50);

    /// A real directory with one file, tracked with one snapshot taken
    /// `age_ms` before NOW.
    fn tracked(data: &Path, age_ms: i64) -> (TempDir, String) {
        let tree = TempDir::new().unwrap();
        fs::write(tree.path().join("file.bin"), vec![0u8; 10]).unwrap();
        let mut service = SnapshotService::new(data.to_path_buf()).unwrap();
        let outcome = service.run_snapshot(tree.path(), &mut |_| {}).unwrap();
        let root = outcome.root_path.to_string_lossy().into_owned();
        // Backdate it.
        let storage = Storage::open(data).unwrap();
        storage
            .connection()
            .execute(
                "UPDATE snapshots SET created_at = ?1 WHERE id = ?2",
                (NOW - age_ms, outcome.snapshot_id),
            )
            .unwrap();
        (tree, root)
    }

    fn enable(data: &Path) -> Settings {
        let settings = Settings {
            auto_snapshot: true,
            ..Settings::default()
        };
        settings::save(data, &settings).unwrap();
        settings
    }

    fn count(data: &Path) -> i64 {
        Storage::open(data).unwrap().count_snapshots().unwrap()
    }

    #[test]
    fn does_nothing_while_automatic_snapshots_are_off() {
        let data = TempDir::new().unwrap();
        let (_tree, _root) = tracked(data.path(), 24 * HOUR_MS);
        let report = run(data.path(), NOW, NO_WAIT);
        assert!(report.taken.is_empty() && report.failed.is_empty());
        assert!(report.note.is_some());
        assert_eq!(report.exit_code(), 0);
        assert_eq!(count(data.path()), 1);
    }

    #[test]
    fn snapshots_every_automatic_root_and_skips_the_others() {
        let data = TempDir::new().unwrap();
        let (_a, root_a) = tracked(data.path(), 24 * HOUR_MS);
        let (_b, root_b) = tracked(data.path(), 24 * HOUR_MS);
        let (_c, root_c) = tracked(data.path(), 24 * HOUR_MS);
        let mut settings = enable(data.path());
        settings.set_root_automatic(&root_b, false);
        settings::save(data.path(), &settings).unwrap();

        let report = run(data.path(), NOW, NO_WAIT);
        let mut taken = report.taken.clone();
        taken.sort();
        let mut expected = vec![root_a, root_c];
        expected.sort();
        assert_eq!(taken, expected);
        assert_eq!(report.skipped, vec![root_b]);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(count(data.path()), 5);
    }

    #[test]
    fn leaves_alone_a_root_snapshotted_moments_ago() {
        let data = TempDir::new().unwrap();
        let (_tree, root) = tracked(data.path(), 60_000);
        enable(data.path());
        let report = run(data.path(), NOW, NO_WAIT);
        assert_eq!(report.skipped, vec![root]);
        assert!(report.taken.is_empty());
        assert_eq!(count(data.path()), 1);
    }

    #[test]
    fn a_root_that_is_gone_fails_without_stopping_the_others() {
        let data = TempDir::new().unwrap();
        let (gone, root_gone) = tracked(data.path(), 24 * HOUR_MS);
        let (_kept, root_kept) = tracked(data.path(), 24 * HOUR_MS);
        enable(data.path());
        drop(gone);

        let report = run(data.path(), NOW, NO_WAIT);
        assert_eq!(report.taken, vec![root_kept]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, root_gone);
        assert_eq!(report.exit_code(), 1);
    }

    #[test]
    fn gives_up_cleanly_when_another_writer_never_finishes() {
        let data = TempDir::new().unwrap();
        let (_tree, _root) = tracked(data.path(), 24 * HOUR_MS);
        enable(data.path());
        let _busy = WriterLock::try_acquire(data.path()).unwrap().unwrap();

        let report = run(data.path(), NOW, NO_WAIT);
        assert!(report.taken.is_empty());
        assert_eq!(report.exit_code(), 1);
        assert_eq!(
            count(data.path()),
            1,
            "nothing was written while locked out"
        );
    }

    /// Start a run that has to wait for the writer lock, change the settings
    /// while it waits, then let it go.
    fn run_after_changing_settings_while_waiting(
        change: impl FnOnce(&mut Settings, &str),
    ) -> (RunReport, i64) {
        let data = TempDir::new().unwrap();
        let (_tree, root) = tracked(data.path(), 24 * HOUR_MS);
        enable(data.path());
        let busy = WriterLock::try_acquire(data.path()).unwrap().unwrap();
        let dir = data.path().to_path_buf();
        let waiting = std::thread::spawn(move || run(&dir, NOW, Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(300));
        let mut settings = settings::load(data.path());
        change(&mut settings, &root);
        settings::save(data.path(), &settings).unwrap();
        drop(busy);
        let report = waiting.join().unwrap();
        (report, count(data.path()))
    }

    #[test]
    fn switching_automatic_snapshots_off_while_a_run_waits_stops_it() {
        let (report, snapshots) =
            run_after_changing_settings_while_waiting(|settings, _| settings.auto_snapshot = false);
        assert!(report.taken.is_empty(), "{report:?}");
        assert_eq!(report.exit_code(), 0);
        assert_eq!(snapshots, 1, "no snapshot after the switch went off");
    }

    #[test]
    fn switching_a_directory_off_while_a_run_waits_skips_it() {
        let (report, snapshots) = run_after_changing_settings_while_waiting(|settings, root| {
            settings.set_root_automatic(root, false)
        });
        assert!(report.taken.is_empty(), "{report:?}");
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(snapshots, 1);
    }

    #[test]
    fn the_last_run_record_round_trips() {
        let data = TempDir::new().unwrap();
        assert!(last_run(data.path()).is_none());
        let report = RunReport {
            taken: vec!["a".into(), "b".into()],
            skipped: vec!["c".into()],
            failed: vec![("d".into(), "读不了这个目录".into())],
            note: None,
        };
        record(data.path(), NOW, &report).unwrap();
        assert_eq!(
            last_run(data.path()).unwrap(),
            LastRun {
                at: "2026-12-01T09:00:00+00:00".to_string(),
                taken: 2,
                skipped: 1,
                failed: 1,
                note: "d：读不了这个目录".to_string(),
            }
        );
    }

    fn task(enabled: bool, command: &str, data_dir: &str) -> TaskInfo {
        TaskInfo {
            enabled,
            schedule: Some(Schedule {
                frequency: Frequency::Weekly,
                time: TimeOfDay {
                    hour: 18,
                    minute: 30,
                },
            }),
            command: command.to_string(),
            arguments: format!("--scheduled-snapshot --data-dir \"{data_dir}\""),
        }
    }

    #[test]
    fn the_switch_follows_the_task_not_the_settings_file() {
        let program = Path::new(r"C:\app\diskdrift-desktop.exe");
        let data_dir = Path::new(r"C:\data");
        let wanted = Settings {
            auto_snapshot: true,
            ..Settings::default()
        };
        let roots = vec!["R".to_string(), "S".to_string()];
        let look = |settings: &Settings, task: Option<&TaskInfo>| {
            describe(settings, &roots, task, true, program, data_dir, None)
        };

        // In step: active, no complaint, and the task's schedule is shown.
        let good = task(true, r"C:\app\diskdrift-desktop.exe", r"C:\data");
        let state = look(&wanted, Some(&good));
        assert!(state.active);
        assert!(state.problem.is_none());
        assert_eq!((state.frequency, state.time.as_str()), ("weekly", "18:30"));

        // Wanted, but the task was deleted in Task Scheduler.
        let state = look(&wanted, None);
        assert!(!state.active);
        assert!(state.problem.unwrap().contains("不见了"));
        // Falls back to the settings' schedule for display.
        assert_eq!(look(&wanted, None).time, "09:00");

        // Disabled in Task Scheduler.
        let state = look(
            &wanted,
            Some(&task(false, r"C:\app\diskdrift-desktop.exe", r"C:\data")),
        );
        assert!(!state.active);
        assert!(state.problem.unwrap().contains("停用"));

        // Pointing at a program that has moved.
        let state = look(
            &wanted,
            Some(&task(true, r"D:\old\diskdrift-desktop.exe", r"C:\data")),
        );
        assert!(state.active);
        assert!(state
            .problem
            .unwrap()
            .contains(r"D:\old\diskdrift-desktop.exe"));

        // Off everywhere: nothing to say.
        let state = look(&Settings::default(), None);
        assert!(!state.active && state.problem.is_none());

        // A task left behind while the settings say off.
        let state = look(&Settings::default(), Some(&good));
        assert!(state.problem.unwrap().contains("跳过"));
    }

    #[test]
    fn a_scheduler_that_does_not_answer_is_not_called_a_missing_task() {
        let wanted = Settings {
            auto_snapshot: true,
            ..Settings::default()
        };
        let state = describe(
            &wanted,
            &[],
            None,
            false,
            Path::new("p"),
            Path::new("d"),
            None,
        );
        assert!(!state.active);
        let problem = state.problem.unwrap();
        assert!(problem.contains("读不了"), "{problem}");
        assert!(!problem.contains("不见了"), "{problem}");
    }

    #[test]
    fn each_root_shows_its_own_switch() {
        let mut settings = Settings::default();
        settings.set_root_automatic("S", false);
        let roots = vec!["R".to_string(), "S".to_string()];
        let state = describe(
            &settings,
            &roots,
            None,
            true,
            Path::new("p"),
            Path::new("d"),
            None,
        );
        assert_eq!(
            state.roots,
            vec![
                RootAuto {
                    root: "R".into(),
                    automatic: true
                },
                RootAuto {
                    root: "S".into(),
                    automatic: false
                },
            ]
        );
    }
}
