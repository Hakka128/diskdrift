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

use crate::lang::tr;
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
    /// The task will run: it is enabled, and so is its trigger (a user can
    /// disable either in Task Scheduler).
    pub enabled: bool,
    /// `None` unless the trigger is exactly what this app sets up: every day,
    /// or every week on Monday, at one time.
    pub schedule: Option<Schedule>,
    pub command: String,
    pub arguments: String,
}

impl TaskInfo {
    /// Whether the task starts `program` on `data_dir`: the whole paths are
    /// compared, ignoring case as Windows does. A `?` in the task's text is a
    /// character the console could not print and stands for it.
    pub fn runs(&self, program: &Path, data_dir: &Path) -> bool {
        let words = argument_words(&self.arguments);
        same_path(unquote(&self.command), &program.to_string_lossy())
            && words.iter().any(|word| word == RUN_ARGUMENT)
            && words.windows(2).any(|pair| {
                pair[0] == DATA_DIR_ARGUMENT && same_path(&pair[1], &data_dir.to_string_lossy())
            })
    }

    /// The data directory the task passes, as printed.
    pub fn data_dir_argument(&self) -> Option<String> {
        let words = argument_words(&self.arguments);
        let at = words.iter().position(|word| word == DATA_DIR_ARGUMENT)?;
        words.get(at + 1).cloned()
    }
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(text)
}

/// Split arguments as [`task_arguments`] writes them: words separated by
/// spaces, where a double-quoted word may contain spaces.
pub(crate) fn argument_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut in_word) = (false, false);
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// Whether `printed` (from `schtasks`) is the path `ours`, ignoring case.
/// `?` cannot occur in a Windows path; the console prints it for characters
/// its code page lacks, one or two per character, so a run of them stands
/// for a run of non-ASCII characters.
fn same_path(printed: &str, ours: &str) -> bool {
    fn matches(p: &[char], o: &[char]) -> bool {
        match (p.first(), o.first()) {
            (None, None) => true,
            (Some('?'), Some(c)) if !c.is_ascii() => {
                let marks = p.iter().take_while(|&&c| c == '?').count();
                let wide = o.iter().take_while(|c| !c.is_ascii()).count();
                (1..=wide).any(|n| n <= marks && marks <= 2 * n && matches(&p[marks..], &o[n..]))
            }
            (Some(a), Some(b)) => {
                a.to_lowercase().eq(b.to_lowercase()) && matches(&p[1..], &o[1..])
            }
            _ => false,
        }
    }
    let p: Vec<char> = printed.chars().collect();
    let o: Vec<char> = ours.chars().collect();
    matches(&p, &o)
}

/// The arguments the task passes to the program.
pub fn task_arguments(data_dir: &Path) -> String {
    format!(
        "{RUN_ARGUMENT} {DATA_DIR_ARGUMENT} \"{}\"",
        data_dir.to_string_lossy()
    )
}

pub(crate) fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(crate) fn xml_unescape(text: &str) -> String {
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
    <Description>DiskDrift 的自动快照：到点记下各个目录的大小，不显示窗口。在 DiskDrift 的“设置”里可以关闭。 DiskDrift automatic snapshots: notes the size of each folder on schedule, with no window. Turn them off in DiskDrift's Settings.</Description>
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
pub(crate) fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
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
    // Task Scheduler leaves `<Enabled>` out while it is true. The task's own
    // is in Settings; the trigger has another.
    let is_on = |block: &str| element(block, "Enabled").is_none_or(|value| value == "true");
    let task_on = element(xml, "Settings").is_none_or(is_on);
    let triggers = element(xml, "Triggers").unwrap_or_default();
    let trigger = sole_calendar_trigger(triggers);
    let enabled = task_on
        && match trigger {
            Some(trigger) => is_on(trigger),
            // Triggers this app never writes: which of them would fire is
            // not worth working out, so any trigger at all counts.
            None => !triggers.is_empty(),
        };

    Some(TaskInfo {
        enabled,
        schedule: trigger.and_then(parse_schedule),
        command,
        arguments,
    })
}

/// The inside of the only trigger, when that is a calendar trigger.
fn sole_calendar_trigger(triggers: &str) -> Option<&str> {
    let inner = triggers
        .trim()
        .strip_prefix("<CalendarTrigger>")?
        .strip_suffix("</CalendarTrigger>")?;
    (!inner.contains("CalendarTrigger>")).then_some(inner)
}

