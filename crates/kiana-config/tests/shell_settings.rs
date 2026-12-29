use std::fs;
use std::path::PathBuf;

use kiana_config::settings::diagnostics::{DiagnosticKind, SettingsDiagnostic};
use kiana_config::settings::{
    BackgroundModelSetting, BackgroundSettings, Settings, SettingsManager,
    SettingsManagerCreateOptions, ShellSettings, ShellSnapshotSettings, validate_shell_settings,
};
use kiana_core::shell::{Platform, shell_config_with};
use kiana_json::js_object::stringify;
use kiana_json::js_parse::parse;
use serde_json::{Value, json};

const TRUSTED_PROJECT: SettingsManagerCreateOptions = SettingsManagerCreateOptions {
    project_trusted: Some(true),
};

const LEGACY_SETTINGS: &str = r#"{
  "theme": "dark",
  "shellPath": "/opt/bash",
  "compaction": {"reserveTokens": 120000.0}
}"#;

struct TestSettings {
    _temp: tempfile::TempDir,
    agent_dir: PathBuf,
    cwd: PathBuf,
}

impl TestSettings {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp dir");
        let agent_dir = temp.path().join("agent");
        let cwd = temp.path().join("project");
        fs::create_dir_all(&agent_dir).expect("agent dir");
        fs::create_dir_all(cwd.join(".kiana")).expect("project settings dir");
        Self {
            _temp: temp,
            agent_dir,
            cwd,
        }
    }

    fn global_path(&self) -> PathBuf {
        self.agent_dir.join("settings.json")
    }

    fn write_global(&self, value: Value) {
        fs::write(self.global_path(), stringify(&value)).expect("write global settings");
    }

    fn write_project(&self, value: Value) {
        fs::write(self.cwd.join(".kiana/settings.json"), stringify(&value))
            .expect("write project settings");
    }

    fn read_global(&self) -> Value {
        parse(&fs::read_to_string(self.global_path()).expect("read global settings"))
            .expect("parse global settings")
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_options(
            self.cwd.to_str().expect("utf-8 cwd"),
            self.agent_dir.to_str().expect("utf-8 agent dir"),
            TRUSTED_PROJECT,
        )
    }

    fn shell_defaults(&self) -> ShellSettings {
        ShellSettings::defaults(&self.agent_dir)
    }
}

fn assert_warning(diagnostics: &[SettingsDiagnostic], expected: &str) {
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].kind, DiagnosticKind::Warning);
    assert!(
        diagnostics[0].message.contains(expected),
        "expected {expected:?}, got {:?}",
        diagnostics[0].message
    );
}

#[test]
fn shell_settings_defaults() {
    let files = TestSettings::new();
    let manager = files.manager();
    let (settings, diagnostics) = manager.get_shell_settings_with_diagnostics();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        settings,
        ShellSettings {
            path: None,
            command_prefix: None,
            login: false,
            persist_cwd: true,
            default_timeout_ms: 120_000,
            max_timeout_ms: 600_000,
            max_output_chars: 30_000,
            snapshot: ShellSnapshotSettings {
                enabled: true,
                dir: files.agent_dir.join("shell-snapshots"),
                timeout_ms: 10_000,
            },
        }
    );
}

#[test]
fn shell_settings_partial_override() {
    let files = TestSettings::new();
    files.write_global(json!({
        "shell": {"defaultTimeoutMs": 300000, "login": true, "snapshot": {"enabled": false}}
    }));

    let mut expected = files.shell_defaults();
    expected.default_timeout_ms = 300_000;
    expected.login = true;
    expected.snapshot.enabled = false;
    assert_eq!(
        files.manager().get_shell_settings_with_diagnostics(),
        (expected.clone(), vec![])
    );

    files.write_project(json!({"shell": {"login": false, "snapshot": {"timeoutMs": 250}}}));
    expected.login = false;
    expected.snapshot.timeout_ms = 250;
    assert_eq!(
        files.manager().get_shell_settings_with_diagnostics(),
        (expected, vec![])
    );
}

#[test]
fn shell_settings_type_error_diagnostic() {
    let files = TestSettings::new();
    files.write_global(json!({"shell": {"defaultTimeoutMs": "120"}}));
    let manager = files.manager();
    assert_eq!(manager.get_shell_settings(), files.shell_defaults());
    assert_warning(
        &manager.shell_settings_diagnostics(),
        "shell.defaultTimeoutMs",
    );
}

