//! WP01 的层栈、类型化设置、元数据隔离和 v0 有效配置兼容性。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kiana_config::settings::defaults::SETTINGS_DEFAULTS;
use kiana_config::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, McpServerDecision, MergedConfig,
};
use kiana_config::settings::schema::{SettingsInput, validate_settings_schema};
use kiana_config::settings::{
    ConfigPaths, CredentialsStoreMode, Settings, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope,
};
use kiana_json::js_object::{sort_js_keys, stringify, stringify_pretty};
use kiana_json::js_parse::parse;
use serde_json::{Value, json};

fn paths_in(root: &Path) -> ConfigPaths {
    ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: root.join("custom-user.json"),
    }
}

fn manager(cwd: &Path, agent: &Path, paths: &ConfigPaths) -> SettingsManager {
    SettingsManager::create_with_config_paths(
        cwd.to_str().unwrap(),
        agent.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        paths,
    )
}

fn normalized(value: &Value) -> Value {
    parse(&stringify(&sort_js_keys(value))).unwrap()
}

fn builtin_value() -> Value {
    normalized(&serde_json::to_value(SETTINGS_DEFAULTS.to_settings()).unwrap())
}

fn write_json(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, stringify_pretty(&sort_js_keys(value), 2)).unwrap();
}

#[tokio::test]
async fn all_typed_keys_come_from_merged_layers() {
    struct KeyCase {
        input_key: &'static str,
        input_value: Value,
        effective_key: &'static str,
        expected: Value,
        check_field: fn(&Settings, &Value),
        removed_paths: &'static [(&'static str, &'static str)],
    }

    macro_rules! key_case {
        ($key:literal, $value:tt, $field:ident) => {
            key_case!($key, $value, $key, json!($value), $field, &[])
        };
        ($input:literal, $value:tt, $effective:literal, $expected:expr, $field:ident, $removed:expr) => {
            KeyCase {
                input_key: $input,
                input_value: json!($value),
                effective_key: $effective,
                expected: $expected,
                check_field: |settings, expected| {
                    let expected = serde_json::from_value(expected.clone()).unwrap();
                    assert_eq!(settings.$field.as_ref(), Some(&expected), "{}", $input);
                },
                removed_paths: $removed,
            }
        };
    }

    let mut migrated_retry = builtin_value()["retry"].clone();
    migrated_retry["provider"]["maxRetryDelayMs"] = json!(4500);
    let cases = [
        key_case!("lastChangelogVersion", "2.8.1", last_changelog_version),
        key_case!("defaultProvider", "local-provider", default_provider),
        key_case!("fastModel", "local/fast", fast_model),
        key_case!("defaultModel", "local-model", default_model),
        key_case!(
            "fallbackDisabled",
            ["insufficient_balance"],
            fallback_disabled
        ),
        key_case!("fallbackModels", ["backup/model"], fallback_models),
        key_case!("fastMode", true, fast_mode),
        key_case!(
            "fastModePerSessionOptIn",
            true,
            fast_mode_per_session_opt_in
        ),
        key_case!("textVerbosity", "high", text_verbosity),
        key_case!("alwaysThinkingEnabled", false, always_thinking_enabled),
        key_case!("tools", {"read": {"lineNumbers": false}}, tools),
        key_case!("web", {"fetch": {"proxy": "none"}}, web),
        key_case!("ide", {"autoConnect": false}, ide),
        key_case!("git", {"statusContext": {"enabled": false}}, git),
        key_case!("review", {"defaultEffort": "low"}, review),
        key_case!("sessionRetention", {"cleanupPeriodDays": 7}, session_retention),
        key_case!("pm", {"location":"cloud"}, pm),
        key_case!("backup", {"enabled":true,"scope":"sessions"}, backup),
        key_case!("telemetry", {"traces": {"timeoutMs": 3000}}, telemetry),
        key_case!("updates", {"check": false, "channel": "stable"}, updates),
        key_case!("defaultThinkingLevel", "high", default_thinking_level),
        key_case!(
            "modelThinkingLevels",
            {"local-provider/local-model": "low"},
            model_thinking_levels
        ),
        key_case!("transport", "websocket-cached", transport),
        key_case!("sessionShareDestination", "gist", session_share_destination),
        key_case!("steeringMode", "all", steering_mode),
        key_case!("followUpMode", "all", follow_up_mode),
        key_case!("theme", "dark", theme),
        key_case!(
            "compaction",
            {"enabled": false, "reserveTokens": 4096, "keepRecentTokens": 8192},
            compaction
        ),
        key_case!("branchSummary", {"reserveTokens": 2048, "skipPrompt": true}, branch_summary),
        key_case!(
            "retry",
            {"maxDelayMs": 4500},
            "retry",
            migrated_retry,
            retry,
            &[("/retry/maxDelayMs", "retry.maxDelayMs")]
        ),
        key_case!("hideThinkingBlock", true, hide_thinking_block),
        key_case!("showCacheMissNotices", true, show_cache_miss_notices),
        key_case!("externalEditor", "local-editor", external_editor),
        key_case!("shellPath", "/bin/local-shell", shell_path),
        key_case!("quietStartup", "header", quiet_startup),
        key_case!("defaultProjectTrust", "never", default_project_trust),
        key_case!("shellCommandPrefix", "set -eu", shell_command_prefix),
        key_case!("npmCommand", ["local-npm", "install"], npm_command),
        key_case!("collapseChangelog", true, collapse_changelog),
        key_case!("enableInstallTelemetry", false, enable_install_telemetry),
        key_case!("enableAnalytics", true, enable_analytics),
        key_case!("trackingId", "local-tracking-id", tracking_id),
        key_case!(
            "packages",
            [{"source": "npm:local-package", "autoload": false}],
            packages
        ),
        key_case!("extensions", ["./local-extension.ts"], extensions),
        key_case!("deviceId", "local-device-id", device_id),
        key_case!(
            "skills",
            {"customDirectories": ["./local-skills"]},
            "skills",
            json!(["./local-skills"]),
            skills,
            &[("/skills/customDirectories", "skills.customDirectories")]
        ),
        key_case!("prompts", ["./local-prompts"], prompts),
        key_case!("themes", ["./local-themes"], themes),
        key_case!("enableSkillCommands", false, enable_skill_commands),
        key_case!(
            "terminal",
            {
                "showImages": false,
                "imageWidthCells": 72,
                "clearOnShrink": true,
                "showTerminalProgress": true,
            },
            terminal
        ),
        key_case!("images", {"autoResize": false, "blockImages": true}, images),
        key_case!("ui", {"locale": "zh-CN", "outputLanguage": "ja", "paste": {"maxLines": 5}}, ui),
        key_case!("output_language", "fr", output_language),
        key_case!("notifications", {"enabled": false, "osc9": true}, notifications),
        key_case!("workbench", {"enabled": true, "readonly": true}, workbench),
        key_case!("diff", {"wordLevel": true, "contextLines": 2}, diff),
        key_case!("statusLine", {"type": "items", "items": ["model"], "includeOps": true}, status_line),
        key_case!("terminalTitle", {"template": "{app} · {model}"}, terminal_title),
        key_case!("accessibility", {"linearMode": true}, accessibility),
        key_case!(
            "enabledModels",
            ["local-provider/local-model"],
            enabled_models
        ),
        key_case!("defaultTools", ["read", "grep"], default_tools),
        key_case!("doubleEscapeAction", "rewind", double_escape_action),
        key_case!("treeFilterMode", "no-tools", tree_filter_mode),
        key_case!("thinkingBudgets", {"low": 1024}, thinking_budgets),
        key_case!("editorPaddingX", 2, editor_padding_x),
        key_case!("outputPad", 0, output_pad),
        key_case!("autocompleteMaxVisible", 8, autocomplete_max_visible),
        key_case!("showHardwareCursor", true, show_hardware_cursor),
        key_case!(
            "markdown",
            {"codeBlockIndent": "    ", "mermaid": "final"},
            markdown
        ),
        key_case!("warnings", {"anthropicExtraUsage": false}, warnings),
        key_case!("codemode", {"mode": "only", "inlineBudget": 1800}, codemode),
        key_case!("sessionDir", "./local-sessions", session_dir),
        key_case!("httpProxy", "http://localhost:8123", http_proxy),
        key_case!("httpIdleTimeoutMs", 16000, http_idle_timeout_ms),
        key_case!("credentials", {"store": "keyring"}, credentials),
        key_case!(
            "http",
            {"caFile": "local-ca.pem", "clientCert": "client.pem", "clientKey": "client.key.pem",
             "clientKeyPassphrase": "test-only"},
            http
        ),
        key_case!("cacheWarming", "idle", cache_warming),
        key_case!("cacheRetention", "1h", cache_retention),
        key_case!(
            "websocketConnectTimeoutMs",
            "disabled",
            websocket_connect_timeout_ms
        ),
        key_case!("tuiMode", "fullscreen", tui_mode),
        key_case!(
            "fullscreenExitOutput",
            "resume-hint",
            fullscreen_exit_output
        ),
        key_case!("fullscreenScrollbar", "hidden", fullscreen_scrollbar),
        key_case!("fullscreenCopyOnSelect", false, fullscreen_copy_on_select),
        key_case!(
            "fullscreenWheelScrollLines",
            4,
            fullscreen_wheel_scroll_lines
        ),
        key_case!(
            "queueMode",
            "all",
            "steeringMode",
            json!("all"),
            steering_mode,
            &[("/queueMode", "queueMode")]
        ),
        key_case!(
            "websockets",
            true,
            "transport",
            json!("websocket"),
            transport,
            &[("/websockets", "websockets")]
        ),
        key_case!(
            "shell",
            {"path": "/bin/local-shell", "snapshot": {"enabled": false}},
            shell
        ),
        key_case!(
            "background",
            {"maxConcurrency": 2, "retentionMs": 0},
            background
        ),
        key_case!(
            "workEngagement",
            {"policy": "project", "projectPmBudget": 24000},
            work_engagement
        ),
        key_case!("work", {"context":{"compiler":"on"}}, work),
        key_case!("env", {"CI": true}, "env", json!({"CI": "true"}), env, &[]),
        key_case!("profiles", {"ci": {"theme": "dark"}}, profiles),
        key_case!(
            "planning",
            {"planMode": "strict", "maxInProgress": 2},
            planning
        ),
        key_case!("disableAllHooks", true, disable_all_hooks),
        key_case!("hooksRequireApproval", true, hooks_require_approval),
        key_case!(
            "allowedHttpHookUrls",
            ["https://hooks.example/*"],
            allowed_http_hook_urls
        ),
        key_case!("httpHookAllowedEnvVars", ["CI"], http_hook_allowed_env_vars),
        key_case!("security", {"httpHookAllowedEnvVars": ["CI"]}, security),
        key_case!(
            "hookTrust",
            ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
            hook_trust
        ),
        key_case!("sandbox", {"mode": "workspace-write"}, sandbox),
        key_case!("memory", {"enabled": true, "autoExtract": false}, memory),
    ];

    let known_keys: BTreeSet<_> = Settings::known_keys()
        .iter()
        .chain(SettingsInput::known_keys())
        .copied()
        .filter(|key| *key != "$schema")
        .collect();
    let mut case_keys: Vec<_> = cases.iter().map(|case| case.input_key).collect();
    case_keys.sort_unstable();
    assert_eq!(case_keys, known_keys.into_iter().collect::<Vec<_>>());

    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let schema = "https://example.invalid/user-settings.schema.json";
    write_json(&paths.user_settings, &json!({"$schema": schema}));
    let manager = manager(&cwd, &temp.path().join("agent"), &paths);

    for case in cases {
        let input = json!({(case.input_key): case.input_value});
        validate_settings_schema(&input)
            .unwrap_or_else(|error| panic!("{}: {error}", case.input_key));
        let source = if matches!(case.input_key, "hookTrust" | "workEngagement") {
            write_json(&local_path, &json!({}));
            write_json(
                &paths.user_settings,
                &json!({"$schema": schema, (case.input_key): case.input_value}),
            );
            ConfigLayerSource::User
        } else {
            write_json(&local_path, &input);
            ConfigLayerSource::Local
        };
        manager.reload().await;
        assert!(manager.drain_errors().is_empty(), "{}", case.input_key);
        let resolved = manager.resolved();
        (case.check_field)(&manager.get_settings(), &case.expected);
        assert_eq!(
            resolved.value()[case.effective_key],
            case.expected,
            "{}",
            case.input_key
        );
        assert_eq!(
            resolved.origin(case.effective_key),
            Some(source),
            "{}",
            case.input_key
        );
        for &(pointer, key_path) in case.removed_paths {
            assert!(resolved.value().pointer(pointer).is_none(), "{pointer}");
            assert_eq!(resolved.origin(key_path), None, "{key_path}");
        }
    }

    let resolved = manager.resolved();
    assert_eq!(
        manager.get_global_settings().schema.as_deref(),
        Some(schema)
    );
    assert_eq!(manager.get_settings().schema, None);
    assert!(resolved.value().get("$schema").is_none());
    assert!(resolved.origin("$schema").is_none());

    let raw_cases = [
        ("permissions", json!({"mode": "accept-edits"})),
        (
            "hooks",
            json!({
                "PreToolUse": [{
                    "matcher": "read",
                    "hooks": [{"type": "command", "command": "true"}],
                }],
            }),
        ),
        ("cron", json!({"enabled": true, "intervalSecs": 30})),
        ("continuity", json!({"enabled": true})),
    ];
    let raw = Value::Object(
        raw_cases
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect(),
    );
    write_json(&local_path, &raw);
    manager.reload().await;
    assert!(manager.drain_errors().is_empty());
    let resolved = manager.resolved();
    for (key, value) in raw_cases {
        assert_eq!(resolved.value()[key], value, "{key}");
        assert_eq!(
            resolved.origin(key),
            Some(ConfigLayerSource::Local),
            "{key}"
        );
    }

    let wrong_types = json!({
        "theme": 7,
        "transport": false,
        "hideThinkingBlock": "false",
        "branchSummary": {"reserveTokens": "4096"},
    });
    write_json(&local_path, &wrong_types);
    manager.reload().await;
    assert!(manager.drain_errors().is_empty());
    let settings = manager.get_settings();
    for key in ["theme", "transport", "hideThinkingBlock"] {
        assert_eq!(settings.extra.get(key), wrong_types.get(key), "{key}");
    }
    let branch_summary = settings.branch_summary.as_ref().unwrap();
    assert_eq!(branch_summary.reserve_tokens, None);
    assert_eq!(branch_summary.extra["reserveTokens"], json!("4096"));
    assert_eq!(manager.get_theme_setting(), None);
    assert_eq!(manager.get_transport(), SETTINGS_DEFAULTS.transport);
    assert!(manager.get_hide_thinking_block());
    assert_eq!(manager.get_branch_summary_settings().reserve_tokens, 4096.0);
}

