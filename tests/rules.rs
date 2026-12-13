//! Synthetic rule text and symbolic names only. No host profile or registry.
use diskdrift::rules::{Format, RuleSet};

const INI: &str = r"[Studio *]
DetectFile=%LocalAppData%\Studio
FileKey1=%LocalAppData%\Studio\Cache|*.bin;*.tmp|RECURSE
FileKey2=%LocalAppData%\Studio\Cache|a.bin
Warning=May rebuild
";
const XML: &str = r#"<cleaner id="studio">
  <var name="base">
    <value os="linux">~/.studio</value>
    <value os="windows">%LocalAppData%\Studio</value>
    <value os="windows">%AppData%\Studio Lite</value>
  </var>
  <option id="cache">
    <warning>Needs download</warning>
    <action command="delete" search="walk.all" path="$$base$$/Cache/"/>
  </option>
</cleaner>"#;

#[test]
fn one_observation_keeps_distinct_explanations_without_double_matching() {
    let mut rules = RuleSet::default();
    let ini = rules.import(Format::Winapp2, "sample.ini", INI);
    assert_eq!(ini.accepted, 1);
    assert!(ini.skipped.is_empty());
    assert_eq!(
        rules.import(Format::CleanerMl, "studio.xml", XML).accepted,
        1
    );
    let index = rules.matcher(|p| p == "%localappdata%/studio");
    let hits = index.matches(r"%LOCALAPPDATA%\Studio\Cache\a.BIN");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].source, "sample.ini");
    assert_eq!(hits[0].warning.as_deref(), Some("May rebuild"));
    assert_eq!(hits[1].name, "studio.cache");
    assert_eq!(hits[1].line, 7);
    assert_eq!(hits[1].warning.as_deref(), Some("Needs download"));
    assert_eq!(
        index
            .matches("%LocalAppData%/studio/cache/sub/test.tmp")
            .len(),
        2
    );
    assert_eq!(index.matches("%AppData%/Studio Lite/Cache/data").len(), 1);
    assert!(index
        .matches("%LocalAppData%/studio/cache2/a.bin")
        .is_empty());
    assert!(index.matches("~/.studio/Cache/data").is_empty());
}

#[test]
fn detection_and_direct_masks_are_not_relaxed() {
    let mut rules = RuleSet::default();
    assert_eq!(
        rules
            .import(Format::Winapp2, "a", &INI.replace("|RECURSE", ""))
            .accepted,
        1
    );
    let file = "%localappdata%/studio/cache/file.tmp";
    assert!(rules.matcher(|_| false).matches(file).is_empty());
    let index = rules.matcher(|_| true);
    assert_eq!(index.matches(file).len(), 1);
    assert!(index
        .matches("%localappdata%/studio/cache/sub/file.tmp")
        .is_empty());
    assert!(index
        .matches("%localappdata%/studio/cache/file.tmp.bak")
        .is_empty());
}

#[test]
fn unsupported_or_malformed_lines_invalidate_the_whole_section() {
    for extra in [
        r"ExcludeKey1=PATH|%LocalAppData%\Studio\Cache",
        "Unknown=1",
        "RegKey1=HKCU\\App",
        "DetectOS=10",
        "FileKey3=bad",
        "FileKey1=%AppData%\\X|*",
        "[broken",
    ] {
        let mut rules = RuleSet::default();
        let text = format!(
            "\u{feff}{INI}{extra}\n[Other]\nDetectFile=%AppData%\\X\nFileKey1=%AppData%\\X|*\n"
        );
        let report = rules.import(Format::Winapp2, "a", &text);
        assert_eq!(report.accepted, 1, "{extra}");
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].line, 6);
        let index = rules.matcher(|_| true);
        assert!(index
            .matches("%localappdata%/studio/cache/a.bin")
            .is_empty());
        assert_eq!(index.matches("%appdata%/X/a").len(), 1);
    }
}

#[test]
fn an_unhandled_xml_filter_never_leaves_a_broader_action() {
    let mut rules = RuleSet::default();
    let xml = XML.replace(
        "</option>",
        r#"
        <action command="delete" search="walk.files" path="~/app" nregex="keep"/>
      </option>
      <option id="log"><action command="delete" search="file" path="~/app/debug.log"/></option>"#,
    );
    let report = rules.import(Format::CleanerMl, "a", &xml);
    assert_eq!(report.accepted, 1);
    assert_eq!(report.skipped.len(), 1);
    let index = rules.matcher(|_| false);
    assert!(index.matches("%LocalAppData%/Studio/Cache/a").is_empty());
    assert_eq!(index.matches("%USERPROFILE%/app/debug.log").len(), 1);
    assert!(index.matches("~/app/sub/debug.log").is_empty());
}

