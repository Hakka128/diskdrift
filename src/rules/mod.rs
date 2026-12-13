//! Read-only recognition of Windows file names from external rule text.
//!
//! A rule describes a name, never an operation on a real path. Callers own
//! observations, scope and policy. See docs/rules.md for the supported subset.
//!
//! ```
//! use diskdrift::rules::{Format, RuleSet};
//!
//! let mut rules = RuleSet::default();
//! let ini = "[Demo]\nDetectFile=%AppData%/Demo\nFileKey1=%AppData%/Demo/Logs|*.log";
//! let report = rules.import(Format::Winapp2, "demo.ini", ini);
//! assert!(report.skipped.is_empty());
//! let index = rules.matcher(|key| key == "%appdata%/demo");
//! let hits = index.matches("%AppData%/Demo/Logs/run.log");
//! assert_eq!(hits[0].name, "Demo");
//! ```

mod cleanerml;
mod matcher;
mod winapp2;

use matcher::Target;
pub use matcher::{DirectoryMatcher, Matcher};

/// Interpreter to use for one source document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Winapp2,
    CleanerMl,
}

/// Why a file was recognized. None of these strings is trusted UI markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub format: Format,
    pub source: String,
    /// INI section or XML cleaner.option.
    pub name: String,
    /// One-based line of the section or option.
    pub line: usize,
    pub warning: Option<String>,
}

/// One rejected section, option or document. Line numbers are one-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub reason: &'static str,
}

/// Outcome for one document, before checking application presence.
#[derive(Debug, Default)]
#[must_use]
pub struct ImportReport {
    pub accepted: usize,
    pub skipped: Vec<Diagnostic>,
}

struct Rule {
    evidence: Evidence,
    detect: Vec<String>,
    targets: Vec<Target>,
}

/// A reusable catalog. Adding text never starts a scan.
#[derive(Default)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn evidence(&self, index: usize) -> Option<&Evidence> {
        self.rules.get(index).map(|r| &r.evidence)
    }

    /// Append supported sections/options atomically, in source order.
    pub fn import(&mut self, format: Format, source: &str, text: &str) -> ImportReport {
        let mut report = ImportReport::default();
        if text.len() > 8 * 1024 * 1024 || source.len() > 1024 {
            report.skipped.push(Diagnostic {
                line: 1,
                reason: "document or source label too large",
            });
            return report;
        }
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut emit = |unit| match unit {
            Ok(rule) => {
                self.rules.push(rule);
                report.accepted += 1;
            }
            Err(issue) => report.skipped.push(issue),
        };
        match format {
            Format::Winapp2 => winapp2::read(source, text, &mut emit),
            Format::CleanerMl => cleanerml::read(source, text, &mut emit),
        }
        report
    }
}

type Unit = Result<Rule, Diagnostic>;
