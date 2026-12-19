//! The desktop app's own settings, kept next to the database.
//!
//! They live in the data directory (`desktop.conf`) because two programs read
//! them: the app, and the headless scheduled run that Windows Task Scheduler
//! starts, which has no window to ask and must find the same file.
//!
//! The format is plain `key=value` lines, one per setting, so it needs no
//! parser dependency and can be read (or fixed) by hand.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// File name inside the data directory.
pub const FILE_NAME: &str = "desktop.conf";

/// How often the scheduled snapshot runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequency {
    Daily,
    /// Once a week, on Monday.
    Weekly,
}

impl Frequency {
    pub fn as_str(self) -> &'static str {
        match self {
            Frequency::Daily => "daily",
            Frequency::Weekly => "weekly",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "daily" => Some(Frequency::Daily),
            "weekly" => Some(Frequency::Weekly),
            _ => None,
        }
    }
}

/// A local time of day, to the minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

impl TimeOfDay {
    /// Parse `HH:MM` (24-hour).
    pub fn parse(text: &str) -> Option<Self> {
        let (hour, minute) = text.split_once(':')?;
        if hour.len() != 2 || minute.len() != 2 {
            return None;
        }
        let hour: u8 = hour.parse().ok()?;
        let minute: u8 = minute.parse().ok()?;
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    pub fn format(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

/// Light or dark, or as the system is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "system" => Some(Theme::System),
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }
}

/// The language of the interface, or the system's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    System,
    Chinese,
    English,
}

impl Language {
    pub fn as_str(self) -> &'static str {
        match self {
            Language::System => "system",
            Language::Chinese => "zh-CN",
            Language::English => "en",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "system" => Some(Language::System),
            "zh-CN" => Some(Language::Chinese),
            "en" => Some(Language::English),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The user wants scheduled snapshots. Whether they actually happen is up
    /// to the scheduled task existing; see `scheduler`.
    pub auto_snapshot: bool,
    pub frequency: Frequency,
    pub time: TimeOfDay,
    /// Tracked roots the scheduled run skips. Roots are automatic unless
    /// listed here, so a newly added root is included without a second step.
    pub auto_off_roots: Vec<String>,
    /// Closing the window hides it to the tray instead of quitting.
    pub keep_in_tray: bool,
    /// Start with Windows, hidden in the tray.
    pub start_in_tray: bool,
    /// The "still running in the tray" hint has been shown once.
    pub tray_hint_shown: bool,
    /// Build snapshots from the NTFS volume index when the fast-scan helper
    /// is set up (see `fastscan`). On unless the user turned it off.
    pub fast_scan: bool,
    /// The user answered "以后再说" to the offer to set fast scans up: the app
    /// does not offer it again by itself.
    pub fast_scan_declined: bool,
    /// The guide has been shown: the first run's for a new user, or, once,
    /// the new settings' for someone who used an older version.
    pub guide_seen: bool,
    pub theme: Theme,
    pub language: Language,
    /// Check for a new version by itself (at most once a day). `None` until
    /// the user answered: the guide asks.
    pub update_check: Option<bool>,
    /// When the last check for a new version ran, Unix epoch ms.
    pub update_checked_ms: Option<i64>,
    /// Check for junk after each snapshot (see `clean`). On unless turned off.
    pub clean_check: bool,
    /// The junk kinds the user switched away from their default, by id.
    pub clean_choice: BTreeMap<String, bool>,
    /// The last clean: when (Unix epoch ms) and how many bytes it freed.
    pub clean_last_ms: Option<i64>,
    pub clean_last_bytes: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_snapshot: false,
            frequency: Frequency::Daily,
            time: TimeOfDay { hour: 9, minute: 0 },
            auto_off_roots: Vec::new(),
            keep_in_tray: false,
            start_in_tray: false,
            tray_hint_shown: false,
            fast_scan: true,
            fast_scan_declined: false,
            guide_seen: false,
            theme: Theme::System,
            language: Language::System,
            update_check: None,
            update_checked_ms: None,
            clean_check: true,
            clean_choice: BTreeMap::new(),
            clean_last_ms: None,
            clean_last_bytes: None,
        }
    }
}

impl Settings {
    /// Whether the scheduled run snapshots `root`.
    pub fn root_is_automatic(&self, root: &str) -> bool {
        !self.auto_off_roots.iter().any(|off| off == root)
    }

    pub fn set_root_automatic(&mut self, root: &str, automatic: bool) {
        self.auto_off_roots.retain(|off| off != root);
        if !automatic {
            self.auto_off_roots.push(root.to_string());
        }
    }

    /// Whether the user counts `kind` as junk.
    pub fn clean_on(&self, kind: crate::clean::Kind) -> bool {
        self.clean_choice
            .get(kind.id())
            .copied()
            .unwrap_or_else(|| kind.on_by_default())
    }