#[test]
fn builtin_layer_is_prefilled_and_fingerprint_stable() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let expected = builtin_value();
    let layer = ConfigLayer::new(ConfigLayerSource::Builtin, expected.clone());
    let resolve = |cwd: &Path| {
        let paths = paths_in(cwd);
        for path in [
            &paths.system_dir,
            &paths.managed_settings,
            &paths.enterprise_settings,
            &paths.user_settings,
        ] {
            assert!(!path.exists(), "{}", path.display());
        }
        let manager = manager(cwd, &cwd.join("agent"), &paths);
        assert!(manager.drain_errors().is_empty());
        assert!(manager.resolve_error().is_none());
        let resolved = manager.resolved();
        let first_layer = &resolved.layer_fingerprints()[0];
        assert_eq!(first_layer.source, ConfigLayerSource::Builtin);
        assert!(first_layer.path.is_none());
        assert_eq!(first_layer.fingerprint, layer.fingerprint());
        assert_eq!(resolved.value()["compaction"]["enabled"], json!(true));
        assert_eq!(
            resolved.origin("compaction.enabled"),
            Some(ConfigLayerSource::Builtin)
        );
        assert_eq!(resolved.value(), &expected);
        resolved.fingerprint().to_owned()
    };

    let fingerprint = resolve(first.path());
    assert_eq!(fingerprint, resolve(first.path()));
    assert_eq!(fingerprint, resolve(second.path()));
    assert_eq!(fingerprint, resolve(second.path()));
}

