//! The scheduled task behind automatic snapshots.
//!
//! Automatic snapshots are taken by Windows Task Scheduler, not by a process
//! of ours that stays running: the app registers one task for the current
//! user that starts `diskdrift-desktop --scheduled-snapshot` at the chosen
//! time. No administrator rights are involved, and the task is visible (and
//! removable) in Task Scheduler like any other.
//!
//! Everything goes through `schtasks.exe`, which ships with Windows, so this
//! adds no dependency. The task is defined in XML because that is the only
//! way to ask for "run as soon as possible after a missed start".
//!
//! Building and reading the XML are plain functions (tested everywhere);
//! only the three calls that talk to the system are Windows-specific.

use std::io;
use std::path::Path;

use crate::settings::{Frequency, TimeOfDay};

/// The task's name in Task Scheduler. A development build uses its own name
/// so it can never replace or delete the task of an installed DiskDrift.
pub fn task_name() -> &'static str {
    if cfg!(debug_assertions) {
        "DiskDrift Automatic Snapshot (development build)"
    } else {
        INSTALLED_TASK_NAME
    }
}

/// The task name of release builds. The uninstaller deletes the task by this
/// name (`installer-hooks.nsh`), so the two must stay the same.
const INSTALLED_TASK_NAME: &str = "DiskDrift Automatic Snapshot";

/// The argument that makes the program take the snapshots and exit, without
/// ever opening a window.
pub const RUN_ARGUMENT: &str = "--scheduled-snapshot";
/// Followed by the data directory, so the scheduled run uses the same
/// database as the app that set it up, whatever its environment.
pub const DATA_DIR_ARGUMENT: &str = "--data-dir";

/// When the task runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub frequency: Frequency,
    pub time: TimeOfDay,
}

/// What Task Scheduler actually holds under [`task_name`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    /// The task is enabled (a user can disable it in Task Scheduler).
    pub enabled: bool,
    /// `None` when the trigger is no longer a plain daily / weekly one.
    pub schedule: Option<Schedule>,
    pub command: String,
    pub arguments: String,
}

impl TaskInfo {
    /// Whether the task starts `program` on `data_dir`. Compared on their
    /// ASCII letters only: `schtasks` prints other characters in whatever
    /// code page the console has.
    pub fn runs(&self, program: &Path, data_dir: &Path) -> bool {
        let same = |a: &str, b: &str| ascii_skeleton(a) == ascii_skeleton(b);
        same(&self.command, &program.to_string_lossy())
            && ascii_skeleton(&self.arguments)
                .contains(&ascii_skeleton(&data_dir.to_string_lossy()))
            && self.arguments.contains(RUN_ARGUMENT)
    }
}