    pub fn set_clean_on(&mut self, kind: crate::clean::Kind, on: bool) {
        if on == kind.on_by_default() {
            self.clean_choice.remove(kind.id());
        } else {
            self.clean_choice.insert(kind.id().to_string(), on);
        }
    }

    fn to_text(&self) -> String {
        let flag = |on: bool| if on { "on" } else { "off" };
        let mut text = String::from("# DiskDrift desktop settings. Written by the app.\n");
        text.push_str(&format!("auto_snapshot={}\n", flag(self.auto_snapshot)));
        text.push_str(&format!("frequency={}\n", self.frequency.as_str()));
        text.push_str(&format!("time={}\n", self.time.format()));
        text.push_str(&format!("keep_in_tray={}\n", flag(self.keep_in_tray)));
        text.push_str(&format!("start_in_tray={}\n", flag(self.start_in_tray)));
        text.push_str(&format!("tray_hint_shown={}\n", flag(self.tray_hint_shown)));
        text.push_str(&format!("fast_scan={}\n", flag(self.fast_scan)));
        text.push_str(&format!(
            "fast_scan_declined={}\n",
            flag(self.fast_scan_declined)
        ));
        text.push_str(&format!("guide_seen={}\n", flag(self.guide_seen)));
        text.push_str(&format!("theme={}\n", self.theme.as_str()));
        text.push_str(&format!("language={}\n", self.language.as_str()));
        if let Some(check) = self.update_check {
            text.push_str(&format!("update_check={}\n", flag(check)));
        }
        if let Some(at) = self.update_checked_ms {
            text.push_str(&format!("update_checked={at}\n"));
        }
        text.push_str(&format!("clean_check={}\n", flag(self.clean_check)));
        for (id, on) in &self.clean_choice {
            text.push_str(&format!("clean_kind={id}:{}\n", flag(*on)));
        }
        if let Some(at) = self.clean_last_ms {
            text.push_str(&format!("clean_last={at}\n"));
        }
        if let Some(bytes) = self.clean_last_bytes {
            text.push_str(&format!("clean_last_bytes={bytes}\n"));
        }
        for root in &self.auto_off_roots {
            text.push_str(&format!("auto_off_root={root}\n"));
        }
        text
    }

    /// Unknown keys and unreadable values are ignored: the default stays.
    fn from_text(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let flag = match value {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            };
            match key {
                "auto_snapshot" => settings.auto_snapshot = flag.unwrap_or(settings.auto_snapshot),
                "keep_in_tray" => settings.keep_in_tray = flag.unwrap_or(settings.keep_in_tray),
                "start_in_tray" => settings.start_in_tray = flag.unwrap_or(settings.start_in_tray),
                "tray_hint_shown" => {
                    settings.tray_hint_shown = flag.unwrap_or(settings.tray_hint_shown)
                }
                "fast_scan" => settings.fast_scan = flag.unwrap_or(settings.fast_scan),
                "fast_scan_declined" => {
                    settings.fast_scan_declined = flag.unwrap_or(settings.fast_scan_declined)
                }
                "guide_seen" => settings.guide_seen = flag.unwrap_or(settings.guide_seen),
                "frequency" => {
                    settings.frequency = Frequency::parse(value).unwrap_or(settings.frequency)
                }
                "time" => settings.time = TimeOfDay::parse(value).unwrap_or(settings.time),
                "theme" => settings.theme = Theme::parse(value).unwrap_or(settings.theme),
                "update_check" => settings.update_check = flag.or(settings.update_check),
                "update_checked" => {
                    settings.update_checked_ms = value.parse().ok().or(settings.update_checked_ms)
                }
                "language" => {
                    settings.language = Language::parse(value).unwrap_or(settings.language)
                }
                "auto_off_root" if !value.is_empty() => settings.set_root_automatic(value, false),
                "clean_check" => settings.clean_check = flag.unwrap_or(settings.clean_check),
                "clean_kind" => {
                    let parsed = value.split_once(':').and_then(|(id, on)| {
                        let kind = crate::clean::Kind::from_id(id)?;
                        let on = match on {
                            "on" => true,
                            "off" => false,
                            _ => return None,
                        };
                        Some((kind, on))
                    });
                    if let Some((kind, on)) = parsed {
                        settings.set_clean_on(kind, on);
                    }
                }
                "clean_last" => {
                    settings.clean_last_ms = value.parse().ok().or(settings.clean_last_ms)
                }
                "clean_last_bytes" => {
                    settings.clean_last_bytes = value.parse().ok().or(settings.clean_last_bytes)
                }
                _ => {}
            }
        }
        settings
    }
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Read the settings; a missing or unreadable file means the defaults.
pub fn load(data_dir: &Path) -> Settings {
    match fs::read_to_string(path(data_dir)) {
        Ok(text) => Settings::from_text(&text),
        Err(_) => Settings::default(),
    }
}