fn assert_no_metadata(resolved: &MergedConfig) {
    for key in ["$schema", "settingsVersion"] {
        assert!(resolved.value().get(key).is_none(), "{key}");
        assert!(resolved.origin(key).is_none(), "{key}");
        let prefix = format!("{key}.");
        assert!(
            resolved
                .origins()
                .keys()
                .all(|path| path != key && !path.starts_with(&prefix)),
            "{key}"
        );
    }
}

#[test]
fn metadata_keys_never_enter_effective_config() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let user = json!({
        "$schema": "https://example/user.json",
        "settingsVersion": 0,
        "profiles": {"user": {"theme": "light"}},
    });
    let project = json!({
        "$schema": "https://example/project.json",
        "settingsVersion": 1,
        "profiles": {"project": {"theme": "dark"}},
        "custom": {"profiles": "nested data"},
    });
    let local = json!({
        "$schema": "x",
        "settingsVersion": 2,
        "profiles": {"local": {"theme": "system"}},
        "theme": "dark",
    });
    write_json(&paths.user_settings, &user);
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(&project_path, &project);
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(&local_path, &local);

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    assert_no_metadata(&manager.resolved());
    assert!(manager.get_settings().schema.is_none());
    assert!(manager.get_settings().raw("settingsVersion").is_none());
    assert_eq!(
        manager.get_settings().raw("profiles"),
        Some(json!({
            "user": {"theme": "light"},
            "project": {"theme": "dark"},
            "local": {"theme": "system"},
        }))
    );
    assert_eq!(
        manager.get_global_settings().schema.as_deref(),
        Some("https://example/user.json")
    );
    assert_eq!(
        manager.get_global_settings().raw("profiles"),
        Some(user["profiles"].clone())
    );
    assert_eq!(
        manager.get_project_settings().schema.as_deref(),
        Some("https://example/project.json")
    );
    assert_eq!(
        manager.resolved().value()["custom"]["profiles"],
        "nested data"
    );
    assert_eq!(manager.get_theme().as_deref(), Some("dark"));

    manager.set_theme("light".to_string());
    let saved = parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap();
    for key in ["$schema", "profiles"] {
        assert_eq!(saved[key], user[key], "{key}");
    }
    assert_eq!(saved["settingsVersion"], 1);
    assert_eq!(saved["theme"], "light");
    assert!(!temp.path().join("agent/settings.json").exists());
    assert_no_metadata(&manager.resolved());
    assert_eq!(
        manager.resolved().origin("theme"),
        Some(ConfigLayerSource::Local)
    );
    assert!(manager.drain_errors().is_empty());

    let local_only = ConfigLayers::new()
        .with_layer(ConfigLayer::new(ConfigLayerSource::Local, local).with_path(local_path))
        .resolve()
        .unwrap();
    assert_no_metadata(&local_only);
    assert_eq!(
        local_only.value()["profiles"],
        json!({"local": {"theme": "system"}})
    );
    assert_eq!(local_only.origin("theme"), Some(ConfigLayerSource::Local));
}

