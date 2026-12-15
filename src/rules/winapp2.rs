//! File-only Winapp2 subset. Delay publication until the entire section
//! has been checked, since restrictions can follow the last FileKey.
use std::collections::HashSet;

use super::matcher::{key, Target};
use super::{Diagnostic, Evidence, Format, Rule, Unit};

pub(super) fn read(source: &str, text: &str, emit: &mut impl FnMut(Unit)) {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, s)| !s.is_empty() && !s.starts_with(';'))
        .peekable();
    while let Some((line, header)) = lines.next() {
        let Some(name) = section(header) else {
            emit(Err(Diagnostic {
                line,
                reason: "expected a section",
            }));
            continue;
        };
        let mut rule = Rule {
            evidence: Evidence {
                format: Format::Winapp2,
                source: source.into(),
                name: name.into(),
                line,
                warning: None,
            },
            targets: Vec::new(),
            detect: Vec::new(),
        };
        let mut seen = HashSet::new();
        let mut error = None;
        while let Some((line, field)) = lines.next_if(|(_, s)| section(s).is_none()) {
            if error.is_none() {
                if let Err(reason) = add(&mut rule, &mut seen, field) {
                    error = Some(Diagnostic { line, reason });
                }
            }
        }
        if let Some(error) = error {
            emit(Err(error));
        } else if rule.detect.is_empty() || rule.targets.is_empty() {
            emit(Err(Diagnostic {
                line,
                reason: "expected DetectFile and FileKey",
            }));
        } else {
            emit(Ok(rule));
        }
    }
}

fn section(s: &str) -> Option<&str> {
    let name = s.strip_prefix('[')?.strip_suffix(']')?.trim();
    (!name.is_empty() && !name.contains(['[', ']'])).then_some(name)
}

fn add(rule: &mut Rule, seen: &mut HashSet<String>, field: &str) -> Result<(), &'static str> {
    let (name, value) = field.split_once('=').ok_or("expected key=value")?;
    let name = name.trim().to_ascii_lowercase();
    let value = value.trim();
    if value.is_empty() || !seen.insert(name.clone()) {
        return Err("empty value or duplicate key");
    }
    match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "langsecref" | "section" | "default" => {}
        "warning" if rule.evidence.warning.is_none() => rule.evidence.warning = Some(value.into()),
        "detectfile" => rule
            .detect
            .push(key(value).ok_or("unsupported detection path")?),
        "filekey" => {
            let mut fields = value.split('|');
            let dir = fields.next().unwrap_or_default();
            let masks = fields.next().ok_or("missing file mask")?;
            // REMOVESELF only implies recursion here. Directories cannot be hits.
            let recursive = match fields.next().map(str::to_ascii_uppercase).as_deref() {
                None => false,
                Some("RECURSE" | "REMOVESELF") => true,
                _ => return Err("unsupported FileKey flag"),
            };
            if fields.next().is_some() {
                return Err("unexpected FileKey field");
            }
            rule.targets
                .push(Target::new(dir, masks.split(';'), recursive)?);
        }
        "excludekey" => return Err("unsupported exclusion"),
        "detect" | "regkey" => return Err("registry directive"),
        _ => return Err("unsupported directive"),
    }
    Ok(())
}