/// Write the settings, replacing the file in one step so a reader (the
/// scheduled run) never sees half of it.
pub fn save(data_dir: &Path, settings: &Settings) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let target = path(data_dir);
    let temporary = data_dir.join(format!("{FILE_NAME}.tmp"));
    fs::write(&temporary, settings.to_text())?;
    fs::rename(&temporary, &target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn missing_file_means_the_defaults() {
        let td = TempDir::new().unwrap();
        let settings = load(td.path());
        assert_eq!(settings, Settings::default());
        assert!(!settings.auto_snapshot);
        assert!(!settings.keep_in_tray);
        assert!(!settings.start_in_tray);
        assert!(settings.fast_scan, "fast scans are on unless turned off");
        assert!(!settings.fast_scan_declined);
        assert!(!settings.guide_seen);
        assert_eq!(settings.theme, Theme::System);
        assert_eq!(settings.language, Language::System);
        assert_eq!(settings.update_check, None, "not asked yet");
        assert_eq!(settings.update_checked_ms, None);
        assert!(settings.clean_check, "junk is checked unless turned off");
        assert!(settings.clean_on(crate::clean::Kind::Temp));
        assert!(!settings.clean_on(crate::clean::Kind::RecycleBin));
        assert_eq!(settings.clean_last_ms, None);
        assert!(settings.root_is_automatic("anything"));
        assert!(!path(td.path()).exists(), "reading creates nothing");
    }

    #[test]
    fn round_trips_every_field() {
        let td = TempDir::new().unwrap();
        let mut settings = Settings {
            auto_snapshot: true,
            frequency: Frequency::Weekly,
            time: TimeOfDay {
                hour: 21,
                minute: 5,
            },
            auto_off_roots: Vec::new(),
            keep_in_tray: true,
            start_in_tray: true,
            tray_hint_shown: true,
            fast_scan: false,
            fast_scan_declined: true,
            guide_seen: true,
            theme: Theme::Dark,
            language: Language::English,
            update_check: Some(false),
            update_checked_ms: Some(1_797_000_000_000),
            clean_check: false,
            clean_choice: BTreeMap::new(),
            clean_last_ms: Some(1_797_600_000_000),
            clean_last_bytes: Some(3_400_000_000),
        };
        settings.set_clean_on(crate::clean::Kind::RecycleBin, true);
        settings.set_clean_on(crate::clean::Kind::Npm, false);
        settings.set_clean_on(crate::clean::Kind::Temp, true);
        assert_eq!(
            settings.clean_choice.len(),
            2,
            "a default choice is not stored"
        );
        // Paths keep their spaces, `=` and non-ASCII characters.
        settings.set_root_automatic(r"D:\My Files\a=b", false);
        settings.set_root_automatic(r"C:\Users\林", false);
        save(td.path(), &settings).unwrap();
        assert_eq!(load(td.path()), settings);
        assert!(!td.path().join("desktop.conf.tmp").exists());
    }

    #[test]
    fn a_root_is_automatic_until_switched_off_and_again_when_switched_on() {
        let mut settings = Settings::default();
        assert!(settings.root_is_automatic("R"));
        settings.set_root_automatic("R", false);
        settings.set_root_automatic("R", false);
        assert_eq!(settings.auto_off_roots, vec!["R".to_string()]);
        assert!(!settings.root_is_automatic("R"));
        assert!(settings.root_is_automatic("other"));
        settings.set_root_automatic("R", true);
        assert!(settings.root_is_automatic("R"));
        assert!(settings.auto_off_roots.is_empty());
    }

    #[test]
    fn damaged_or_unknown_lines_fall_back_to_the_defaults() {
        let text = "auto_snapshot=maybe\nfrequency=hourly\ntime=25:00\nnonsense\nfuture_key=1\r\ntime=7:5\ntheme=pink\nlanguage=fr\n";
        assert_eq!(Settings::from_text(text), Settings::default());
        // A good line among bad ones still counts, with Windows line endings too.
        let text = "time=bad\r\nauto_snapshot=on\r\ntime=06:30\r\n";
        let settings = Settings::from_text(text);
        assert!(settings.auto_snapshot);
        assert_eq!(settings.time.format(), "06:30");
    }

    #[test]
    fn time_of_day_accepts_only_hh_mm() {
        assert_eq!(TimeOfDay::parse("00:00").unwrap().format(), "00:00");
        assert_eq!(TimeOfDay::parse("23:59").unwrap().format(), "23:59");
        for bad in [
            "24:00", "12:60", "9:00", "09:0", "0900", "", "ab:cd", "-1:00",
        ] {
            assert!(TimeOfDay::parse(bad).is_none(), "{bad:?}");
        }
    }
}
