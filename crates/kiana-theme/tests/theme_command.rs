mod common;

use kiana_theme::{
    ThemeSource, ThemeToken, current_theme, current_theme_name, list_available_themes,
    load_theme_from_path, set_registered_themes, set_theme,
};
use kiana_tui::TerminalColorMode;
use kiana_tui::colors::color_to_hex;

#[test]
fn resolve_and_apply() {
    let _guard = common::lock();
    common::reset_theme_state();
    common::install_default_validator();
    let dir = tempfile::tempdir().unwrap();
    let path = common::write_theme_file(
        dir.path(),
        "unrelated-filename.json",
        r##"{"name":"custom","vars":{"blue":"#000000"},"colors":{"accent":"#123456"}}"##,
    );
    let listed = list_available_themes(&[dir.path().to_path_buf(), path.clone()]);
    assert!(listed.diagnostics.is_empty(), "{:?}", listed.diagnostics);
    assert_eq!(
        listed
            .themes
            .iter()
            .map(|theme| theme.name.as_str())
            .collect::<Vec<_>>(),
        ["dark", "light", "system", "custom"]
    );
    assert!(
        listed.themes[..3]
            .iter()
            .all(|theme| theme.source == ThemeSource::Builtin)
    );
    let entry = &listed.themes[3];
    assert_eq!(entry.source, ThemeSource::Custom(path.clone()));
    let previous = current_theme().unwrap();
    let mode = Some(TerminalColorMode::Truecolor);
    let custom = entry.resolve(mode).unwrap();
    assert_eq!(current_theme().unwrap().name(), previous.name());
    assert_eq!(custom.name(), Some("custom"));
    assert_eq!(custom.source_path(), Some(path.as_path()));

    let dark = listed.themes[0].resolve(mode).unwrap();
    let normally_loaded = load_theme_from_path(&path, mode).unwrap();
    let mut snapshot = String::new();
    for token in [
        ThemeToken::Accent,
        ThemeToken::Border,
        ThemeToken::ToolDiffAdded,
        ThemeToken::SyntaxKeyword,
        ThemeToken::SelectedBg,
    ] {
        assert_eq!(custom.color(token), normally_loaded.color(token));
        if token != ThemeToken::Accent {
            assert_eq!(custom.color(token), dark.color(token));
        }
        use std::fmt::Write;
        writeln!(
            snapshot,
            "{token} {}",
            color_to_hex(custom.color(token).unwrap())
        )
        .unwrap();
    }
    assert_eq!(
        snapshot,
        include_str!("snapshots/theme_command__missing_token_inheritance.snap")
            .split_once("\n---\n")
            .unwrap()
            .1
    );
    set_registered_themes(vec![custom]).unwrap();
    assert!(set_theme("custom", false).success);
    assert_eq!(current_theme_name().as_deref(), Some("custom"));
    assert_eq!(current_theme().unwrap().name(), Some("custom"));
    assert!(set_theme(previous.name().unwrap(), false).success);
    assert_eq!(current_theme().unwrap().name(), Some("dark"));
    common::reset_theme_state();
}

#[test]
fn invalid_and_unreadable_theme_paths_report_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.json");
    let malformed = common::write_theme_file(dir.path(), "malformed.json", "{");
    let invalid = common::write_theme_file(
        dir.path(),
        "invalid.json",
        r#"{"name":"bad","colors":{"accent":false}}"#,
    );
    let missing_required =
        common::write_theme_file(dir.path(), "missing-required.json", r#"{"colors":{}}"#);
    let listed = list_available_themes(&[missing.clone(), dir.path().to_path_buf()]);
    assert_eq!(listed.themes.len(), 3);
    assert_eq!(listed.diagnostics.len(), 4);
    for path in [missing, malformed, invalid, missing_required] {
        assert!(listed.diagnostics.iter().any(|diagnostic| {
            diagnostic.path == path && diagnostic.message.contains("themePaths")
        }));
    }
}