#[tokio::test]
async fn explicit_overrides_replace_and_clear_one_layer_per_source() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    write_json(&paths.user_settings, &json!({"theme": "user"}));
    let (layers, errors) = ConfigLayers::with_paths(&cwd, &paths);
    assert!(errors.is_empty());
    assert_eq!(layers.layers().len(), 1);
    assert_eq!(
        layers.layers()[0].path.as_deref(),
        Some(paths.user_settings.as_path())
    );

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    manager.set_cli_overrides(json!({"theme": "cli", "oldCli": true}));
    manager.push_session_layer(json!({"theme": "session", "oldSession": true}));
    let first = manager.resolved();
    manager.push_session_layer(json!({"theme": "new session"}));
    manager.set_cli_overrides(json!({"theme": "new cli"}));
    manager.set_default_model("written".to_string());
    manager.reload().await;

    let second = manager.resolved();
    assert_ne!(first.fingerprint(), second.fingerprint());
    assert!(second.value().get("oldCli").is_none());
    assert!(second.value().get("oldSession").is_none());
    assert_eq!(second.value()["theme"], "new session");
    assert_eq!(second.origin("theme"), Some(ConfigLayerSource::Session));
    let fingerprints = second.layer_fingerprints();
    let sources: Vec<_> = fingerprints.iter().map(|layer| layer.source).collect();
    assert_eq!(
        sources,
        [
            ConfigLayerSource::Builtin,
            ConfigLayerSource::User,
            ConfigLayerSource::CliFlag,
            ConfigLayerSource::Session,
        ]
    );

    manager.clear_session_layers();
    assert_eq!(manager.get_theme().as_deref(), Some("new cli"));
    manager.clear_cli_overrides();
    assert_eq!(manager.get_theme().as_deref(), Some("user"));
    let saved = parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({"settingsVersion": 1, "theme": "user", "defaultModel": "written"})
    );
    let device_id = manager.get_or_create_device_id();
    assert_eq!(manager.resolved().value()["deviceId"], device_id);
    let permissions = json!({"mode": "read-only"});
    manager
        .commit_permissions(SettingsScope::Global, None, permissions.clone())
        .await
        .unwrap();
    let saved = parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap();
    assert_eq!(saved["permissions"], permissions);
    assert_eq!(manager.resolved().value()["permissions"], permissions);
    assert!(manager.drain_errors().is_empty());
}

#[test]
fn v0_effective_matches_baseline() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings/v0_effective_baseline");
    let mut cases: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), 8);
    let defaults = builtin_value();

    for case in cases {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("project");
        let agent = temp.path().join("agent");
        let paths = paths_in(temp.path());
        let project_path = ConfigLayerSource::Project
            .standard_path_with(&paths, &cwd)
            .unwrap();
        fs::create_dir_all(project_path.parent().unwrap()).unwrap();
        fs::copy(case.join("user.json"), &paths.user_settings).unwrap();
        fs::copy(case.join("project.json"), project_path).unwrap();
        let expected = parse(&fs::read_to_string(case.join("golden.json")).unwrap()).unwrap();
        let case_name = case.file_name().unwrap().to_str().unwrap();

        let settings = manager(&cwd, &agent, &paths);
        assert!(settings.drain_errors().is_empty(), "{case_name}");
        let resolved = settings.resolved();
        let typed = normalized(&serde_json::to_value(settings.get_settings()).unwrap());
        let mut differences = Vec::new();
        for actual in [resolved.value(), &typed] {
            compare_paths(
                Some(&expected),
                Some(actual),
                Some(&defaults),
                "",
                &resolved,
                &mut differences,
            );
        }
        assert!(
            differences.is_empty(),
            "{case_name}:\n{}",
            differences.join("\n")
        );
    }
}

fn append_key(path: &str, key: &str) -> String {
    let key = key.replace('\\', "\\\\").replace('.', "\\.");
    if path.is_empty() {
        key
    } else {
        format!("{path}.{key}")
    }
}

