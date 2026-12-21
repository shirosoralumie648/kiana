use std::fs;

use kiana_config::settings::env_registry::{EnvClass, resolve_alias};
use kiana_config::settings::schema::{SettingsInput, settings_schema_accepts};
use kiana_config::settings::{
    ConfigPaths, DiagnosticKind, Settings, SettingsManager, SettingsManagerCreateOptions,
    StatusLineType,
};
use kiana_json::js_object::stringify;
use kiana_json::js_parse::parse;
use serde_json::json;
use tempfile::tempdir;

fn manager(text: &str) -> SettingsManager {
    SettingsManager::in_memory(serde_json::from_value(parse(text).unwrap()).unwrap())
}

#[test]
fn ui_and_workbench_defaults_match_the_published_schema() {
    let manager = manager(r#"{"ui":{"locale":"zh-CN"}}"#);
    let workbench = manager.get_workbench_settings();
    assert!(!workbench.enabled);
    assert!(!workbench.readonly);
    assert_eq!(manager.get_ui_locale(), "zh-CN");

    let (paste, paste_warnings) = manager.get_paste_settings_with_diagnostics();
    assert!(paste.enabled);
    assert_eq!((paste.max_lines, paste.max_chars), (20, 2000));
    assert!(paste_warnings.is_empty());

    let diff = manager.get_diff_settings();
    assert!(!diff.syntax_highlight);
    assert!(!diff.word_level);
    assert_eq!(diff.context_lines, 3);
    assert!(diff.show_line_numbers);

    let (status, status_warnings) = manager.get_status_line_settings_with_diagnostics();
    assert_eq!(status.kind, StatusLineType::None);
    assert!(status.items.is_empty());
    assert_eq!(status.command, None);
    assert_eq!(status.timeout_ms, 5000);
    assert_eq!(status.refresh_interval_ms, 2000);
    assert!(!status.include_ops);
    assert!(status_warnings.is_empty());

    let title = manager.get_terminal_title_settings();
    assert!(title.enabled);
    assert_eq!(title.template, "{app} - {model} - {cwd}");
    let notifications = manager.get_notifications_settings();
    assert!(notifications.enabled);
    assert!(!notifications.osc9);
    assert!(manager.get_notifications_enabled());
    assert!(
        !manager
            .get_accessibility_settings_with_env(None)
            .linear_mode
    );

    let snapshot = serde_json::to_value(manager.get_settings()).unwrap();
    for key in [
        "workbench",
        "diff",
        "statusLine",
        "terminalTitle",
        "accessibility",
    ] {
        assert!(snapshot.get(key).is_none(), "{key}");
    }
    assert_eq!(stringify(&snapshot["ui"]), r#"{"locale":"zh-CN"}"#);
    assert_eq!(stringify(&snapshot["notifications"]), r#"{"enabled":true}"#);
}

#[test]
fn workbench_readonly_only_applies_when_enabled() {
    for input in [
        r#"{"workbench":{"enabled":false,"readonly":true}}"#,
        r#"{"workbench":{"readonly":true}}"#,
    ] {
        let manager = manager(input);
        let effective = manager.get_workbench_settings();
        assert!(!effective.enabled);
        assert!(!effective.readonly);
        assert_eq!(
            manager.get_settings().workbench.unwrap().readonly,
            Some(true)
        );
    }
    let writable = manager(r#"{"workbench":{"enabled":true}}"#).get_workbench_settings();
    assert!(writable.enabled);
    assert!(!writable.readonly);
    let readonly =
        manager(r#"{"workbench":{"enabled":true,"readonly":true}}"#).get_workbench_settings();
    assert!(readonly.enabled);
    assert!(readonly.readonly);
}

#[test]
fn paste_thresholds_clamp_and_diagnose() {
    for input in ["0", "-5"] {
        let manager = manager(&format!(
            r#"{{"ui":{{"paste":{{"maxLines":{input},"maxChars":1e100}}}}}}"#
        ));
        let (effective, diagnostics) = manager.get_paste_settings_with_diagnostics();
        assert_eq!(effective.max_lines, 1);
        assert_eq!(effective.max_chars, u64::MAX);
        assert_eq!(manager.get_paste_settings(), effective);
        assert_eq!(diagnostics.len(), 2);
        assert!(
            diagnostics
                .iter()
                .all(|warning| warning.kind == DiagnosticKind::Warning)
        );
        assert!(diagnostics[0].message.contains("ui.paste.maxLines"));
        assert!(diagnostics[1].message.contains("ui.paste.maxChars"));
    }
}

#[test]
fn command_timeout_clamps_and_diagnoses() {
    for (raw, expected, warning) in [
        ("-1", 100, true),
        ("99", 100, true),
        ("100", 100, false),
        ("30000", 30_000, false),
        ("30001", 30_000, true),
        (r#""invalid""#, 5000, true),
    ] {
        let manager = manager(&format!(r#"{{"statusLine":{{"timeoutMs":{raw}}}}}"#));
        let (effective, diagnostics) = manager.get_status_line_settings_with_diagnostics();
        assert_eq!(effective.timeout_ms, expected);
        assert_eq!(diagnostics.len(), usize::from(warning));
        if let Some(diagnostic) = diagnostics.first() {
            assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
            assert!(diagnostic.message.contains("statusLine.timeoutMs"));
            assert!(diagnostic.message.contains(&expected.to_string()));
        }
    }
}

#[test]
fn accessibility_env_overrides_settings() {
    let spec = resolve_alias("KIANA_A11Y").unwrap();
    assert_eq!(spec.class, EnvClass::B);
    assert_eq!(spec.settings_key, Some("accessibility.linearMode"));
    let disabled = manager(r#"{"accessibility":{"linearMode":false}}"#);
    assert!(
        disabled
            .get_accessibility_settings_with_env(Some("1"))
            .linear_mode
    );
    let enabled = manager(r#"{"accessibility":{"linearMode":true}}"#);
    assert!(
        enabled
            .get_accessibility_settings_with_env(None)
            .linear_mode
    );
    assert!(
        !enabled
            .get_accessibility_settings_with_env(Some("0"))
            .linear_mode
    );
}

#[test]
fn wp15_settings_round_trip_through_kiana_json() {
    let text = concat!(
        r#"{"ui":{"locale":"zh-CN","paste":{"enabled":false,"maxLines":6,"maxChars":200}},"#,
        r#""notifications":{"enabled":false,"osc9":true},"#,
        r#""workbench":{"enabled":true,"readonly":true},"#,
        r#""diff":{"syntaxHighlight":true,"wordLevel":true,"contextLines":2,"showLineNumbers":false},"#,
        r#""statusLine":{"type":"items","items":["model","git-branch"],"command":null,"#,
        r#""timeoutMs":250,"refreshIntervalMs":400,"includeOps":true},"#,
        r#""terminalTitle":{"enabled":false,"template":"{app} · {model}"},"#,
        r#""accessibility":{"linearMode":true}}"#,
    );
    let raw = parse(text).unwrap();
    assert!(settings_schema_accepts(&raw));
    for serialized in [
        serde_json::to_value(serde_json::from_value::<SettingsInput>(raw.clone()).unwrap())
            .unwrap(),
        serde_json::to_value(serde_json::from_value::<Settings>(raw.clone()).unwrap()).unwrap(),
    ] {
        assert_eq!(stringify(&serialized), text);
    }

    let manager = manager(text);
    assert_eq!(manager.get_ui_locale(), "zh-CN");
    assert_eq!(json!(manager.get_paste_settings()), raw["ui"]["paste"]);
    assert_eq!(json!(manager.get_workbench_settings()), raw["workbench"]);
    assert_eq!(json!(manager.get_diff_settings()), raw["diff"]);
    assert_eq!(json!(manager.get_status_line_settings()), raw["statusLine"]);
    assert_eq!(
        json!(manager.get_terminal_title_settings()),
        raw["terminalTitle"]
    );
    assert_eq!(
        json!(manager.get_notifications_settings()),
        raw["notifications"]
    );
    assert_eq!(
        json!(manager.get_accessibility_settings_with_env(None)),
        raw["accessibility"]
    );
    assert!(!settings_schema_accepts(
        &json!({"statusLine": {"type": "unknown"}})
    ));
}

#[test]
fn status_line_command_can_be_cleared_by_a_higher_layer() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed-settings.json"),
        enterprise_settings: root.join("enterprise-settings.json"),
        user_settings: root.join("settings.json"),
    };
    let project = root.join("project");
    fs::create_dir_all(project.join(".kiana")).unwrap();
    fs::write(
        &paths.user_settings,
        r#"{"statusLine":{"type":"command","command":"status-helper"},"ui":{"paste":{"maxChars":256}}}"#,
    )
    .unwrap();
    let make_manager = || {
        SettingsManager::create_with_config_paths(
            project.to_str().unwrap(),
            root.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &paths,
        )
    };
    assert_eq!(
        make_manager().get_status_line_settings().command.as_deref(),
        Some("status-helper")
    );

    fs::write(
        project.join(".kiana/settings.json"),
        r#"{"statusLine":{"command":null},"ui":{"locale":"zh","paste":{"maxLines":3}}}"#,
    )
    .unwrap();
    let manager = make_manager();
    assert_eq!(manager.get_status_line_settings().command, None);
    assert_eq!(
        manager.get_settings().status_line.unwrap().raw("command"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(
        manager.get_status_line_settings().kind,
        StatusLineType::Command
    );
    assert_eq!(manager.get_ui_locale(), "zh");
    let paste = manager.get_paste_settings();
    assert_eq!((paste.max_lines, paste.max_chars), (3, 256));
}
