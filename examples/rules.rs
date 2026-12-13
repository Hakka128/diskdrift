//! Audit explicitly supplied rule documents without inspecting the machine.
//! cargo run --example rules -- Winapp2.ini cleaner.xml
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{env, fs, io};

use diskdrift::rules::{Format, RuleSet};

fn main() -> io::Result<()> {
    let mut rules = RuleSet::default();
    let mut reasons = BTreeMap::new();
    let mut count = 0;
    for path in env::args_os().skip(1).map(PathBuf::from) {
        let format = match path.extension().and_then(|e| e.to_str()) {
            Some("xml") => Format::CleanerMl,
            Some("ini") => Format::Winapp2,
            _ => return Err(io::Error::other("expected .ini or .xml rules")),
        };
        let report = rules.import(format, &path.to_string_lossy(), &fs::read_to_string(&path)?);
        count += report.accepted;
        println!(
            "{}: {} accepted, {} skipped",
            path.display(),
            report.accepted,
            report.skipped.len()
        );
        for skip in report.skipped {
            *reasons.entry(skip.reason).or_insert(0_usize) += 1;
        }
    }
    println!("Imported {count} sections/options");
    for (reason, n) in reasons {
        println!("{n:>6}  {reason}");
    }
    Ok(())
}