fn compare_paths(
    expected: Option<&Value>,
    actual: Option<&Value>,
    builtin: Option<&Value>,
    path: &str,
    resolved: &MergedConfig,
    differences: &mut Vec<String>,
) {
    if expected == actual {
        return;
    }
    if expected.is_none()
        && (actual != builtin
            || builtin.is_none()
            || resolved.origin(path) != Some(ConfigLayerSource::Builtin))
    {
        differences.push(format!(
            "{path}: unexpected addition {actual:?} ({:?})",
            resolved.origin(path)
        ));
        return;
    }
    match (expected, actual) {
        (Some(Value::Object(expected)), Some(Value::Object(actual))) => {
            for key in expected
                .keys()
                .chain(actual.keys().filter(|key| !expected.contains_key(*key)))
            {
                compare_paths(
                    expected.get(key),
                    actual.get(key),
                    builtin.and_then(|value| value.get(key)),
                    &append_key(path, key),
                    resolved,
                    differences,
                );
            }
        }
        (Some(Value::Array(expected)), Some(Value::Array(actual))) => {
            for index in 0..expected.len().max(actual.len()) {
                compare_paths(
                    expected.get(index),
                    actual.get(index),
                    builtin.and_then(|value| value.get(index)),
                    &append_key(path, &index.to_string()),
                    resolved,
                    differences,
                );
            }
        }
        (None, Some(Value::Object(actual))) => {
            for (key, value) in actual {
                compare_paths(
                    None,
                    Some(value),
                    builtin.and_then(|value| value.get(key)),
                    &append_key(path, key),
                    resolved,
                    differences,
                );
            }
        }
        (None, Some(Value::Array(actual))) => {
            for (index, value) in actual.iter().enumerate() {
                compare_paths(
                    None,
                    Some(value),
                    builtin.and_then(|value| value.get(index)),
                    &append_key(path, &index.to_string()),
                    resolved,
                    differences,
                );
            }
        }
        (None, Some(_)) => {}
        _ => differences.push(format!("{path}: expected {expected:?}, got {actual:?}")),
    }
}

#[tokio::test]
async fn local_scope_typed_keys_are_effective() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(&paths.user_settings, &json!({"theme": "light"}));
    write_json(
        &project_path,
        &json!({"theme": "light", "defaultModel": "project-model"}),
    );
    let mut local = json!({
        "theme": "dark",
        "defaultModel": "local-model",
        "permissions": {"mode": "accept-edits"},
        "queueMode": "all",
    });
    write_json(&local_path, &local);

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    let typed = manager.get_settings();
    assert_eq!(typed.theme.as_deref(), Some("dark"));
    assert_eq!(typed.default_model.as_deref(), Some("local-model"));
    let resolved = manager.resolved();
    assert_eq!(resolved.origin("theme"), Some(ConfigLayerSource::Local));
    assert_eq!(resolved.value()["permissions"]["mode"], "accept-edits");
    let local_fingerprint = resolved
        .layer_fingerprints()
        .iter()
        .find(|layer| layer.source == ConfigLayerSource::Local)
        .expect("Local layer fingerprint");
    kiana_config::settings::versioning::migrate_to_current(&mut local).unwrap();
    assert_eq!(
        local_fingerprint.path.as_deref(),
        Some(local_path.as_path())
    );
    assert_eq!(
        local_fingerprint.fingerprint,
        ConfigLayer::new(ConfigLayerSource::Local, local).fingerprint()
    );
    assert!(manager.drain_errors().is_empty());

    write_json(
        &local_path,
        &json!({"defaultModel": "local-model-reloaded"}),
    );
    manager.reload().await;
    assert_eq!(
        manager.get_settings().default_model.as_deref(),
        Some("local-model-reloaded")
    );
    assert_eq!(
        manager.resolved().origin("theme"),
        Some(ConfigLayerSource::Project)
    );

    fs::write(&local_path, "{\n  \"theme\": }").unwrap();
    manager.reload().await;
    assert_eq!(
        manager.get_settings().default_model.as_deref(),
        Some("local-model-reloaded")
    );
    let errors = manager.drain_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].path.as_deref(), local_path.to_str());
    assert!(errors[0].message().contains(":2:"));

    fs::remove_file(&local_path).unwrap();
    manager.reload().await;
    assert_eq!(
        manager.get_settings().default_model.as_deref(),
        Some("project-model")
    );
    assert!(manager.drain_errors().is_empty());
}

#[tokio::test]
async fn untrusted_project_ignores_project_and_local_layers() {
    use kiana_config::settings::PROJECT_NOT_TRUSTED_WRITE_MESSAGE;
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let untrusted = json!({"theme": "dark", "permissions": {"mode": "bypassPermissions"}});
    write_json(&paths.user_settings, &json!({"theme": "light"}));
    write_json(&project_path, &untrusted);
    write_json(&local_path, &untrusted);
    let hash = |path: &Path| Sha256::digest(fs::read(path).unwrap());
    let (project_hash, local_hash) = (hash(&project_path), hash(&local_path));
    let create_untrusted = || {
        SettingsManager::create_with_config_paths(
            cwd.to_str().unwrap(),
            temp.path().join("agent").to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
            &paths,
        )
    };

    let manager = create_untrusted();
    assert_eq!(manager.get_settings().theme.as_deref(), Some("light"));
    let resolved = manager.resolved();
    assert_ne!(resolved.value()["permissions"]["mode"], "bypassPermissions");
    assert_eq!(resolved.origin("theme"), Some(ConfigLayerSource::User));
    let is_project_source = |source| {
        matches!(
            source,
            ConfigLayerSource::Project | ConfigLayerSource::Local
        )
    };
    assert!(!resolved.origins().values().copied().any(is_project_source));
    assert!(
        !resolved
            .layer_fingerprints()
            .iter()
            .any(|layer| is_project_source(layer.source))
    );
    assert!(manager.drain_errors().is_empty());

    manager.set_project_trusted(true);
    assert_eq!(manager.get_settings().theme.as_deref(), Some("dark"));
    assert_eq!(
        manager.resolved().origin("theme"),
        Some(ConfigLayerSource::Local)
    );
    manager.set_project_trusted(false);
    assert_eq!(manager.get_settings().theme.as_deref(), Some("light"));
    assert!(manager.drain_errors().is_empty());

    let error = manager
        .update_project_permissions(|_| panic!("untrusted project mutation must not run"))
        .unwrap_err();
    assert_eq!(error.message(), PROJECT_NOT_TRUSTED_WRITE_MESSAGE);
    manager.set_theme("user-theme".to_string());
    manager.flush().await;
    assert_eq!(
        parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap()["theme"],
        "user-theme"
    );
    assert_eq!(hash(&project_path), project_hash);
    assert_eq!(hash(&local_path), local_hash);

    // Invalid files would report load errors if either path were read.
    for path in [&project_path, &local_path] {
        fs::write(path, "{").unwrap();
    }
    assert!(create_untrusted().drain_errors().is_empty());
    manager.reload().await;
    assert!(manager.drain_errors().is_empty());
    assert_eq!(manager.get_settings().theme.as_deref(), Some("user-theme"));

    fs::remove_file(&local_path).unwrap();
    manager.set_theme("another-user-theme".to_string());
    manager.flush().await;
    assert!(!local_path.exists());
}