/// The schedule this app offers, or `None` for anything else: an interval
/// other than 1, other days of the week, or a repetition within the day.
fn parse_schedule(trigger: &str) -> Option<Schedule> {
    if trigger.contains("<Repetition>") {
        return None;
    }
    // "2020-01-01T09:00:00": the time of day is characters 11..16.
    let time = element(trigger, "StartBoundary")
        .and_then(|start| start.get(11..16))
        .and_then(TimeOfDay::parse)?;
    // An interval Task Scheduler leaves out is 1.
    let interval =
        |block: &str, name: &str| element(block, name).map_or(Some(1), |n| n.parse::<u32>().ok());
    let frequency = match (
        element(trigger, "ScheduleByDay"),
        element(trigger, "ScheduleByWeek"),
    ) {
        (Some(by_day), None) => {
            (interval(by_day, "DaysInterval")? == 1).then_some(Frequency::Daily)?
        }
        (None, Some(by_week)) => {
            let days: String = element(by_week, "DaysOfWeek")?
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            (interval(by_week, "WeeksInterval")? == 1 && days == "<Monday/>")
                .then_some(Frequency::Weekly)?
        }
        _ => return None,
    };
    Some(Schedule { frequency, time })
}

/// Whether this platform has the scheduler at all.
pub fn supported() -> bool {
    cfg!(windows)
}

/// The task as the system has it; `None` when there is no such task, or when
/// Task Scheduler could not be asked at all (see [`reachable`]).
pub fn query() -> io::Result<Option<TaskInfo>> {
    imp::query()
}

/// Whether Task Scheduler answers at all. `schtasks` fails the same way for
/// "no such task" and for a scheduler that is not running, so when it matters
/// whether a task is really gone, ask this too. It lists every task, which
/// takes about half a second.
pub fn reachable() -> bool {
    imp::reachable()
}

/// Create the task, or replace it when it exists.
pub fn register(program: &Path, data_dir: &Path, schedule: Schedule) -> io::Result<()> {
    imp::register(program, data_dir, schedule)
}

/// Delete the task. Not an error when it is already gone.
pub fn remove() -> io::Result<()> {
    imp::remove()
}