#[test]
fn shell_settings_non_object_diagnostic() {
    let files = TestSettings::new();
    for shell in [json!(true), Value::Null] {
        files.write_global(json!({"settingsVersion": 1, "theme": "dark", "shell": shell}));
        let manager = files.manager();
        assert_eq!(manager.get_theme_setting().as_deref(), Some("dark"));
        assert!(manager.drain_errors().is_empty());
        assert_eq!(manager.get_shell_settings(), files.shell_defaults());
        assert_warning(
            &manager.shell_settings_diagnostics(),
            "shell must be an object",
        );
    }
    files.write_global(json!({"shell": null}));
    let manager = files.manager();
    assert_eq!(manager.get_shell_settings(), files.shell_defaults());
    assert!(manager.shell_settings_diagnostics().is_empty());
}

#[tokio::test]
async fn shell_settings_write_is_canonical() {
    let files = TestSettings::new();
    files.write_global(json!({"shell": {"login": false, "snapshot": {"enabled": false}}}));
    let manager = files.manager();
    files.write_global(json!({
        "shell": {"login": false, "snapshot": {"enabled": false}, "path": "/external/bash"}
    }));
    manager.set_shell_login(true);
    manager.flush().await;
    let errors = manager.drain_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].error.contains("settings_conflict"));
    assert_eq!(files.read_global()["shell"]["login"], false);

    manager.reload().await;
    manager.set_shell_login(true);
    manager.set_shell_persist_cwd(false);
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());

    let written = files.read_global();
    assert_eq!(
        written["shell"],
        json!({"login": true, "snapshot": {"enabled": false}, "path": "/external/bash", "persistCwd": false})
    );
    let object = written.as_object().expect("settings object");
    assert!(!object.contains_key("shellPath"));
    assert!(!object.contains_key("shellCommandPrefix"));
    let reloaded = files.manager().get_shell_settings();
    assert!(reloaded.login);
    assert!(!reloaded.persist_cwd);
}

#[test]
fn alias_shell_path_read() {
    let files = TestSettings::new();
    let legacy = json!({"shellPath": "/opt/bash", "shellCommandPrefix": "set -x"});
    files.write_global(legacy.clone());
    let memory = serde_json::from_value::<Settings>(legacy).expect("legacy settings");
    for manager in [files.manager(), SettingsManager::in_memory(memory)] {
        let (settings, diagnostics) = manager.get_shell_settings_with_diagnostics();
        assert_eq!(settings.path.as_deref(), Some("/opt/bash"));
        assert_eq!(settings.command_prefix.as_deref(), Some("set -x"));
        assert_eq!(manager.get_shell_path().as_deref(), Some("/opt/bash"));
        assert_eq!(
            manager.get_shell_command_prefix().as_deref(),
            Some("set -x")
        );
        assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
        for expected in [
            "shellPath is deprecated; use shell.path",
            "shellCommandPrefix is deprecated; use shell.commandPrefix",
        ] {
            assert!(diagnostics.iter().any(|diagnostic| {
                diagnostic.kind == DiagnosticKind::Warning && diagnostic.message == expected
            }));
        }
    }
}

