//! Read-only cleanup analysis on observed names. Rule IDs index the
//! caller's immutable RuleSet. A hit never grants access to a file.
use super::FileItem;
use crate::rules::DirectoryMatcher;
use rayon::prelude::*;
use serde::Serialize;

#[derive(Clone, Serialize)]
pub struct Candidate {
    pub name: String,
    pub logical_bytes: u64,
    pub rules: Vec<usize>,
}

pub fn classify(
    files: &[FileItem],
    matcher: &DirectoryMatcher<'_>,
) -> Result<Vec<Candidate>, &'static str> {
    let classify = |f: &FileItem| {
        let mut rules = Vec::new();
        matcher.visit(&f.name, |id, _| {
            if rules.len() <= 256 {
                rules.push(id);
            }
        });
        if rules.is_empty() {
            return None;
        }
        Some(Candidate {
            name: f.name.clone(),
            logical_bytes: f.size,
            rules,
        })
    };
    let mut result = vec![];
    let mut bytes = 0;
    for chunk in files.chunks(4096) {
        let found: Vec<_> = if chunk.len() >= 2048 && super::workers() > 1 {
            super::parallel(|| chunk.par_iter().filter_map(classify).collect())
        } else {
            chunk.iter().filter_map(classify).collect()
        };
        for hit in found {
            if hit.rules.len() > 256 {
                return Err("too_many_matching_rules");
            }
            bytes += hit.name.capacity()
                + hit.rules.capacity() * size_of::<usize>()
                + size_of::<Candidate>();
            if bytes > 64 << 20 {
                return Err("candidate_budget");
            }
            result.push(hit);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Format, RuleSet};
    #[test]
    fn parallel_candidates_match_scalar_evidence_in_input_order() {
        let mut rules = RuleSet::default();
        for source in ["one", "two"] {
            let import = rules.import(
                Format::Winapp2,
                source,
                "[Demo]\nDetectFile=%AppData%/Demo\nFileKey1=%AppData%/Demo/Logs|*.log",
            );
            assert_eq!(import.accepted, 1);
        }
        let index = rules.matcher(|_| true);
        let matcher = index.directory("%AppData%/Demo/Logs").unwrap();
        let files: Vec<_> = (0..5000)
            .map(|i| FileItem {
                name: format!("{i}.LOG"),
                size: i,
                modified_ms: None,
            })
            .collect();
        let found = classify(&files, &matcher).unwrap();
        assert_eq!(found.len(), 5000);
        for (item, original) in found.iter().zip(&files) {
            assert_eq!(item.name, original.name);
            assert_eq!(item.rules, [0, 1]);
            assert_eq!(
                matcher.matches(&item.name),
                index.matches(&format!("%AppData%/Demo/Logs/{}", item.name))
            );
        }
    }
}