/// Text that `schtasks` printed, whatever encoding it chose.
#[cfg(windows)]
pub(crate) use imp::decode as decode_output;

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
    pub fn reachable() -> bool {
        false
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

    const CP_OEMCP: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            text: *const u8,
            text_len: i32,
            wide: *mut u16,
            wide_len: i32,
        ) -> i32;
    }

    /// `schtasks` writes UTF-16 with a byte-order mark when it can; into a
    /// pipe it writes the console's (OEM) code page, GBK on a Chinese Windows,
    /// so a Chinese path only reads right when decoded with that.
    pub(crate) fn decode(bytes: &[u8]) -> String {
        if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
            let (pairs, _) = rest.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            return String::from_utf16_lossy(&units);
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_string();
        }
        oem_to_string(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
    }

    fn oem_to_string(bytes: &[u8]) -> Option<String> {
        let len = i32::try_from(bytes.len()).ok()?;
        // SAFETY: the pointers and lengths describe `bytes` and `wide`, which
        // outlive both calls; the first call only measures.
        unsafe {
            let needed =
                MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
            if needed <= 0 {
                return None;
            }
            let mut wide = vec![0u16; needed as usize];
            let written =
                MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), needed);
            (written > 0).then(|| String::from_utf16_lossy(&wide[..written as usize]))
        }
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
            // Almost always: no task of that name ([`reachable`] tells).
            return Ok(None);
        }
        Ok(parse_task_xml(&decode(&output.stdout)))
    }

    pub fn reachable() -> bool {
        schtasks(&["/Query", "/FO", "CSV", "/NH"]).is_ok_and(|output| output.status.success())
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
            if reachable() {
                return Ok(());
            }
            return Err(io::Error::other(tr!(
                "Windows 的任务计划没有响应",
                "Windows Task Scheduler is not answering"
            )));
        }
        let output = schtasks(&["/Delete", "/TN", task_name(), "/F"])?;
        if output.status.success() || query()?.is_none() {
            Ok(())
        } else {
            Err(failure(&output))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::decode;

        extern "system" {
            fn GetOEMCP() -> u32;
        }

        #[test]
        fn output_decodes_from_utf16_utf8_and_the_console_code_page() {
            let mut utf16 = vec![0xFF, 0xFE];
            utf16.extend("D:\\测试".encode_utf16().flat_map(u16::to_le_bytes));
            assert_eq!(decode(&utf16), "D:\\测试");
            assert_eq!(decode("D:\\测试".as_bytes()), "D:\\测试");

            // "D:\测试" in GBK, which is what a Chinese Windows pipes out.
            let gbk = [68, 58, 92, 178, 226, 202, 212];
            let text = decode(&gbk);
            // SAFETY: GetOEMCP takes nothing and only returns a number.
            if unsafe { GetOEMCP() } == 936 {
                assert_eq!(text, "D:\\测试");
            } else {
                assert!(text.starts_with("D:\\"), "{text}");
            }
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

    /// Our task as `schtasks /Query /XML` really prints it: defaults such as
    /// `<Enabled>true</Enabled>` left out, elements in its own order.
    fn as_printed(data_dir: &str, trigger_body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <StartWhenAvailable>true</StartWhenAvailable>
    <IdleSettings>
      <StopOnIdleEnd>true</StopOnIdleEnd>
    </IdleSettings>
  </Settings>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>2020-01-01T09:00:00</StartBoundary>
      {trigger_body}
    </CalendarTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>C:\app\diskdrift-desktop.exe</Command>
      <Arguments>--scheduled-snapshot --data-dir "{data_dir}"</Arguments>
    </Exec>
  </Actions>
</Task>
"#
        )
    }

    const DAILY: &str =
        "<ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>";
    const PROGRAM: &str = r"C:\app\diskdrift-desktop.exe";

    #[test]
    fn what_schtasks_prints_for_our_task_reads_as_ours() {
        let info = parse_task_xml(&as_printed(r"C:\data", DAILY)).unwrap();
        assert!(info.enabled);
        assert_eq!(
            info.schedule,
            Some(Schedule {
                frequency: Frequency::Daily,
                time: at(9, 0)
            })
        );
        assert!(info.runs(Path::new(PROGRAM), Path::new(r"C:\data")));
    }

    #[test]
    fn a_disabled_or_missing_trigger_means_the_task_will_not_run() {
        let off = as_printed(r"C:\data", &format!("<Enabled>false</Enabled>\n{DAILY}"));
        let info = parse_task_xml(&off).unwrap();
        assert!(!info.enabled, "the only trigger is disabled");
        assert!(info.schedule.is_some());

        let none = as_printed(r"C:\data", DAILY).replace(
            &format!(
                "<CalendarTrigger>\n      <StartBoundary>2020-01-01T09:00:00</StartBoundary>\n      {DAILY}\n    </CalendarTrigger>"
            ),
            "",
        );
        assert!(!parse_task_xml(&none).unwrap().enabled, "no trigger at all");
    }

    #[test]
    fn only_the_schedules_this_app_offers_are_recognised() {
        let read = |body: &str| parse_task_xml(&as_printed(r"C:\data", body)).unwrap();
        let weekly = Some(Schedule {
            frequency: Frequency::Weekly,
            time: at(9, 0),
        });
        // An interval Task Scheduler leaves out is 1.
        assert_eq!(
            read("<ScheduleByWeek><DaysOfWeek><Monday /></DaysOfWeek></ScheduleByWeek>").schedule,
            weekly
        );
        for unsupported in [
            "<ScheduleByWeek><WeeksInterval>2</WeeksInterval><DaysOfWeek><Friday /></DaysOfWeek></ScheduleByWeek>",
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><Friday /></DaysOfWeek></ScheduleByWeek>",
            "<ScheduleByWeek><DaysOfWeek><Monday /><Friday /></DaysOfWeek></ScheduleByWeek>",
            "<ScheduleByDay><DaysInterval>2</DaysInterval></ScheduleByDay>",
            "<Repetition><Interval>PT1H</Interval></Repetition><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
        ] {
            let info = read(unsupported);
            assert!(info.schedule.is_none(), "{unsupported}");
            assert!(info.enabled, "still runs: {unsupported}");
        }

        // A second trigger added by hand: not a schedule this app can show,
        // but the task still runs.
        let two = as_printed(r"C:\data", DAILY).replace(
            "</Triggers>",
            "<LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>",
        );
        let info = parse_task_xml(&two).unwrap();
        assert!(info.schedule.is_none());
        assert!(info.enabled);
    }

    #[test]
    fn the_data_directory_must_match_as_a_whole() {
        let runs_on = |printed: &str, ours: &str| {
            parse_task_xml(&as_printed(printed, DAILY))
                .unwrap()
                .runs(Path::new(PROGRAM), Path::new(ours))
        };
        assert!(runs_on(r"C:\data", r"C:\data"));
        assert!(runs_on(r"c:\DATA", r"C:\data"), "Windows paths ignore case");
        assert!(!runs_on(r"D:\data-old", r"D:\data"));
        assert!(!runs_on(r"D:\data\sub", r"D:\data"));
        assert!(!runs_on(r"D:\data", r"D:\data\sub"));
        assert!(!runs_on(r"D:\my data", r"D:\mydata"));
        assert!(!runs_on(r"D:\测试", r"D:\正式"));
        assert!(runs_on(r"D:\正式", r"D:\正式"));
        // Characters the console could not print come back as `?`.
        assert!(runs_on(r"D:\??", r"D:\正式"));
        assert!(!runs_on(r"D:\??\x", r"D:\正式"));

        let info = parse_task_xml(&as_printed(r"D:\my data", DAILY)).unwrap();
        assert_eq!(info.data_dir_argument().as_deref(), Some(r"D:\my data"));
    }

    #[test]
    fn arguments_split_like_a_command_line() {
        assert_eq!(
            argument_words(r#"--scheduled-snapshot  --data-dir "C:\A B\data""#),
            vec!["--scheduled-snapshot", "--data-dir", r"C:\A B\data"]
        );
        assert_eq!(argument_words(r#"--data-dir """#), vec!["--data-dir", ""]);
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