#[tokio::test]
async fn policy_layers_feed_typed_keys_in_precedence_order() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let system = ConfigLayerSource::System
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let project = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &system,
        &json!({"defaultModel": "s", "theme": "system", "unknownPolicyField": true}),
    );
    write_json(
        &paths.managed_settings,
        &json!({
            "defaultModel": "m",
            "disableBypassPermissionsMode": true,
            "allowManagedPermissionRulesOnly": true,
            "permissions": {"deny": ["bash:managed-deny"]}
        }),
    );
    write_json(
        &paths.enterprise_settings,
        &json!({"defaultModel": "e", "theme": "enterprise"}),
    );
    write_json(&paths.user_settings, &json!({}));
    write_json(
        &project,
        &json!({"permissions": {
            "mode": "bypassPermissions",
            "disableBypassPermissionsMode": false,
            "deny": ["bash:project-deny"]
        }}),
    );

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    let typed = manager.get_settings();
    assert_eq!(typed.default_model.as_deref(), Some("e"));
    assert_eq!(typed.theme.as_deref(), Some("enterprise"));
    let resolved = manager.resolved();
    assert_eq!(
        resolved.origin("defaultModel"),
        Some(ConfigLayerSource::Enterprise)
    );
    assert!(resolved.policy().disable_bypass_permissions_mode);
    assert_eq!(
        resolved.value()["permissions"]["disableBypassPermissionsMode"],
        true
    );
    assert_eq!(
        resolved.value()["permissions"]["deny"],
        json!(["bash:managed-deny", "bash:project-deny"])
    );
    assert!(resolved.diagnostics().iter().any(|diagnostic| {
        diagnostic.file == system && diagnostic.key_path == "unknownPolicyField"
    }));
    assert!(manager.drain_errors().is_empty());

    fs::remove_file(&paths.enterprise_settings).unwrap();
    manager.reload().await;
    assert_eq!(manager.get_settings().default_model.as_deref(), Some("m"));
    assert_eq!(
        manager.resolved().origin("defaultModel"),
        Some(ConfigLayerSource::Managed)
    );

    fs::remove_file(&paths.managed_settings).unwrap();
    write_json(&system, &json!({"defaultModel": "s2", "theme": "system2"}));
    fs::write(&paths.enterprise_settings, "{").unwrap();
    manager.reload().await;
    assert_eq!(manager.get_settings().default_model.as_deref(), Some("s2"));
    assert_eq!(manager.get_settings().theme.as_deref(), Some("system2"));
    assert_eq!(
        manager.resolved().origin("defaultModel"),
        Some(ConfigLayerSource::System)
    );
    let errors = manager.drain_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0].path.as_deref(),
        paths.enterprise_settings.to_str()
    );
    assert!(manager.drain_errors().is_empty());

    write_json(&paths.enterprise_settings, &json!({"defaultModel": "e"}));
    manager.reload().await;
    assert_eq!(manager.get_settings().default_model.as_deref(), Some("e"));
    manager.set_default_model("user".to_string());
    manager.flush().await;
    assert_eq!(manager.get_settings().default_model.as_deref(), Some("e"));
    assert_eq!(
        manager.resolved().origin("defaultModel"),
        Some(ConfigLayerSource::Enterprise)
    );
    assert_eq!(
        parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap()["defaultModel"],
        "user"
    );
}

#[test]
fn null_deletes_key_at_layer() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &paths.user_settings,
        &json!({
            "": {"existing": true},
            "http": {"proxy": "p"},
            "theme": "light",
            "permissions": {"deny": ["a"], "mode": "read-only"},
            "defaultTools": ["read"],
        }),
    );
    write_json(
        &local_path,
        &json!({
            "": {"$schema": "nested"},
            "http": {
                "proxy": null,
                "tls": {"certificates": {"client": null, "server": "cert.pem"}},
            },
            "theme": null,
            "permissions": {"deny": null, "mode": null},
            "defaultTools": null,
            "unsetCustomKey": null,
        }),
    );
    let local_bytes = fs::read(&local_path).unwrap();

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    let (layers, errors) = ConfigLayers::with_paths(&cwd, &paths);
    assert!(errors.is_empty(), "{errors:?}");
    let manager_config = manager.resolved();
    let layered_config = layers.resolve().unwrap();
    for resolved in [manager_config.as_ref(), &layered_config] {
        let value = resolved.value();
        assert_eq!(value[""]["$schema"], "nested");
        assert_eq!(value["http"]["proxy"], "p");
        assert_eq!(value["theme"], "light");
        assert_eq!(value["permissions"]["deny"], json!(["a"]));
        assert_eq!(value["permissions"]["mode"], "read-only");
        assert_eq!(value["defaultTools"], json!(["read"]));
        assert_eq!(resolved.origin("http.proxy"), Some(ConfigLayerSource::User));
        assert_eq!(
            value["http"]["tls"]["certificates"],
            json!({"server": "cert.pem"})
        );
        assert!(resolved.origin("http.tls.certificates.client").is_none());
        assert!(value.get("unsetCustomKey").is_none());
        assert!(resolved.origin("unsetCustomKey").is_none());
    }
    assert_eq!(manager.get_theme().as_deref(), Some("light"));
    assert_eq!(manager.get_default_tools(), Some(vec!["read".to_string()]));
    assert_eq!(fs::read(&local_path).unwrap(), local_bytes);
    assert!(manager.drain_errors().is_empty());

    let nest = |leaf| (0..150).fold(leaf, |child, _| json!({"nested": child}));
    let deep = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            nest(json!({"key": 1})),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Local,
            nest(json!({"key": null})),
        ))
        .resolve()
        .unwrap();
    let path = "/nested".repeat(150) + "/key";
    assert_eq!(deep.value().pointer(&path), Some(&json!(1)));

    let policy = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Managed,
            json!({"allowedMcpServers": [{"serverName": null, "server_name": "docs"}]}),
        ))
        .resolve()
        .unwrap();
    assert_eq!(
        policy.value()["allowed_mcp_servers"],
        json!([{"server_name": "docs"}])
    );
    assert_eq!(
        policy.policy().mcp_server_decision("docs", None, None),
        McpServerDecision::Allowed
    );
}