#[test]
fn canonical_shadows_alias() {
    let files = TestSettings::new();
    files.write_global(json!({
        "shellPath": "/a", "shellCommandPrefix": "set -x",
        "shell": {"path": "/b", "commandPrefix": "set -e"}
    }));
    let (settings, diagnostics) = files.manager().get_shell_settings_with_diagnostics();
    assert_eq!(settings.path.as_deref(), Some("/b"));
    assert_eq!(settings.command_prefix.as_deref(), Some("set -e"));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn canonical_empty_shadows_alias() {
    let files = TestSettings::new();
    files.write_global(json!({
        "shellPath": "/a", "shellCommandPrefix": "set -x",
        "shell": {"path": "", "commandPrefix": ""}
    }));
    let (settings, diagnostics) = files.manager().get_shell_settings_with_diagnostics();
    assert_eq!(settings.path.as_deref(), Some(""));
    assert_eq!(settings.command_prefix.as_deref(), Some(""));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[tokio::test]
async fn write_migrates_legacy_key() {
    let files = TestSettings::new();
    files.write_global(json!({"shellPath": "/a", "shellCommandPrefix": "set -x"}));
    let manager = files.manager();
    manager.set_shell_path(Some("/c".into()));
    manager.flush().await;
    let written = fs::read_to_string(files.global_path()).expect("read settings");
    assert!(!written.contains("\"shellPath\""));
    assert!(!written.contains("\"shellCommandPrefix\""));
    assert_eq!(
        parse(&written).expect("settings")["shell"]["path"],
        json!("/c")
    );
    assert_eq!(files.manager().get_shell_path().as_deref(), Some("/c"));

    manager.set_shell_command_prefix(Some("set -e".into()));
    manager.flush().await;
    assert_eq!(
        files.read_global()["shell"]["commandPrefix"],
        json!("set -e")
    );

    manager.set_shell_path(None);
    manager.flush().await;
    assert_eq!(
        files.read_global()["shell"],
        json!({"commandPrefix": "set -e"})
    );
    manager.set_shell_command_prefix(None);
    manager.flush().await;
    assert!(files.read_global().get("shell").is_none());
    assert!(manager.drain_errors().is_empty());
}

#[test]
fn empty_alias_stays_empty() {
    let files = TestSettings::new();
    files.write_global(json!({"shellPath": ""}));
    let manager = files.manager();
    let custom = manager.get_shell_path();
    assert_eq!(custom.as_deref(), Some(""));
    let detected = shell_config_with(
        Platform::Linux,
        &|_| None,
        &|_| false,
        &|name| (name == "bash").then(|| "/detected/bash".to_string()),
        custom.as_deref(),
    )
    .expect("detect a shell after ignoring an empty override");
    assert_eq!(detected.shell, "/detected/bash");
}

#[test]
fn validate_shell_matrix() {
    type Change = fn(&mut ShellSettings);
    let files = TestSettings::new();
    let invalid: [(Change, &str); 9] = [
        (
            |s| s.default_timeout_ms = 0,
            "shell.defaultTimeoutMs must be > 0",
        ),
        (
            |s| s.default_timeout_ms = 700_000,
            "shell.defaultTimeoutMs must be <= shell.maxTimeoutMs",
        ),
        (|s| s.max_timeout_ms = 0, "shell.maxTimeoutMs must be > 0"),
        (|s| s.max_timeout_ms = 2_147_483_648, "2147483647"),
        (
            |s| s.max_output_chars = 999,
            "shell.maxOutputChars must be >= 1000",
        ),
        (
            |s| s.max_output_chars = 150_001,
            "shell.maxOutputChars must be <= 150000",
        ),
        (|s| s.snapshot.timeout_ms = 50, "shell.snapshot.timeoutMs"),
        (
            |s| s.snapshot.timeout_ms = 60_001,
            "shell.snapshot.timeoutMs",
        ),
        (|s| s.snapshot.dir = PathBuf::new(), "shell.snapshot.dir"),
    ];
    for (modify, expected) in invalid {
        let mut settings = files.shell_defaults();
        modify(&mut settings);
        assert_warning(&validate_shell_settings(&settings), expected);
    }

    for (timeout, output, snapshot) in [
        (120_000, 30_000, 10_000),
        (1, 1_000, 100),
        (2_147_483_647, 150_000, 60_000),
    ] {
        let mut settings = files.shell_defaults();
        settings.default_timeout_ms = timeout;
        settings.max_timeout_ms = timeout;
        settings.max_output_chars = output;
        settings.snapshot.timeout_ms = snapshot;
        let diagnostics = validate_shell_settings(&settings);
        assert!(diagnostics.is_empty(), "{settings:?}: {diagnostics:?}");
    }
}

#[test]
fn shell_nested_unknown_and_type_errors() {
    let files = TestSettings::new();
    for (shell, path) in [
        (json!({"bogus": 1}), "shell.bogus"),
        (json!({"snapshot": {"bogus": true}}), "shell.snapshot.bogus"),
        (
            json!({"snapshot": {"enabled": "yes"}}),
            "shell.snapshot.enabled",
        ),
        (
            json!({"snapshot": false}),
            "shell.snapshot must be an object",
        ),
        (json!({"maxTimeoutMs": 2.5}), "shell.maxTimeoutMs"),
        (json!({"maxOutputChars": -1}), "shell.maxOutputChars"),
    ] {
        files.write_global(json!({"shell": shell}));
        let (settings, diagnostics) = files.manager().get_shell_settings_with_diagnostics();
        assert_eq!(settings, files.shell_defaults());
        assert_warning(&diagnostics, path);
    }

    files.write_global(json!({"shell": {"defaultTimeoutMs": 120000, "maxTimeoutMs": 2500}}));
    let (settings, diagnostics) = files.manager().get_shell_settings_with_diagnostics();
    assert_eq!(settings.default_timeout_ms, 2_500);
    assert_eq!(settings.max_timeout_ms, 2_500);
    assert_warning(
        &diagnostics,
        "shell.defaultTimeoutMs must be <= shell.maxTimeoutMs",
    );

    for path in [json!(false), Value::Null] {
        files.write_global(json!({"shellPath": "/a", "shell": {"path": path}}));
        let (settings, diagnostics) = files.manager().get_shell_settings_with_diagnostics();
        assert_eq!(settings.path, None);
        assert_warning(&diagnostics, "shell.path must be a string");
    }
}

#[test]
fn background_settings_parse_and_validate() {
    let files = TestSettings::new();
    let defaults = BackgroundSettings {
        max_concurrency: 8,
        model: BackgroundModelSetting::Auto,
        retention_ms: 604_800_000,
    };
    assert_eq!(
        files.manager().get_background_settings_with_diagnostics(),
        (defaults.clone(), vec![])
    );

    for (background, path) in [
        (json!({"maxConcurrency": 0}), "background.maxConcurrency"),
        (json!({"maxConcurrency": -1}), "background.maxConcurrency"),
        (json!({"maxConcurrency": "3"}), "background.maxConcurrency"),
        (json!({"maxConcurrency": 3.5}), "background.maxConcurrency"),
        (
            json!({"maxConcurrency": 4_294_967_296_u64}),
            "background.maxConcurrency",
        ),
        (json!({"model": ""}), "background.model"),
        (json!({"model": 7}), "background.model"),
        (json!({"model": null}), "background.model"),
        (json!({"retentionMs": -1}), "background.retentionMs"),
        (json!({"retentionMs": "7d"}), "background.retentionMs"),
        (json!({"bogus": 1}), "background.bogus"),
        (json!(true), "background must be an object"),
    ] {
        files.write_global(json!({"theme": "dark", "background": background}));
        let manager = files.manager();
        assert_eq!(manager.get_theme_setting().as_deref(), Some("dark"));
        assert!(manager.drain_errors().is_empty());
        assert_eq!(manager.get_background_settings(), defaults);
        assert_warning(&manager.background_settings_diagnostics(), path);
    }

    files.write_global(json!({
        "background": {"maxConcurrency": 2, "model": "claude-haiku-5-5", "retentionMs": 0}
    }));
    assert_eq!(
        files.manager().get_background_settings_with_diagnostics(),
        (
            BackgroundSettings {
                max_concurrency: 2,
                model: BackgroundModelSetting::Model("claude-haiku-5-5".into()),
                retention_ms: 0
            },
            vec![]
        )
    );
    files.write_global(json!({"background": {"model": "off"}}));
    assert_eq!(
        files.manager().get_background_settings().model,
        BackgroundModelSetting::Off
    );
    files.write_global(json!({"background": {"model": "auto"}}));
    assert_eq!(
        files.manager().get_background_settings().model,
        BackgroundModelSetting::Auto
    );
    files.write_global(json!({"background": {"model": " OFF "}}));
    assert_eq!(
        files.manager().get_background_settings().model,
        BackgroundModelSetting::Off
    );
    files.write_global(json!({"background": {"model": "GPT-6-Luna"}}));
    assert_eq!(
        files.manager().get_background_settings().model,
        BackgroundModelSetting::Model("GPT-6-Luna".into())
    );
    for invalid in [" ", "has space", "bad\nid", "x".repeat(257).as_str()] {
        files.write_global(json!({"background": {"model": invalid}}));
        assert_eq!(
            files.manager().get_background_settings().model,
            BackgroundModelSetting::Auto
        );
        assert_warning(
            &files.manager().background_settings_diagnostics(),
            "background.model",
        );
    }
}

#[tokio::test]
async fn shell_write_byte_golden() {
    let files = TestSettings::new();
    fs::write(files.global_path(), LEGACY_SETTINGS).expect("write legacy settings");
    let manager = files.manager();
    manager.set_shell_login(true);
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());

    assert_eq!(
        fs::read(files.global_path()).expect("read global settings"),
        include_bytes!("fixtures/settings/shell_write_golden.json").as_slice()
    );
}

#[tokio::test]
async fn shell_write_is_idempotent() {
    let files = TestSettings::new();
    fs::write(files.global_path(), LEGACY_SETTINGS).expect("write legacy settings");
    let manager = files.manager();
    manager.set_shell_login(true);
    manager.flush().await;
    let first = fs::read(files.global_path()).expect("read first write");

    manager.set_shell_login(true);
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());
    assert_eq!(
        fs::read(files.global_path()).expect("read second write"),
        first
    );
}
