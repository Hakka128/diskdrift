//! Recognize the Windows file subset of CleanerML. XML is parsed in full
//! before any option is published. Running-process hints apply to execution,
//! which is outside the scope of name recognition.
use std::collections::HashMap;

use roxmltree::{Document, Node, ParsingOptions};

use super::{Diagnostic, Evidence, Format, Rule, Target, Unit};

type Variables<'a> = HashMap<&'a str, Vec<&'a str>>;

pub(super) fn read(source: &str, text: &str, emit: &mut impl FnMut(Unit)) {
    let settings = ParsingOptions {
        nodes_limit: 20_000,
        ..Default::default()
    };
    let doc = match Document::parse_with_options(text, settings) {
        Ok(doc) => doc,
        Err(e) => {
            emit(Err(Diagnostic {
                line: e.pos().row as usize,
                reason: "invalid CleanerML document",
            }));
            return;
        }
    };
    let root = doc.root_element();
    let Some(id) = root
        .attribute("id")
        .filter(|s| !s.is_empty() && s.len() <= 256)
    else {
        emit(Err(issue(root, "missing cleaner id")));
        return;
    };
    if !root.has_tag_name("cleaner") || !allowed(root, &["id", "os"]) || windows(root) != Ok(true) {
        emit(Err(issue(root, "expected a Windows cleaner")));
        return;
    }
    let mut vars = Variables::new();
    for node in root.children().filter(Node::is_element) {
        match node.tag_name().name() {
            "option" | "label" | "description" | "running" => {}
            "var" => {
                if let Err(reason) = variable(node, &mut vars) {
                    emit(Err(issue(node, reason)));
                    return;
                }
            }
            _ => {
                emit(Err(issue(node, "unsupported cleaner element")));
                return;
            }
        }
    }
    // Limit work across the whole document, including rejected options.
    let mut budget = 8192;
    for node in root.children().filter(|n| n.has_tag_name("option")) {
        if windows(node) != Ok(false) {
            emit(option(node, source, id, &vars, &mut budget));
        }
    }
}

fn issue(node: Node<'_, '_>, reason: &'static str) -> Diagnostic {
    Diagnostic {
        line: node.document().text_pos_at(node.range().start).row as usize,
        reason,
    }
}

fn allowed(node: Node<'_, '_>, attributes: &[&str]) -> bool {
    node.tag_name().namespace().is_none()
        && node
            .attributes()
            .all(|a| a.namespace().is_none() && attributes.contains(&a.name()))
}

fn windows(node: Node<'_, '_>) -> Result<bool, &'static str> {
    match node.attribute("os") {
        None | Some("windows") => Ok(true),
        Some("unix" | "linux" | "macos" | "darwin" | "bsd") => Ok(false),
        _ => Err("unsupported OS condition"),
    }
}

fn variable<'a>(node: Node<'a, '_>, vars: &mut Variables<'a>) -> Result<(), &'static str> {
    let name = node.attribute("name").ok_or("missing variable name")?;
    if name.is_empty() || vars.contains_key(name) || !allowed(node, &["name"]) {
        return Err("invalid or duplicate variable");
    }
    let mut values = Vec::new();
    for value in node.children().filter(Node::is_element) {
        if !windows(value)? {
            continue;
        }
        if !value.has_tag_name("value")
            || !allowed(value, &["os", "search"])
            || value.children().count() != 1
        {
            return Err("expected a literal variable value");
        }
        let base = value.text().ok_or("missing variable value")?;
        match value.attribute("search") {
            Some("glob") => {}
            None if !base.contains('*') => {}
            _ => return Err("unsupported variable search"),
        }
        values.push(base);
    }
    vars.insert(name, values);
    Ok(())
}

fn option(
    node: Node<'_, '_>,
    source: &str,
    id: &str,
    vars: &Variables<'_>,
    budget: &mut usize,
) -> Unit {
    let name = node
        .attribute("id")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| issue(node, "missing option id"))?;
    if !allowed(node, &["id", "os"]) || windows(node) != Ok(true) {
        return Err(issue(node, "unsupported option attribute"));
    }
    let mut warning = None;
    let mut targets = Vec::new();
    for child in node.children().filter(Node::is_element) {
        if !windows(child).map_err(|e| issue(child, e))? {
            continue;
        }
        match child.tag_name().name() {
            "label" | "description" => {}
            "warning" if warning.is_none() => {
                warning = Some(child.text().unwrap_or_default().into())
            }
            "action" => action(child, vars, &mut targets, budget).map_err(|e| issue(child, e))?,
            _ => return Err(issue(child, "unsupported option element")),
        }
    }
    if targets.is_empty() {
        return Err(issue(node, "no Windows file actions"));
    }
    Ok(Rule {
        evidence: Evidence {
            format: Format::CleanerMl,
            source: source.into(),
            name: format!("{id}.{name}"),
            line: node.document().text_pos_at(node.range().start).row as usize,
            warning,
        },
        detect: Vec::new(),
        targets,
    })
}

fn action(
    node: Node<'_, '_>,
    vars: &Variables<'_>,
    targets: &mut Vec<Target>,
    budget: &mut usize,
) -> Result<(), &'static str> {
    if node.attribute("command") != Some("delete")
        || node.has_children()
        || !matches!(node.attribute("type"), None | Some("f"))
        || !allowed(node, &["os", "command", "search", "path", "type"])
    {
        return Err("unsupported action or filter");
    }
    let path = node.attribute("path").ok_or("missing path")?;
    let mut append = |path: &str| {
        *budget = budget.checked_sub(1).ok_or("too many expanded targets")?;
        let target = match node.attribute("search") {
            Some("walk.all" | "walk.files") => Target::new(path, std::iter::once("*"), true)?,
            Some(search @ ("file" | "glob")) => {
                let (dir, name) = path.rsplit_once(['/', '\\']).ok_or("missing directory")?;
                if search == "file" && name.contains('*') {
                    return Err("expected a literal name");
                }
                Target::new(dir, std::iter::once(name), false)?
            }
            _ => return Err("unsupported search"),
        };
        targets.push(target);
        Ok(())
    };
    if let Some(reference) = path.strip_prefix("$$") {
        let (name, tail) = reference.split_once("$$").ok_or("invalid variable")?;
        if !tail.is_empty() && !tail.starts_with(['/', '\\']) {
            return Err("expected a directory variable");
        }
        let values = vars
            .get(name)
            .filter(|v| !v.is_empty())
            .ok_or("unresolved variable")?;
        for base in values {
            if base.len() + tail.len() > 4096 {
                return Err("expanded path too long");
            }
            append(&format!("{base}{tail}"))?;
        }
        Ok(())
    } else {
        append(path)
    }
}