#[tokio::test]
async fn default_tools_modifiers_apply_across_layers() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &paths.user_settings,
        &json!({"defaultTools": ["read", "bash"]}),
    );
    write_json(&project_path, &json!({"defaultTools": ["+edit", "-bash"]}));
    write_json(&local_path, &json!({"defaultTools": ["+grep"]}));

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    let resolved = manager.resolved();
    let expected = ["read", "edit", "grep"].map(str::to_string).to_vec();
    assert_eq!(manager.get_default_tools().as_ref(), Some(&expected));
    assert_eq!(
        resolved.origin("defaultTools"),
        Some(ConfigLayerSource::Local)
    );

    write_json(
        &paths.user_settings,
        &json!({"defaultTools": ["read", "bash", "bash"]}),
    );
    write_json(
        &local_path,
        &json!({"defaultTools": ["+grep", "-grep", "+grep", "+edit"]}),
    );
    manager.reload().await;
    assert_eq!(manager.get_default_tools(), Some(expected));

    write_json(&local_path, &json!({"defaultTools": ["write"]}));
    manager.reload().await;
    assert_eq!(manager.resolved().value()["defaultTools"], json!(["write"]));
    assert_eq!(manager.get_default_tools(), Some(vec!["write".to_string()]));
    let (layers, errors) = ConfigLayers::with_paths(&cwd, &paths);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        layers.resolve().unwrap().value()["defaultTools"],
        json!(["write"])
    );

    write_json(&paths.user_settings, &json!({"defaultTools": []}));
    write_json(
        &project_path,
        &json!({"defaultTools": ["+grep", "++extra"]}),
    );
    write_json(&local_path, &json!({"defaultTools": ["+edit"]}));
    manager.reload().await;
    assert_eq!(
        manager.get_default_tools(),
        Some(vec!["grep".into(), "+extra".into(), "edit".into()])
    );

    for (raw, expected) in [
        (json!([1]), vec![]),
        (json!(["write", 1]), vec!["write".to_string()]),
        (json!("write"), vec![]),
    ] {
        write_json(&local_path, &json!({"defaultTools": raw}));
        manager.reload().await;
        let resolved = manager.resolved();
        let settings = manager.get_settings();
        assert_eq!(resolved.value()["defaultTools"], raw);
        assert_eq!(settings.extra.get("defaultTools"), Some(&raw));
        assert_eq!(settings.raw("defaultTools"), Some(raw));
        assert_eq!(manager.get_default_tools(), Some(expected));
    }
    assert!(manager.drain_errors().is_empty());
}

#[test]
fn cli_flag_and_session_layers_override_files() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &paths.user_settings,
        &json!({"theme": "user", "defaultModel": "user-model", "defaultProvider": "user-provider"}),
    );
    write_json(
        &local_path,
        &json!({"theme": "local", "permissions": {"mode": "read-only"}}),
    );

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    let baseline = manager.resolved();
    let cli = |number: Value| json!({"theme": "cli", "permissions": {"mode": "accept-edits"}, "cliNumber": number});
    let session = |number: Value| json!({"theme": "session", "defaultModel": "session-model", "sessionNumber": [number]});
    manager.set_cli_overrides(cli(json!(1)));
    let cli_config = manager.resolved();
    assert_eq!(manager.get_theme().as_deref(), Some("cli"));
    assert_eq!(cli_config.origin("theme"), Some(ConfigLayerSource::CliFlag));
    assert_ne!(cli_config.fingerprint(), baseline.fingerprint());

    manager.push_session_layer(session(json!(1)));
    let both = manager.resolved();
    assert_eq!(manager.get_theme().as_deref(), Some("session"));
    assert_eq!(both.origin("theme"), Some(ConfigLayerSource::Session));
    assert_eq!(
        manager.get_default_model().as_deref(),
        Some("session-model")
    );
    assert_eq!(both.value()["permissions"]["mode"], "accept-edits");
    assert_ne!(both.fingerprint(), cli_config.fingerprint());
    for source in [
        ConfigLayerSource::Builtin,
        ConfigLayerSource::CliFlag,
        ConfigLayerSource::Session,
    ] {
        let entry = both
            .layer_fingerprints()
            .iter()
            .find(|entry| entry.source == source)
            .unwrap();
        assert!(entry.path.is_none(), "{entry:?}");
    }

    manager.set_cli_overrides(cli(json!(1.0)));
    manager.push_session_layer(session(json!(1.0)));
    let float_config = manager.resolved();
    assert_eq!(float_config.layer_fingerprints(), both.layer_fingerprints());
    assert_eq!(float_config.fingerprint(), both.fingerprint());

    manager.clear_cli_overrides();
    let session_only = manager.resolved();
    assert_eq!(session_only.value()["theme"], "session");
    assert_eq!(session_only.value()["permissions"]["mode"], "read-only");
    assert_eq!(
        session_only.origin("permissions.mode"),
        Some(ConfigLayerSource::Local)
    );
    assert_ne!(session_only.fingerprint(), both.fingerprint());
    manager.clear_session_layers();
    let cleared = manager.resolved();
    assert_eq!(cleared.value()["theme"], "local");
    assert_eq!(cleared.origin("theme"), Some(ConfigLayerSource::Local));
    assert_eq!(cleared.fingerprint(), baseline.fingerprint());
    assert_eq!(cleared.layer_fingerprints(), baseline.layer_fingerprints());

    manager.apply_overrides(
        serde_json::from_value(json!({
            "theme": "typed-cli",
            "defaultModel": "typed-model",
            "defaultProvider": "typed-provider",
        }))
        .unwrap(),
    );
    assert_eq!(manager.get_theme().as_deref(), Some("typed-cli"));
    assert_eq!(manager.get_default_model().as_deref(), Some("typed-model"));
    assert_eq!(
        manager.get_default_provider().as_deref(),
        Some("typed-provider")
    );
    let typed_cli = manager.resolved();
    for key in ["theme", "defaultModel", "defaultProvider"] {
        assert_eq!(typed_cli.origin(key), Some(ConfigLayerSource::CliFlag));
    }
    manager.apply_overrides(serde_json::from_value(json!({"theme": "replacement-cli"})).unwrap());
    assert_eq!(manager.get_theme().as_deref(), Some("replacement-cli"));
    assert_eq!(manager.get_default_model().as_deref(), Some("user-model"));
    assert_eq!(
        manager.get_default_provider().as_deref(),
        Some("user-provider")
    );
    manager.clear_cli_overrides();
    assert_eq!(manager.resolved().fingerprint(), baseline.fingerprint());
    assert!(manager.drain_errors().is_empty());
}