#[test]
fn rejects_invalid_documents_and_names_without_touching_the_host() {
    for text in [
        format!("{XML}<"),
        XML.replace("$$base$$", "$$unknown$$"),
        XML.replace("$$base$$", "%PATH%"),
        XML.replace("$$base$$", "~/app/.."),
        XML.replace("$$base$$", "C:/Users"),
        XML.replace("$$base$$", "//server/share"),
        XML.replace("$$base$$", "~/a:stream"),
        XML.replace("$$base$$", "~/*/app"),
        XML.replace("command=\"delete\"", "command=\"process\""),
    ] {
        let mut rules = RuleSet::default();
        let report = rules.import(Format::CleanerMl, "a", &text);
        assert_eq!(report.accepted, 0, "{text}");
        assert!(!report.skipped.is_empty());
    }
    let mut rules = RuleSet::default();
    assert_eq!(rules.import(Format::CleanerMl, "a", XML).accepted, 1);
    let index = rules.matcher(|_| true);
    for tail in ["", "../x", "sub/./x", "x:y", "*/x", "a//b", "a/"] {
        assert!(index
            .matches(&format!("%LocalAppData%/Studio/Cache/{tail}"))
            .is_empty());
    }
}

#[test]
fn a_profile_glob_consumes_exactly_one_component_in_both_formats() {
    let mut rules = RuleSet::default();
    let xml = XML.replace(
        r#"<value os="windows">%LocalAppData%\Studio"#,
        r#"<value os="windows" search="glob">%LocalAppData%\Studio\Profile *"#,
    );
    let ini = INI.replace(r"Studio\Cache", r"Studio\*\Cache");
    assert_eq!(rules.import(Format::CleanerMl, "x", &xml).accepted, 1);
    assert_eq!(rules.import(Format::Winapp2, "w", &ini).accepted, 1);
    let index = rules.matcher(|_| true);
    for (path, count) in [
        ("Profile 1/Cache/a.bin", 2),
        ("Profile 2/Cache/sub/a.tmp", 2),
        ("Default/Cache/a.bin", 1),
        ("Cache/a.bin", 0),
        ("Profile 1/sub/Cache/a.bin", 0),
        ("Profile 1/CacheExtra/a.bin", 0),
    ] {
        assert_eq!(
            index
                .matches(&format!("%localappdata%/studio/{path}"))
                .len(),
            count,
            "{path}"
        );
    }
    assert!(index
        .matches("%localappdata%/studio/Pr*file/Cache/a.bin")
        .is_empty());
}

#[test]
fn xml_expansion_is_bounded_and_never_leaves_a_partial_option() {
    let values = "<value>~/App</value>".repeat(128);
    let actions = r#"<action command="delete" search="walk.all" path="$$x$$/Cache"/>"#.repeat(128);
    let xml = format!(
        r#"<cleaner id="app"><var name="x">{values}</var>
        <option id="cache">{actions}</option></cleaner>"#
    );
    let mut rules = RuleSet::default();
    assert_eq!(rules.import(Format::CleanerMl, "x", &xml).accepted, 0);
    assert!(rules.matcher(|_| true).matches("~/App/Cache/a").is_empty());
}

#[test]
fn file_only_globs_preserve_type_and_windows_conditions() {
    let text = r#"<cleaner id="editor" os="windows">
        <running type="exe" os="windows">editor.exe</running>
        <option id="logs">
          <action command="delete" search="glob" type="f" path="~/editor/*.log"/>
          <action command="delete" search="walk.all" os="unix" path="~/editor/other"/>
        </option>
    </cleaner>"#;
    let mut rules = RuleSet::default();
    for bad in [
        text.replace("type=\"f\"", "type=\"d\""),
        text.replace("os=\"windows\"", "os=\"unix\""),
        text.replace("*.log", "**.log"),
        format!("<!DOCTYPE cleaner>{text}"),
    ] {
        assert_eq!(rules.import(Format::CleanerMl, "xml", &bad).accepted, 0);
    }
    assert_eq!(rules.import(Format::CleanerMl, "xml", text).accepted, 1);
    let index = rules.matcher(|_| false);
    assert_eq!(index.matches("~/editor/调试.LOG").len(), 1);
    assert!(index.matches("~/editor/other/notes.log").is_empty());
}
