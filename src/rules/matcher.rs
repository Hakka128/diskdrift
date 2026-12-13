//! Symbolic Windows names only. No filesystem paths are constructed here.
use std::collections::HashMap;

use super::{Evidence, RuleSet};

pub(super) struct Target {
    // The longest literal prefix is the lookup key, even for profile globs.
    directory: String,
    suffix: Vec<String>,
    masks: Vec<String>,
    recursive: bool,
}

fn valid(part: &str) -> bool {
    !part.is_empty()
        && !part.ends_with(['.', ' '])
        && !part.contains([':', '%', '$', '?', '"', '|', '<', '>', '/', '\\', '[', ']'])
        && !part.chars().any(char::is_control)
}

/// This is the rule language's namespace, independent of the host platform.
/// Reject ambiguous components instead of normalizing them away.
pub(super) fn key(value: &str) -> Option<String> {
    if value.contains('*') {
        return None;
    }
    pattern(value)
}

fn pattern(value: &str) -> Option<String> {
    let (root, rest) = value.split_once(['/', '\\'])?;
    let roots = [
        "%appdata%",
        "%localappdata%",
        "%programdata%",
        "%userprofile%",
        "%programfiles%",
        "%commonprogramfiles%",
        "%public%",
        "%temp%",
        "%locallowappdata%",
    ];
    let root = if root == "~" {
        "%userprofile%"
    } else {
        roots.into_iter().find(|r| r.eq_ignore_ascii_case(root))?
    };
    let mut parts = rest.split(['/', '\\']);
    if parts.clone().next()?.contains('*') || !parts.all(valid_mask) {
        return None;
    }
    let mut path = String::with_capacity(root.len() + 1 + rest.len());
    path.push_str(root);
    path.push('/');
    path.extend(rest.chars().map(|c| {
        if c == '\\' {
            '/'
        } else {
            c.to_ascii_lowercase()
        }
    }));
    Some(path)
}

fn valid_mask(mask: &str) -> bool {
    valid(mask) && mask.matches('*').count() <= 1
}

fn matches_mask(mask: &str, value: &str) -> bool {
    match mask.split_once('*') {
        Some((left, right)) => value
            .strip_prefix(left)
            .is_some_and(|tail| tail.ends_with(right)),
        None => value == mask,
    }
}

impl Target {
    pub(super) fn new<'a>(
        directory: &str,
        masks: impl Iterator<Item = &'a str>,
        recursive: bool,
    ) -> Result<Self, &'static str> {
        let mut directory = pattern(directory.strip_suffix(['/', '\\']).unwrap_or(directory))
            .ok_or("unsupported directory")?;
        let mut suffix = Vec::new();
        if let Some(star) = directory.find('*') {
            let split = directory[..star].rfind('/').ok_or("unanchored pattern")?;
            suffix.extend(directory[split + 1..].split('/').map(str::to_owned));
            directory.truncate(split);
        }
        let mut names = Vec::new();
        for mask in masks {
            if !valid_mask(mask) {
                return Err("unsupported file mask");
            }
            names.push(mask.to_ascii_lowercase());
        }
        Ok(Self {
            directory,
            suffix,
            masks: names,
            recursive,
        })
    }

    fn in_directory(&self, relative: &str) -> bool {
        // The suffix starts with a separator, or is empty for a direct child.
        let mut parts = relative.split('/').skip(1);
        for mask in &self.suffix {
            if !parts.next().is_some_and(|part| matches_mask(mask, part)) {
                return false;
            }
        }
        self.recursive || parts.next().is_none()
    }
    fn accepts(&self, relative: &str, file: &str) -> bool {
        self.in_directory(relative) && self.masks.iter().any(|mask| matches_mask(mask, file))
    }
}

/// Directory index for one set of observations. Borrows the rule data.
pub struct Matcher<'a> {
    catalog: &'a RuleSet,
    directories: HashMap<&'a str, Vec<(usize, &'a Target)>>,
}

impl RuleSet {
    /// Supply known presence for literal DetectFile paths, e.g.
    /// "%localappdata%/example". Return false for unknown paths.
    pub fn matcher(&self, present: impl Fn(&str) -> bool) -> Matcher<'_> {
        let mut index = Matcher {
            catalog: self,
            directories: HashMap::new(),
        };
        for (id, rule) in self.rules.iter().enumerate() {
            if !rule.detect.is_empty() && !rule.detect.iter().any(|p| present(p)) {
                continue;
            }
            for target in &rule.targets {
                index
                    .directories
                    .entry(&target.directory)
                    .or_default()
                    .push((id, target));
            }
        }
        index
    }
}

impl<'a> Matcher<'a> {
    /// Classify one observed regular file, e.g. "%AppData%\App\Cache\a.bin".
    /// A malformed name yields no evidence. Never infer file safety from a hit.
    pub fn matches(&self, observed: &str) -> Vec<&'a Evidence> {
        let Some(path) = key(observed) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        if let Some((parent, name)) = path.rsplit_once('/') {
            let mut dir = parent;
            while let Some((ancestor, _)) = dir.rsplit_once('/') {
                if let Some(targets) = self.directories.get(dir) {
                    for &(id, target) in targets {
                        if target.accepts(&parent[dir.len()..], name) {
                            hits.push(id);
                        }
                    }
                }
                dir = ancestor;
            }
        }
        hits.sort_unstable();
        hits.dedup();
        hits.into_iter()
            .map(|id| &self.catalog.rules[id].evidence)
            .collect()
    }
}

/// Index the active targets once per physical directory, then examine file basenames only.
pub struct DirectoryMatcher<'a> {
    rules: Vec<(usize, &'a Target)>,
    catalog: &'a RuleSet,
}

impl<'a> Matcher<'a> {
    pub fn directory(&self, observed: &str) -> Option<DirectoryMatcher<'a>> {
        let path = key(observed)?;
        let mut dir = path.as_str();
        let mut rules = Vec::new();
        while let Some((ancestor, _)) = dir.rsplit_once('/') {
            if let Some(targets) = self.directories.get(dir) {
                rules.extend(
                    targets
                        .iter()
                        .copied()
                        .filter(|(_, t)| t.in_directory(&path[dir.len()..])),
                );
            }
            dir = ancestor;
        }
        rules.sort_unstable_by_key(|t| t.0);
        Some(DirectoryMatcher {
            rules,
            catalog: self.catalog,
        })
    }
}

impl<'a> DirectoryMatcher<'a> {
    pub fn matches(&self, name: &str) -> Vec<&'a Evidence> {
        let mut hits = Vec::new();
        self.visit(name, |_, e| hits.push(e));
        hits
    }

    /// No temporary path, hash table or case conversion when the basename
    /// is already lower-case. Targets are in import order.
    pub fn visit(&self, name: &str, mut hit: impl FnMut(usize, &'a Evidence)) {
        if self.rules.is_empty() || !valid(name) || name.contains('*') {
            return;
        }
        let lower;
        let name = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            lower = name.to_ascii_lowercase();
            &lower
        } else {
            name
        };
        let mut last = None;
        for &(id, t) in &self.rules {
            if last != Some(id) && t.masks.iter().any(|m| matches_mask(m, name)) {
                hit(id, &self.catalog.rules[id].evidence);
                last = Some(id);
            }
        }
    }
}