#[tokio::test]
async fn http_tls_settings_merge_by_field_and_preserve_explicit_null() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    let local_path = ConfigLayerSource::Local
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &paths.user_settings,
        &json!({"http": {"caFile": "user-ca.pem", "clientCert": "user-cert.pem", "clientKey": "user-key.pem"}}),
    );
    write_json(
        &project_path,
        &json!({"http": {"caFile": "project-ca.pem", "clientKey": "project-key.pem"}}),
    );
    write_json(&local_path, &json!({"http": {"caFile": null}}));

    let agent_dir = temp.path().join("agent");
    let manager = manager(&cwd, &agent_dir, &paths);
    let http = manager.get_http_settings();
    assert!(http.ca_file.is_none());
    assert_eq!(http.client_cert.as_deref(), Some("user-cert.pem"));
    assert_eq!(http.client_key.as_deref(), Some("project-key.pem"));
    assert_eq!(http.raw("caFile"), Some(Value::Null));

    let merged = manager.resolved();
    assert_eq!(merged.origin("http.caFile"), Some(ConfigLayerSource::Local));
    assert_eq!(
        merged.origin("http.clientCert"),
        Some(ConfigLayerSource::User)
    );
    assert_eq!(
        merged.origin("http.clientKey"),
        Some(ConfigLayerSource::Project)
    );

    write_json(&local_path, &json!({"http": {"clientKey": null}}));
    manager.reload().await;
    let http = manager.get_http_settings();
    assert_eq!(http.ca_file.as_deref(), Some("project-ca.pem"));
    assert!(http.client_key.is_none());
    assert_eq!(http.raw("clientKey"), Some(Value::Null));

    manager.set_project_trusted(false);
    let http = manager.get_http_settings();
    assert_eq!(http.ca_file.as_deref(), Some("user-ca.pem"));
    assert_eq!(http.client_key.as_deref(), Some("user-key.pem"));
}

#[test]
fn thinking_budgets_merge_by_tier_across_settings_layers() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    write_json(
        &paths.user_settings,
        &json!({"thinkingBudgets": {"high": 16384, "xhigh": 32000, "max": 48000}}),
    );
    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    manager.set_cli_overrides(json!({"thinkingBudgets": {"xhigh": 25000}}));
    manager.push_session_layer(json!({"thinkingBudgets": {"max": 0}}));

    let budgets = manager.get_thinking_budgets().unwrap();
    assert_eq!(budgets.high, Some(16_384.0));
    assert_eq!(budgets.xhigh, Some(25_000.0));
    assert_eq!(budgets.max, Some(0.0));
    assert!(budgets.extra.is_empty());

    let merged = manager.resolved();
    for (path, source) in [
        ("thinkingBudgets.high", ConfigLayerSource::User),
        ("thinkingBudgets.xhigh", ConfigLayerSource::CliFlag),
        ("thinkingBudgets.max", ConfigLayerSource::Session),
    ] {
        assert_eq!(merged.origin(path), Some(source));
    }
}

#[test]
fn credentials_store_follows_merged_settings_layers() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let paths = paths_in(temp.path());
    let project_path = ConfigLayerSource::Project
        .standard_path_with(&paths, &cwd)
        .unwrap();
    write_json(
        &paths.user_settings,
        &json!({"credentials": {"store": "keyring"}}),
    );
    write_json(&project_path, &json!({"credentials": {}}));

    let manager = manager(&cwd, &temp.path().join("agent"), &paths);
    assert_eq!(
        manager.get_credentials_store(),
        CredentialsStoreMode::Keyring
    );
    assert_eq!(
        manager.resolved().origin("credentials.store"),
        Some(ConfigLayerSource::User)
    );

    manager.set_cli_overrides(json!({"credentials": {"store": "ephemeral"}}));
    assert_eq!(
        manager.get_credentials_store(),
        CredentialsStoreMode::Ephemeral
    );
    assert_eq!(
        manager.resolved().origin("credentials.store"),
        Some(ConfigLayerSource::CliFlag)
    );
}
