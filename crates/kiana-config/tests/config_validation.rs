use std::collections::BTreeSet;
use std::path::Path;

use kiana_config::settings::deprecated::DEPRECATED_KEYS;
use kiana_config::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, ConfigPaths, LayerLoadError, LayerLoadMode,
    McpServerDecision,
};
use kiana_config::settings::migrations::migrate_settings;
use kiana_config::settings::schema::{Settings, SettingsInput, settings_schema_accepts};
use kiana_config::settings::strict::{
    FieldKind, FieldSchema, Severity, StrictDiagnostic, StrictDiagnosticKind, TextPosition,
    parse_strict_settings, strict_settings_schema,
};
use kiana_json::js_object::{stringify, stringify_pretty};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SOURCE: &str = "settings.json";

fn validate(text: &str) -> (Value, Vec<StrictDiagnostic>) {
    parse_strict_settings(Path::new(SOURCE), text, &strict_settings_schema()).expect("valid JSON")
}

fn strict_layer(source: ConfigLayerSource, path: &Path) -> ConfigLayer {
    ConfigLayer::load_file(source, path, LayerLoadMode::Strict)
        .expect("load settings")
        .expect("existing settings file")
}

fn write_settings(path: &Path, value: &Value) -> String {
    let text = stringify_pretty(value, 2);
    std::fs::write(path, &text).expect("write settings");
    text
}

#[test]
fn every_known_key_has_typed_schema() {
    // Document any future intentionally untyped settings here.
    const UNTYPED_KEYS: &[&str] = &[];

    assert_eq!(Settings::known_keys().len(), 100);
    assert_eq!(SettingsInput::known_keys().len(), 102);
    for (name, keys, field_schema) in [
        (
            "Settings",
            Settings::known_keys(),
            Settings::field_schema as fn(&str) -> Option<FieldSchema>,
        ),
        (
            "SettingsInput",
            SettingsInput::known_keys(),
            SettingsInput::field_schema,
        ),
    ] {
        for key in keys {
            let schema = field_schema(key).unwrap_or_else(|| panic!("missing {name}.{key}"));
            assert_eq!(
                schema.kind == FieldKind::Any,
                UNTYPED_KEYS.contains(key),
                "{name}.{key}"
            );
        }
        assert!(field_schema("zzzzz").is_none());
    }
}

#[test]
fn strict_schema_extra_keys_are_exactly_the_17_non_runtime_keys() {
    let schema = strict_settings_schema();
    assert_eq!(schema.kind, FieldKind::Object);
    assert!(!schema.allow_unknown);
    assert!(
        schema
            .fields
            .values()
            .all(|field| field.kind != FieldKind::Any)
    );

    let runtime_keys = Settings::known_keys()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let strict_keys = schema
        .fields
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert!(runtime_keys.is_subset(&strict_keys));
    assert_eq!(
        strict_keys
            .difference(&runtime_keys)
            .copied()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "settingsVersion",
            "queueMode",
            "websockets",
            "permissions",
            "hooks",
            "continuity",
            "cron",
            "allowManagedPermissionRulesOnly",
            "allow_managed_permission_rules_only",
            "allowManagedHooksOnly",
            "allow_managed_hooks_only",
            "disableBypassPermissionsMode",
            "disable_bypass_permissions_mode",
            "allowedMcpServers",
            "allowed_mcp_servers",
            "deniedMcpServers",
            "denied_mcp_servers",
        ])
    );
    for key in runtime_keys {
        assert_eq!(
            schema.fields.get(key).cloned(),
            Settings::field_schema(key),
            "{key}"
        );
    }
}