fn ascii_skeleton(text: &str) -> String {
    text.chars()
        // `?` is what an unrepresentable character is printed as.
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '?')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The arguments the task passes to the program.
pub fn task_arguments(data_dir: &Path) -> String {
    format!(
        "{RUN_ARGUMENT} {DATA_DIR_ARGUMENT} \"{}\"",
        data_dir.to_string_lossy()
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The task definition: run `program` on `data_dir` at `schedule`, as the
/// logged-on user with ordinary rights, also on battery, and as soon as
/// possible after a start that was missed because the computer was off.
pub fn task_xml(program: &Path, data_dir: &Path, schedule: Schedule) -> String {
    let when = match schedule.frequency {
        Frequency::Daily => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
        Frequency::Weekly => {
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval>\
             <DaysOfWeek><Monday /></DaysOfWeek></ScheduleByWeek>"
        }
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>DiskDrift</Author>
    <Description>DiskDrift 的自动快照：到点记下各个目录的大小，不显示窗口。在 DiskDrift 的“设置”里可以关闭。</Description>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>2020-01-01T{time}:00</StartBoundary>
      <Enabled>true</Enabled>
      {when}
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT4H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        time = schedule.time.format(),
        command = xml_escape(&program.to_string_lossy()),
        arguments = xml_escape(&task_arguments(data_dir)),
    )
}

/// The text between `<name>` and `</name>`, first occurrence.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    Some(xml[start..end].trim())
}

/// Read back a task definition, ours or one the user has edited.
pub fn parse_task_xml(xml: &str) -> Option<TaskInfo> {
    let command = xml_unescape(element(xml, "Command")?);
    let arguments = element(xml, "Arguments")
        .map(xml_unescape)
        .unwrap_or_default();
    // `<Enabled>` also appears inside the trigger; the task's own is in Settings.
    let enabled = element(xml, "Settings")
        .and_then(|settings| element(settings, "Enabled"))
        .is_none_or(|value| value == "true");

    let frequency = if xml.contains("<ScheduleByDay>") {
        Some(Frequency::Daily)
    } else if xml.contains("<ScheduleByWeek>") {
        Some(Frequency::Weekly)
    } else {
        None
    };
    // "2020-01-01T09:00:00": the time of day is characters 11..16.
    let time = element(xml, "StartBoundary")
        .and_then(|start| start.get(11..16))
        .and_then(TimeOfDay::parse);
    let schedule = match (frequency, time) {
        (Some(frequency), Some(time)) => Some(Schedule { frequency, time }),
        _ => None,
    };

    Some(TaskInfo {
        enabled,
        schedule,
        command,
        arguments,
    })
}

/// Whether this platform has the scheduler at all.
pub fn supported() -> bool {
    cfg!(windows)
}

/// The task as the system has it; `None` when there is no such task.
pub fn query() -> io::Result<Option<TaskInfo>> {
    imp::query()
}

/// Create the task, or replace it when it exists.
pub fn register(program: &Path, data_dir: &Path, schedule: Schedule) -> io::Result<()> {
    imp::register(program, data_dir, schedule)
}

/// Delete the task. Not an error when it is already gone.
pub fn remove() -> io::Result<()> {
    imp::remove()
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "scheduled snapshots need Windows Task Scheduler",
        )
    }

    pub fn query() -> io::Result<Option<TaskInfo>> {
        Ok(None)
    }
    pub fn register(_: &Path, _: &Path, _: Schedule) -> io::Result<()> {
        Err(unsupported())
    }
    pub fn remove() -> io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Output};

    use super::*;

    /// Do not flash a console window when the GUI app runs `schtasks`.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn schtasks<S: AsRef<OsStr>>(arguments: &[S]) -> io::Result<Output> {
        // The copy in System32, not whatever `schtasks` is first on PATH.
        let program = std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("System32").join("schtasks.exe"))
            .filter(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from("schtasks.exe"));
        Command::new(program)
            .args(arguments)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    }

    /// `schtasks` prints XML as UTF-16 when it can, otherwise in the console
    /// code page; the parts we read are ASCII either way.
    fn decode(bytes: &[u8]) -> String {
        if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
            let (pairs, _) = rest.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            return String::from_utf16_lossy(&units);
        }
        String::from_utf8_lossy(bytes).into_owned()
    }

    fn failure(output: &Output) -> io::Error {
        let detail = decode(&output.stderr);
        let detail = detail.trim();
        io::Error::other(if detail.is_empty() {
            format!("schtasks exited with {}", output.status)
        } else {
            detail.to_string()
        })
    }

    pub fn query() -> io::Result<Option<TaskInfo>> {
        let output = schtasks(&["/Query", "/TN", task_name(), "/XML"])?;
        if !output.status.success() {
            // The only failure in practice: no task of that name.
            return Ok(None);
        }
        Ok(parse_task_xml(&decode(&output.stdout)))
    }

    pub fn register(program: &Path, data_dir: &Path, schedule: Schedule) -> io::Result<()> {
        // schtasks reads the definition from a file, as UTF-16 with a BOM.
        let xml = task_xml(program, data_dir, schedule);
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        let file = std::env::temp_dir().join(format!("diskdrift-task-{}.xml", std::process::id()));
        std::fs::write(&file, bytes)?;

        let output = schtasks(&[
            OsStr::new("/Create"),
            OsStr::new("/TN"),
            OsStr::new(task_name()),
            OsStr::new("/XML"),
            file.as_os_str(),
            OsStr::new("/F"),
        ]);
        let _ = std::fs::remove_file(&file);
        let output = output?;
        if output.status.success() {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }

    pub fn remove() -> io::Result<()> {
        if query()?.is_none() {
            return Ok(());
        }
        let output = schtasks(&["/Delete", "/TN", task_name(), "/F"])?;
        if output.status.success() || query()?.is_none() {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u8, minute: u8) -> TimeOfDay {
        TimeOfDay { hour, minute }
    }

    #[test]
    fn the_definition_round_trips_through_the_parser() {
        let program = Path::new(r"C:\Program Files\DiskDrift\diskdrift-desktop.exe");
        let data_dir = Path::new(r"C:\Users\A & B\AppData\Roaming\diskdrift");
        for schedule in [
            Schedule {
                frequency: Frequency::Daily,
                time: at(9, 0),
            },
            Schedule {
                frequency: Frequency::Weekly,
                time: at(21, 45),
            },
        ] {
            let xml = task_xml(program, data_dir, schedule);
            let info = parse_task_xml(&xml).expect("our own definition parses");
            assert!(info.enabled);
            assert_eq!(info.schedule, Some(schedule));
            assert_eq!(info.command, program.to_string_lossy());
            assert_eq!(
                info.arguments,
                r#"--scheduled-snapshot --data-dir "C:\Users\A & B\AppData\Roaming\diskdrift""#
            );
            assert!(info.runs(program, data_dir));
        }
    }

    #[test]
    fn the_definition_asks_for_what_the_feature_promises() {
        let xml = task_xml(
            Path::new(r"C:\x\diskdrift-desktop.exe"),
            Path::new(r"C:\data"),
            Schedule {
                frequency: Frequency::Daily,
                time: at(7, 30),
            },
        );
        // Catch up after a missed start; never elevated; one run at a time.
        assert!(xml.contains("<StartWhenAvailable>true</StartWhenAvailable>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("T07:30:00</StartBoundary>"));
        // Special characters in a path cannot break out of the XML.
        let odd = task_xml(
            Path::new(r"C:\a<b>\x.exe"),
            Path::new(r#"C:\q"uote"#),
            Schedule {
                frequency: Frequency::Daily,
                time: at(0, 0),
            },
        );
        assert!(odd.contains("<Command>C:\\a&lt;b&gt;\\x.exe</Command>"));
        assert_eq!(parse_task_xml(&odd).unwrap().command, r"C:\a<b>\x.exe");
    }

    #[test]
    fn a_task_edited_in_task_scheduler_is_read_as_it_is() {
        let program = Path::new(r"C:\x\diskdrift-desktop.exe");
        let data_dir = Path::new(r"C:\data");
        let ours = task_xml(
            program,
            data_dir,
            Schedule {
                frequency: Frequency::Daily,
                time: at(9, 0),
            },
        );

        // Disabled by the user.
        let (head, settings) = ours.split_once("<Settings>").unwrap();
        let disabled = format!(
            "{head}<Settings>{}",
            settings.replacen("<Enabled>true</Enabled>", "<Enabled>false</Enabled>", 1)
        );
        let info = parse_task_xml(&disabled).unwrap();
        assert!(!info.enabled);
        assert!(
            info.schedule.is_some(),
            "the trigger's own Enabled is not the task's"
        );

        // Moved to another time.
        let moved = ours.replace("T09:00:00", "T18:15:00");
        assert_eq!(
            parse_task_xml(&moved).unwrap().schedule.unwrap().time,
            at(18, 15)
        );

        // A trigger we do not offer (monthly): no schedule to show.
        let monthly = ours.replace(
            "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
            "<ScheduleByMonth><DaysOfMonth><Day>1</Day></DaysOfMonth></ScheduleByMonth>",
        );
        assert!(parse_task_xml(&monthly).unwrap().schedule.is_none());

        // Pointing at another program, or another database.
        let elsewhere = ours.replace(
            r"C:\x\diskdrift-desktop.exe",
            r"D:\old\diskdrift-desktop.exe",
        );
        assert!(!parse_task_xml(&elsewhere).unwrap().runs(program, data_dir));
        assert!(!parse_task_xml(&ours)
            .unwrap()
            .runs(program, Path::new(r"C:\other")));
    }

    #[test]
    fn uninstaller_deletes_the_task_by_its_installed_name() {
        let hooks = include_str!("../installer-hooks.nsh");
        assert!(
            hooks.contains(&format!("/Delete /TN \"{INSTALLED_TASK_NAME}\" /F")),
            "installer-hooks.nsh must delete the task named {INSTALLED_TASK_NAME:?}"
        );
    }

    #[test]
    fn program_comparison_ignores_case_quotes_and_non_ascii() {
        let info = TaskInfo {
            enabled: true,
            schedule: None,
            command: r#""c:\users\??\DiskDrift\DISKDRIFT-desktop.exe""#.to_string(),
            arguments: r#"--scheduled-snapshot --data-dir "C:\Users\??\data""#.to_string(),
        };
        assert!(info.runs(
            Path::new(r"C:\Users\林\DiskDrift\diskdrift-desktop.exe"),
            Path::new(r"C:\Users\林\data"),
        ));
    }

    #[test]
    fn nothing_that_is_not_a_task_parses() {
        assert!(parse_task_xml("").is_none());
        assert!(parse_task_xml("ERROR: The system cannot find the file specified.").is_none());
    }

    #[test]
    fn a_development_build_never_shares_the_installed_task() {
        assert_eq!(
            task_name().contains("development build"),
            cfg!(debug_assertions)
        );
    }
}