#[test]
fn boolean_validator_and_strict_agree_on_known_keys() {
    for (text, expected) in [
        (r#"{"theme":123}"#, false),
        (r#"{"transport":"carrier-pigeon"}"#, false),
        (r#"{"extensions":["plugin",7]}"#, false),
        (r#"{"modelThinkingLevels":{"provider/model":"bad"}}"#, false),
        (
            r#"{"compaction":{"modelOverrides":{"provider/model":{"reserveTokens":-1}}}}"#,
            false,
        ),
        (r#"{"retry":{"provider":{"timeoutMs":"5"}}}"#, false),
        (r#"{"packages":[{"autoload":true}]}"#, false),
        (r#"{"outputPad":2}"#, false),
        (r#"{"httpIdleTimeoutMs":-1}"#, false),
        (r#"{"http":[]}"#, false),
        (r#"{"http":{"clientCert":true}}"#, false),
        (
            r#"{"http":{"clientKey":null,"clientKeyPassphrase":"test"}}"#,
            true,
        ),
        (r#"{"http":null}"#, false),
        (r#"{"credentials":{}}"#, true),
        (r#"{"credentials":{"store":"file"}}"#, true),
        (r#"{"credentials":{"store":"keyring"}}"#, true),
        (r#"{"credentials":{"store":"auto"}}"#, true),
        (r#"{"credentials":{"store":"ephemeral"}}"#, true),
        (r#"{"credentials":{"store":"FILE"}}"#, false),
        (r#"{"credentials":{"store":null}}"#, false),
        (r#"{"credentials":false}"#, false),
        (r#"{"codemode":{"inlineBudget":-1}}"#, false),
        (r#"{"$schema":42}"#, false),
        (
            r#"{"theme":"dark","transport":"sse","skills":["./skills"]}"#,
            true,
        ),
        (r#"{"outputPad":1.0,"httpIdleTimeoutMs":"disabled"}"#, true),
    ] {
        let (value, diagnostics) = validate(text);
        assert_eq!(settings_schema_accepts(&value), expected, "{text}");
        assert_eq!(diagnostics.is_empty(), expected, "{text}: {diagnostics:?}");
        assert!(diagnostics.iter().all(|diagnostic| matches!(
            diagnostic.kind,
            StrictDiagnosticKind::InvalidType | StrictDiagnosticKind::InvalidValue
        )));
    }

    let (value, diagnostics) = validate(r#"{"theme":"dark","extensionSetting":true}"#);
    assert!(settings_schema_accepts(&value));
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "unknown-field");
    assert_eq!(diagnostics[0].key_path, "extensionSetting");

    let (value, diagnostics) = validate(r#"{"http":{"caFile":"ca.pem","caPath":"ca.pem"}}"#);
    assert!(settings_schema_accepts(&value));
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].kind, StrictDiagnosticKind::UnknownField);
    assert_eq!(diagnostics[0].key_path, "http.caPath");

    let (value, diagnostics) = validate(r#"{"credentials":{"store":"auto","backend":"fake"}}"#);
    assert!(settings_schema_accepts(&value));
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].kind, StrictDiagnosticKind::UnknownField);
    assert_eq!(diagnostics[0].key_path, "credentials.backend");
}

#[test]
fn deprecated_migration_keys_warn_before_migration() {
    let (mut value, diagnostics) = validate(
        r#"{"queueMode":"all","websockets":true,"retry":{"maxDelayMs":1000},"shellPath":"/bin/zsh"}"#,
    );
    assert_eq!(diagnostics.len(), 4);
    for (diagnostic, (path, replacement)) in diagnostics.iter().zip([
        ("queueMode", "steeringMode"),
        ("websockets", "transport"),
        ("retry.maxDelayMs", "retry.provider.maxRetryDelayMs"),
        ("shellPath", "shell.path"),
    ]) {
        assert_eq!(diagnostic.kind, StrictDiagnosticKind::DeprecatedKey);
        assert_eq!(diagnostic.code, "deprecated-key");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.key_path, path);
        assert_eq!(diagnostic.suggestion.as_deref(), Some(replacement));
    }
    assert!(diagnostics[1].message.contains("`true` to `websocket`"));
    assert!(diagnostics[1].message.contains("`false` to `sse`"));
    let (_, schema_diagnostics) = validate(r#"{"$schema":"./settings.schema.json"}"#);
    assert!(schema_diagnostics.is_empty(), "{schema_diagnostics:?}");

    migrate_settings(&mut value).expect("migrate settings");
    assert_eq!(value["steeringMode"], "all");
    assert_eq!(value["transport"], "websocket");
    assert_eq!(value["retry"]["provider"]["maxRetryDelayMs"], 1000);
    let (_, diagnostics) = validate(&stringify(&value));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn current_keys_are_not_reported_deprecated() {
    for &key in SettingsInput::known_keys() {
        if DEPRECATED_KEYS.iter().any(|entry| entry.path == key) {
            continue;
        }
        let (_, diagnostics) = validate(&stringify(&json!({ (key): null })));
        assert!(
            diagnostics.iter().all(|d| d.code != "deprecated-key"),
            "{key}: {diagnostics:?}"
        );
    }

    let (_, diagnostics) = validate(r#"{"skills":["./skills"]}"#);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (_, diagnostics) = validate(r#"{"skills":true}"#);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "invalid-type");
}

#[test]
fn deprecated_keys_are_not_also_unknown() {
    let (_, diagnostics) = validate(
        r#"{
  "queueMode": 7,
  "websockets": "true",
  "retry": { "maxDelayMs": false }
}"#,
    );
    assert_eq!(diagnostics.len(), 6);
    let (diagnostic_pairs, _) = diagnostics.as_chunks::<2>();
    let expected_positions = [
        ("queueMode", 2, 3, 16),
        ("websockets", 3, 3, 17),
        ("retry.maxDelayMs", 4, 14, 28),
    ];
    for ([deprecated, invalid_type], (key, line, key_column, value_column)) in
        diagnostic_pairs.iter().zip(expected_positions)
    {
        // A malformed deprecated value still receives its type diagnostic.
        assert_eq!(deprecated.code, "deprecated-key");
        assert_eq!(invalid_type.code, "invalid-type");
        for (diagnostic, column) in [(deprecated, key_column), (invalid_type, value_column)] {
            assert_eq!(diagnostic.key_path, key);
            assert_eq!(diagnostic.severity, Severity::Warning);
            assert_eq!((diagnostic.line, diagnostic.column), (line, column));
        }
    }

    let (_, diagnostics) = validate(r#"{"retry.maxDelayMs":1000}"#);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "unknown-field");
    assert_eq!(diagnostics[0].key_path, r"retry\.maxDelayMs");
}

#[test]
fn skills_object_form_is_deprecated() {
    let (mut value, diagnostics) =
        validate(r#"{"skills":{"enableSkillCommands":false,"customDirectories":["./skills"]}}"#);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.code, "deprecated-key");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.key_path, "skills");
    assert_eq!(diagnostic.suggestion.as_deref(), Some("skills"));
    assert!(diagnostic.message.contains("enableSkillCommands"));
    assert!(diagnostic.message.contains("customDirectories"));

    migrate_settings(&mut value).expect("migrate skills");
    assert_eq!(
        value,
        json!({"skills":["./skills"],"enableSkillCommands":false})
    );
    let (_, diagnostics) = validate(&stringify(&value));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn deprecated_keys_warn_when_replacements_already_exist() {
    let (mut value, diagnostics) = validate(
        r#"{"queueMode":"all","steeringMode":"one-at-a-time","websockets":true,"transport":"sse","retry":{"maxDelayMs":1000,"provider":{"maxRetryDelayMs":2000}}}"#,
    );
    assert_eq!(diagnostics.len(), 3);
    for (diagnostic, (key, replacement)) in diagnostics.iter().zip([
        ("queueMode", "steeringMode"),
        ("websockets", "transport"),
        ("retry.maxDelayMs", "retry.provider.maxRetryDelayMs"),
    ]) {
        assert_eq!(diagnostic.code, "deprecated-key");
        assert_eq!(diagnostic.key_path, key);
        assert!(diagnostic.message.contains(replacement));
    }
    for diagnostic in &diagnostics[..2] {
        assert!(diagnostic.message.contains("retains"));
        assert!(diagnostic.message.contains("takes precedence"));
    }
    assert!(diagnostics[2].message.contains("always removes"));

    migrate_settings(&mut value).expect("migrate with replacements already present");
    assert_eq!(value["steeringMode"], "one-at-a-time");
    assert_eq!(value["queueMode"], "all");
    assert_eq!(value["transport"], "sse");
    assert_eq!(value["websockets"], true);
    assert_eq!(value["retry"]["provider"]["maxRetryDelayMs"], 2000);
    assert!(value["retry"].get("maxDelayMs").is_none());
}

#[test]
fn deprecated_key_never_rejects_policy_layer() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(&path, &json!({"queueMode":"all","theme":"dark"}));

    for source in ConfigLayerSource::ALL {
        let layer = strict_layer(source, &path);
        assert_eq!(layer.diagnostics.len(), 1);
        assert_eq!(layer.diagnostics[0].code, "deprecated-key");
        assert_eq!(layer.diagnostics[0].severity, Severity::Warning);
        let merged = ConfigLayers::new()
            .with_layer(layer)
            .resolve()
            .expect("resolve settings containing a deprecated key");
        assert!(merged.layer_fingerprints()[0].applied);
        assert_eq!(merged.origin("theme"), Some(source));
        assert_eq!(merged.value()["theme"], "dark");
        assert_eq!(merged.diagnostics().len(), 1);
        assert_eq!(merged.diagnostics()[0].code, "deprecated-key");
        assert_eq!(merged.diagnostics()[0].severity, Severity::Warning);
    }
}

#[test]
fn legacy_settings_file_has_no_error_diagnostics() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/legacy_dirty_settings.json");
    let text = std::fs::read_to_string(&path).expect("read legacy fixture");
    assert!(text.starts_with('\u{feff}'));
    // parse_strict_settings strips the BOM before indexing the first line's columns.
    let (value, diagnostics) = parse_strict_settings(&path, &text, &strict_settings_schema())
        .expect("parse legacy config with BOM");
    assert_eq!(value.get("env"), Some(&Value::Null));
    assert_eq!(value.get("profiles"), Some(&Value::Null));
    assert_eq!(diagnostics.len(), 4);
    for (diagnostic, (key, code)) in diagnostics.iter().zip([
        ("queueMode", "deprecated-key"),
        ("websockets", "deprecated-key"),
        ("retry.maxDelayMs", "deprecated-key"),
        ("extensionSetting", "unknown-field"),
    ]) {
        assert_eq!(diagnostic.key_path, key);
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.severity, Severity::Warning);
    }
    assert_eq!(
        diagnostics[0].range.unwrap().start,
        TextPosition { line: 1, column: 2 }
    );

    for source in [ConfigLayerSource::Project, ConfigLayerSource::Managed] {
        let layer = strict_layer(source, &path);
        assert_eq!(layer.value, value);
        let mut expected = diagnostics.clone();
        if source == ConfigLayerSource::Managed {
            // Applying policy layers keeps AC05's stricter handling of unrecognized settings.
            expected[3].severity = Severity::Error;
        }
        assert_eq!(layer.diagnostics, expected, "{source:?}");
    }

    let lenient = ConfigLayer::load_file(ConfigLayerSource::Project, &path, LayerLoadMode::Lenient)
        .expect("load raw legacy config with BOM")
        .expect("existing settings file");
    assert_eq!(lenient.value, value);
}

#[test]
fn array_root_yields_single_type_warning() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/legacy_array_root.json");
    let text = std::fs::read_to_string(&path).expect("read array-root fixture");
    let (value, diagnostics) = parse_strict_settings(&path, &text, &strict_settings_schema())
        .expect("parse array-root settings");
    assert!(value.is_array());
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.code, "invalid-type");
    assert_eq!(diagnostic.key_path, "");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!((diagnostic.line, diagnostic.column), (1, 1));

    let layer = strict_layer(ConfigLayerSource::Project, &path);
    assert_eq!(layer.value, json!({}));
    assert_eq!(layer.diagnostics, diagnostics);
}

#[test]
fn unknown_key_suggests_nearest_known_key() {
    for spelling in ["theem", "THEME", "thexx"] {
        let (_, diagnostics) = validate(&format!(r#"{{"{spelling}":"dark"}}"#));
        let [diagnostic] = diagnostics.as_slice() else {
            panic!("expected one diagnostic, got {diagnostics:?}");
        };
        assert_eq!(diagnostic.code, "unknown-field");
        assert_eq!(diagnostic.code, diagnostic.kind.as_str());
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.key_path, spelling);
        assert_eq!(diagnostic.suggestion.as_deref(), Some("theme"));
    }
}

#[test]
fn unknown_key_in_closed_object_reports_nested_path() {
    let (_, diagnostics) = validate(r#"{"permissions":{"alloww":[],"AEY":[]}}"#);
    assert_eq!(diagnostics.len(), 2);
    // AEY is equally close to ask and deny. The original candidate bytes break the tie.
    for (key, suggestion) in [("alloww", "allow"), ("AEY", "ask")] {
        let path = format!("permissions.{key}");
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.key_path == path)
            .unwrap();
        assert_eq!(diagnostic.code, "unknown-field");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.suggestion.as_deref(), Some(suggestion));
    }
}

#[test]
fn unknown_key_without_close_match_has_no_suggestion() {
    let (_, diagnostics) = validate(r#"{"zzzzz":1}"#);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "unknown-field");
    assert_eq!(diagnostics[0].key_path, "zzzzz");
    assert_eq!(diagnostics[0].severity, Severity::Warning);
    assert!(diagnostics[0].suggestion.is_none());
}

#[test]
fn type_error_points_to_value_span() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join(SOURCE);
    let text = write_settings(&path, &json!({"theme":123}));
    assert_eq!(text, "{\n  \"theme\": 123\n}");

    let project = strict_layer(ConfigLayerSource::Project, &path);
    let [diagnostic] = project.diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {:?}", project.diagnostics);
    };
    assert_eq!(diagnostic.file, path);
    assert_eq!(diagnostic.code, "invalid-type");
    assert_eq!(diagnostic.key_path, "theme");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.message, "expected String, but received number");
    assert_eq!(
        diagnostic.doc_link.as_deref(),
        Some("docs/wiki/user/settings.md")
    );
    assert!(diagnostic.suggestion.is_some());
    assert_eq!((diagnostic.line, diagnostic.column), (2, 12));
    assert_eq!(
        diagnostic.range.unwrap().start,
        TextPosition {
            line: 2,
            column: 12
        }
    );
    assert_eq!(
        diagnostic.to_string(),
        format!(
            "{}:2:12: expected String, but received number (at theme)",
            path.display()
        )
    );
    assert!(
        diagnostic
            .format_with_source(&text)
            .contains("2 |   \"theme\": 123\n  |            ^")
    );
}

#[test]
fn policy_type_error_uses_key_span_for_unknown_but_value_span_for_type() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(&path, &json!({"theem":"dark","theme":123}));
    let managed = strict_layer(ConfigLayerSource::Managed, &path);
    assert_eq!(managed.diagnostics.len(), 2);
    for (code, key, line, column) in [
        ("unknown-field", "theem", 2, 3),
        ("invalid-type", "theme", 3, 12),
    ] {
        let diagnostic = managed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .unwrap();
        assert_eq!(diagnostic.file, path);
        assert_eq!(diagnostic.key_path, key);
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!((diagnostic.line, diagnostic.column), (line, column));
        assert_eq!(
            diagnostic.range.unwrap().start,
            TextPosition { line, column }
        );
    }
}

#[test]
fn invalid_enum_lists_allowed_values() {
    let permission_modes =
        r#"expected one of "read-only", "workspace", "default", "accept-edits", "bypass""#;
    let (_, diagnostics) = validate(
        r#"{"transport":"carrier-pigeon","permissions":{"mode":"yolo","defaultMode":"yolo"}}"#,
    );
    assert_eq!(diagnostics.len(), 3);
    for (key, expected) in [
        (
            "transport",
            r#"expected one of "auto", "sse", "websocket", "websocket-cached""#,
        ),
        ("permissions.mode", permission_modes),
        ("permissions.defaultMode", permission_modes),
    ] {
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.key_path == key)
            .unwrap();
        assert_eq!(diagnostic.code, "invalid-value");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.suggestion.as_deref(), Some(expected));
        if key.starts_with("permissions.") {
            assert_eq!(
                diagnostic.doc_link.as_deref(),
                Some("docs/wiki/user/permissions.md")
            );
        }
    }
}

#[test]
fn permission_mode_aliases_are_accepted() {
    for spelling in [
        "read-only",
        "readonly",
        "plan",
        "ro",
        "workspace",
        "default",
        "ask",
        "accept-edits",
        "acceptEdits",
        "accept",
        "workspace-write",
        "bypass",
        "bypass-permissions",
        "bypassPermissions",
        "danger-full-access",
        "danger",
        "full-access",
        " PLAN ",
    ] {
        let text =
            format!(r#"{{"permissions":{{"mode":"{spelling}","defaultMode":"{spelling}"}}}}"#);
        let (_, diagnostics) = validate(&text);
        assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
    }
}

#[test]
fn policy_layer_errors_reject_layer_but_user_layer_warns() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let paths = ConfigPaths {
        system_dir: temp.path().join("system"),
        managed_settings: temp.path().join("managed-settings.json"),
        enterprise_settings: temp.path().join("enterprise-settings.json"),
        user_settings: temp.path().join("user-settings.json"),
    };
    let path = ConfigLayerSource::Project
        .standard_path_with(&paths, temp.path())
        .unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).expect("project config directory");
    write_settings(
        &path,
        &json!({"theme":"dark","defaultModel":7,"customKey":true}),
    );

    let (project_layers, errors) = ConfigLayers::with_paths(temp.path(), &paths);
    assert!(errors.is_empty(), "{errors:?}");
    let project = project_layers.resolve().expect("resolve project");
    assert_eq!(project.diagnostics().len(), 2);
    assert_eq!(project.value()["theme"], "dark");
    assert_eq!(project.origin("theme"), Some(ConfigLayerSource::Project));

    let managed = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Builtin,
            json!({"theme":"light"}),
        ))
        .with_layer(strict_layer(ConfigLayerSource::Managed, &path))
        .resolve()
        .expect("resolve managed");
    assert_eq!(managed.value(), &json!({"theme":"light"}));
    assert_eq!(managed.origin("theme"), Some(ConfigLayerSource::Builtin));
    assert_eq!(managed.diagnostics().len(), 3);

    for (code, key) in [
        ("invalid-type", "defaultModel"),
        ("unknown-field", "customKey"),
    ] {
        let warning = project
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .unwrap();
        assert_eq!(warning.key_path, key);
        assert_eq!(warning.severity, Severity::Warning);
        let error = managed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code == code)
            .unwrap();
        assert_eq!(error.key_path, key);
        assert_eq!(error.severity, Severity::Error);
        assert_eq!(error.message, warning.message);
        assert_eq!(error.range, warning.range);
    }
    let rejection = managed
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.code == "layer-rejected")
        .unwrap();
    assert_eq!(rejection.key_path, "");
    assert_eq!(rejection.file, path);
    assert_eq!(rejection.severity, Severity::Error);
    assert!(rejection.message.contains("managed") && rejection.message.contains('2'));
}

#[test]
fn rejected_policy_layer_is_marked_in_layer_fingerprints() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(&path, &json!({"transport":"carrier-pigeon"}));
    let rejected = strict_layer(ConfigLayerSource::Managed, &path);
    let rejected_fingerprint = rejected.fingerprint();
    let builtin = ConfigLayer::new(ConfigLayerSource::Builtin, json!({"transport":"auto"}));
    let merged = ConfigLayers::new()
        .with_layer(rejected)
        .with_layer(builtin)
        .resolve()
        .expect("resolve settings");
    let [applied, rejected] = merged.layer_fingerprints() else {
        panic!("expected two fingerprint entries");
    };
    assert_eq!(applied.source, ConfigLayerSource::Builtin);
    assert!(applied.applied);
    assert_eq!(rejected.source, ConfigLayerSource::Managed);
    assert_eq!(rejected.path.as_deref(), Some(path.as_path()));
    assert!(!rejected.applied);
    assert_eq!(rejected.fingerprint, rejected_fingerprint);
    for fingerprint in [
        applied.fingerprint.as_str(),
        rejected.fingerprint.as_str(),
        merged.fingerprint(),
    ] {
        let hash = fingerprint.strip_prefix("sha256:").expect("sha256 prefix");
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}

#[test]
fn rejected_managed_layer_keeps_permission_deny_fail_closed() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(
        &path,
        &json!({"permissions":{"deny":["Bash(rm:*)"]},"unknownKey":true}),
    );
    let merged = ConfigLayers::new()
        .with_layer(strict_layer(ConfigLayerSource::Managed, &path))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({"permissions":{"mode":"off"}}),
        ))
        .resolve()
        .expect("resolve managed restrictions");

    assert!(!merged.layer_fingerprints()[0].applied);
    assert!(merged.value().get("unknownKey").is_none());
    assert_eq!(
        merged.value()["permissions"]["deny"],
        json!(["Bash(rm:*)", "command:rm"])
    );
    assert_eq!(merged.value()["permissions"]["mode"], "default");
}

#[test]
fn rejected_managed_layer_preserves_restrictions_without_grants() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(
        &path,
        &json!({
            "unknownKey": true,
            "allowManagedPermissionRulesOnly": true,
            "allow_managed_hooks_only": true,
            "permissions": {
                "disable_bypass_permissions_mode": "disable",
                "ask": ["Bash(curl:*)"],
                "allow": ["Bash(npm:*)"],
                "allowed_mcp_servers": ["docs", "blocked"],
            },
            "deniedMcpServers": ["blocked"],
            "hooks": {"PostToolUse": []},
        }),
    );
    let merged = ConfigLayers::new()
        .with_layer(strict_layer(ConfigLayerSource::Managed, &path))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({
                "permissions": {"allow": ["Bash(git:*)"]},
                "hooks": {"PreToolUse": []},
            }),
        ))
        .resolve()
        .expect("resolve managed restrictions");

    let policy = merged.policy();
    assert!(!merged.layer_fingerprints()[0].applied);
    assert!(policy.allow_managed_permission_rules_only);
    assert!(policy.allow_managed_hooks_only);
    assert!(policy.disable_bypass_permissions_mode);
    assert_eq!(policy.denied_mcp_servers.len(), 1);
    assert_eq!(
        policy.mcp_server_decision("docs", None, None),
        McpServerDecision::Allowed
    );
    for server in ["blocked", "unlisted"] {
        assert_eq!(
            policy.mcp_server_decision(server, None, None),
            McpServerDecision::Denied
        );
    }
    assert_eq!(
        merged.value()["permissions"]["ask"],
        json!(["Bash(curl:*)", "command:curl"])
    );
    assert!(merged.value()["permissions"].get("allow").is_none());
    assert!(merged.value().get("hooks").is_none());
}

#[test]
fn rejected_mcp_allowlist_can_only_narrow_an_applied_allowlist() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    write_settings(
        &path,
        &json!({"allowed_mcp_servers":["shared","rejected-only"],"unknownKey":true}),
    );
    let merged = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::System,
            json!({"allowedMcpServers":["shared","system-only"]}),
        ))
        .with_layer(strict_layer(ConfigLayerSource::Managed, &path))
        .resolve()
        .expect("resolve MCP restrictions");

    assert!(merged.layer_fingerprints()[0].applied);
    assert!(!merged.layer_fingerprints()[1].applied);
    assert_eq!(merged.value()["allowed_mcp_servers"], json!(["shared"]));
    for (server, expected) in [
        ("shared", McpServerDecision::Allowed),
        ("rejected-only", McpServerDecision::Denied),
        ("system-only", McpServerDecision::Denied),
    ] {
        assert_eq!(
            merged.policy().mcp_server_decision(server, None, None),
            expected
        );
    }
}

#[test]
fn policy_parse_error_is_not_a_layer_rejection() {
    let temp = tempfile::tempdir().expect("temp config directory");
    let path = temp.path().join("managed-settings.json");
    std::fs::write(&path, "{\n  \"theme\": }\n").expect("write malformed fixture");
    let error = ConfigLayer::load_file(ConfigLayerSource::Managed, &path, LayerLoadMode::Strict)
        .expect_err("syntax error must prevent loading");
    let LayerLoadError::Parse(diagnostic) = error else {
        panic!("expected parse error, got {error:?}");
    };
    assert_eq!(diagnostic.code, "parse-error");
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.key_path, "");
    assert_eq!(diagnostic.file, path);
    assert_eq!(diagnostic.line, 2);
}

#[test]
fn validation_fingerprint_includes_empty_settings_but_excludes_invalid_json() {
    let temp = tempfile::tempdir().expect("创建临时配置目录");
    let paths = ConfigPaths {
        system_dir: temp.path().join("system"),
        managed_settings: temp.path().join("managed-settings.json"),
        enterprise_settings: temp.path().join("enterprise-settings.json"),
        user_settings: temp.path().join("user-settings.json"),
    };
    let source = ConfigLayerSource::User;
    let load = || ConfigLayers::load_for_validation(temp.path(), &paths, |layer| layer == source);
    let fingerprint = |aggregate: Sha256| {
        let digest: String = aggregate
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("sha256:{digest}")
    };

    std::fs::write(&paths.user_settings, "").expect("写入空设置文件");
    let (layers, errors, actual) = load();
    assert!(errors.is_empty(), "{errors:?}");
    let [layer] = layers.layers() else {
        panic!("应加载一个用户设置层，实际为 {:?}", layers.layers());
    };
    assert_eq!(layer.source, source);
    assert_eq!(layer.value, json!({}));
    assert!(layer.diagnostics.is_empty(), "{:?}", layer.diagnostics);

    let mut expected = Sha256::new();
    expected.update(source.as_str().as_bytes());
    expected.update([0u8]);
    expected.update(Sha256::digest(b"{}"));
    assert_eq!(actual, fingerprint(expected));

    std::fs::write(&paths.user_settings, "{\"theme\": }").expect("写入语法错误的设置文件");
    let (layers, errors, actual) = load();
    let [LayerLoadError::Parse(diagnostic)] = errors.as_slice() else {
        panic!("应返回一个解析错误，实际为 {errors:?}");
    };
    assert_eq!(diagnostic.code, "parse-error");
    assert_eq!(diagnostic.file, paths.user_settings);
    assert!(layers.layers().is_empty());
    assert_eq!(actual, fingerprint(Sha256::new()));
}
