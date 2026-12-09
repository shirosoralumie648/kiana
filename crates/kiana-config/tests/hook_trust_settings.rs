use std::fs;
use std::path::Path;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::strict::{
    FieldSchema, Severity, StrictDiagnosticKind, parse_strict_settings,
};
use kiana_config::settings::{
    ConfigPaths, FingerprintExpectation, SettingsError, SettingsManager,
    SettingsManagerCreateOptions, SettingsScope,
};
use serde_json::{Value, json};

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn manager(root: &Path, user: Value, project: Value, local: Value) -> SettingsManager {
    let cwd = root.join("project");
    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    for (path, value) in [
        (root.join("settings.json"), user),
        (cwd.join(".kiana/settings.json"), project),
        (cwd.join(".kiana/settings.local.json"), local),
    ] {
        fs::write(path, kiana_json::stringify(&value)).unwrap();
    }
    load_manager(root)
}

fn load_manager(root: &Path) -> SettingsManager {
    let cwd = root.join("project");
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: root.join("settings.json"),
    };
    SettingsManager::create_with_config_paths(
        cwd.to_str().unwrap(),
        root.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    )
}

#[test]
fn legacy_settings_load_clean() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let input = json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [
                    { "type": "command", "command": "echo hi", "timeout": 30, "async": true },
                    { "type": "http", "url": "https://example.test/hook" },
                ],
            }],
        },
    });
    std::fs::write(&path, kiana_json::stringify_pretty(&input, 2)).unwrap();

    let layer = ConfigLayer::load_file(ConfigLayerSource::Project, &path, LayerLoadMode::Strict)
        .unwrap()
        .unwrap();
    assert!(layer.diagnostics.is_empty(), "{:?}", layer.diagnostics);
    assert_eq!(
        kiana_json::stringify(&layer.value["hooks"]),
        kiana_json::stringify(&input["hooks"])
    );

    let settings = manager(directory.path(), input, json!({}), json!({}));
    assert!(settings.drain_errors().is_empty());
    assert!(settings.resolved().diagnostics().is_empty());
    assert!(
        !settings
            .get_settings()
            .hooks_require_approval
            .unwrap_or(false)
    );
    assert!(settings.get_settings().hook_trust.is_none());
}

#[test]
fn disable_all_hooks_tracks_policy_and_non_policy_origins() {
    use ConfigLayerSource::{Enterprise, Local, Managed, Project, System, User};

    for (entries, expected) in [
        (vec![(User, true)], (User, true)),
        (vec![(User, false), (Project, true)], (Project, true)),
        (vec![(Project, true), (Local, false)], (Local, false)),
        (vec![(Managed, false), (Local, true)], (Local, true)),
        (
            vec![(System, true), (Managed, false), (Local, false)],
            (System, true),
        ),
        (vec![(Managed, true), (Local, false)], (Managed, true)),
        (vec![(Enterprise, true), (User, false)], (Enterprise, true)),
    ] {
        let mut layers = ConfigLayers::new();
        for (source, disabled) in entries {
            layers.push(ConfigLayer::new(
                source,
                json!({"disableAllHooks": disabled}),
            ));
        }
        let resolved = layers.resolve().unwrap();
        assert_eq!(resolved.origin("disableAllHooks"), Some(expected.0));
        assert_eq!(resolved.value()["disableAllHooks"], expected.1);
    }
}

#[test]
fn project_and_local_layer_hook_trust_are_ignored_with_warning() {
    let root = tempfile::tempdir().unwrap();
    let settings = manager(
        root.path(),
        json!({"hookTrust": [HASH_A]}),
        json!({"hookTrust": null}),
        json!({"hookTrust": [HASH_B]}),
    );
    let resolved = settings.resolved();
    assert_eq!(resolved.value()["hookTrust"], json!([HASH_A]));
    assert_eq!(resolved.origin("hookTrust"), Some(ConfigLayerSource::User));
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    for (diagnostic, source) in diagnostics.iter().zip(["project", "local"]) {
        assert_eq!(diagnostic.code, "hook_trust_in_project_layer_ignored");
        assert_eq!(diagnostic.key_path, "hookTrust");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert!(diagnostic.message.contains(source));
        assert!(diagnostic.file.starts_with(root.path()));
    }
}

#[test]
fn invalid_hook_trust_type_is_diagnostic() {
    for invalid in [Value::Null, json!({}), json!(HASH_A)] {
        let root = tempfile::tempdir().unwrap();
        let settings = manager(
            root.path(),
            json!({"hookTrust": invalid}),
            json!({}),
            json!({}),
        );
        let resolved = settings.resolved();
        assert!(resolved.value().get("hookTrust").is_none());
        let [diagnostic] = resolved.diagnostics() else {
            panic!("expected one diagnostic, got {:?}", resolved.diagnostics());
        };
        assert_eq!(diagnostic.code, "hook_trust_invalid");
        assert_eq!(diagnostic.key_path, "hookTrust");
        assert!(diagnostic.message.contains("user layer"));
    }
}

#[test]
fn hook_trust_is_sorted_array_in_user_settings() {
    let root = tempfile::tempdir().unwrap();
    let settings = manager(root.path(), json!({}), json!({}), json!({}));
    assert!(
        settings
            .set_value(
                SettingsScope::Global,
                "hookTrust",
                json!([HASH_B, HASH_A, HASH_A]),
                &FingerprintExpectation::Any,
            )
            .unwrap()
            .modified
    );
    let file = fs::read(root.path().join("settings.json")).unwrap();
    let expected = include_bytes!("fixtures/hook_trust_user_settings.json");
    assert_eq!(expected.last(), Some(&b'}'));
    assert_eq!(file, expected);
    assert_eq!(
        settings.get_settings().hook_trust,
        Some(vec![HASH_A.into(), HASH_B.into()])
    );
    assert!(
        !settings
            .set_value(
                SettingsScope::Global,
                "hookTrust",
                json!([HASH_B, HASH_A]),
                &FingerprintExpectation::Any,
            )
            .unwrap()
            .modified
    );
}

#[test]
fn stale_temp_file_is_ignored() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let stale = root.path().join("settings.json.tmp-killed");
    fs::write(
        &path,
        kiana_json::stringify(&json!({"hookTrust": [HASH_A]})),
    )
    .unwrap();
    let partial = br#"{"hookTrust":["#;
    fs::write(&stale, partial).unwrap();

    let settings = load_manager(root.path());
    assert!(settings.drain_errors().is_empty());
    assert!(settings.resolved().diagnostics().is_empty());
    assert_eq!(settings.resolved().value()["hookTrust"], json!([HASH_A]));
    assert_eq!(fs::read(&stale).unwrap(), partial);

    settings.set_theme("dark".to_owned());
    assert!(settings.drain_errors().is_empty());
    let updated = kiana_json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(updated["theme"], "dark");
    assert_eq!(updated["hookTrust"], json!([HASH_A]));
    assert_eq!(fs::read(&stale).unwrap(), partial);
    let mut files: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [path, root.path().join("settings.json.lockfile"), stale]
    );
}

#[test]
fn invalid_settings_json_is_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let last_line = format!("  \"hookTrust\": [\"{HASH_A}\"]");
    let partial = format!("{{\r\n{last_line}");
    fs::write(&path, &partial).unwrap();

    let settings = load_manager(root.path());
    let errors: Vec<SettingsError> = settings.drain_errors();
    let [error] = errors.as_slice() else {
        panic!("expected one settings load error, got {errors:?}");
    };
    assert_eq!(&settings.check_user_settings_loaded().unwrap_err(), error);
    assert_eq!(error.scope, SettingsScope::Global);
    assert_eq!(error.path.as_deref(), path.to_str());
    assert!(error.to_string().contains(path.to_str().unwrap()));
    let column = last_line.len() + 1;
    assert!(
        error
            .message()
            .contains(&format!("(line 2 column {column})"))
    );
    assert!(settings.resolved().value().get("hookTrust").is_none());
    assert!(
        settings
            .set_value(
                SettingsScope::Global,
                "theme",
                json!("dark"),
                &FingerprintExpectation::Any,
            )
            .is_err()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), partial);
}

#[test]
fn successful_write_leaves_no_temp_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    fs::write(
        &path,
        kiana_json::stringify(&json!({"hookTrust": [HASH_A]})),
    )
    .unwrap();
    let settings = load_manager(root.path());
    assert!(
        settings
            .set_value(
                SettingsScope::Global,
                "hookTrust",
                json!([HASH_B]),
                &FingerprintExpectation::Any,
            )
            .unwrap()
            .modified
    );

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        kiana_json::stringify_pretty(&json!({"settingsVersion": 1, "hookTrust": [HASH_B]}), 2)
    );
    let mut files: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    assert_eq!(files, [path, root.path().join("settings.json.lockfile")]);
}

#[test]
fn unknown_future_keys_survive_write() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let future = r#"{ "schema":2.0, "note":"\u0076", "keys" : [3,2,1] }"#;
    let legacy = format!(r#"["{HASH_A}", {{ "newField" : ["\u0061", 1.00] }}]"#);
    let input = format!(
        r#"{{"settingsVersion":1,"hookTrustV2":{future},"hookTrust":{legacy},"theme":"light"}}"#
    );
    fs::write(&path, &input).unwrap();

    let settings = load_manager(root.path());
    assert_eq!(settings.resolved().value()["hookTrust"], json!([HASH_A]));
    settings.set_theme("dark".to_owned());
    assert!(settings.drain_errors().is_empty());
    assert_eq!(
        kiana_json::parse(&fs::read_to_string(&path).unwrap()).unwrap()["theme"],
        "dark"
    );
    let check_preserved_values = |written: &str| {
        for (key, raw) in [("hookTrustV2", future), ("hookTrust", &legacy)] {
            assert!(written.contains(&format!(r#""{key}": {raw}"#)), "{written}");
        }
    };
    check_preserved_values(&fs::read_to_string(&path).unwrap());
    assert!(
        settings
            .set_value(
                SettingsScope::Global,
                "theme",
                json!("light"),
                &FingerprintExpectation::Any,
            )
            .unwrap()
            .modified
    );
    let written = fs::read_to_string(&path).unwrap();
    check_preserved_values(&written);

    // 模拟只认识旧设置键的严格校验器。
    let old_schema = FieldSchema::object([
        ("settingsVersion", FieldSchema::number()),
        ("theme", FieldSchema::string()),
    ]);
    let (value, diagnostics) = parse_strict_settings(&path, &written, &old_schema).unwrap();
    assert_eq!(value["theme"], "light");
    assert!(kiana_json::deep_equal(
        &value["hookTrust"],
        &kiana_json::parse(&legacy).unwrap()
    ));
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic.key_path == "hookTrust"
            && diagnostic.kind == StrictDiagnosticKind::UnknownField
            && diagnostic.severity == Severity::Warning
    }));
}

#[test]
fn invalid_hash_entries_are_ignored_but_valid_ones_apply() {
    let root = tempfile::tempdir().unwrap();
    let settings = manager(
        root.path(),
        json!({"hookTrust": [
            HASH_B,
            true,
            HASH_A.to_ascii_uppercase(),
            HASH_B,
            HASH_A,
            &HASH_A[..63],
            "g".repeat(64),
        ]}),
        json!({}),
        json!({}),
    );
    let resolved = settings.resolved();
    assert_eq!(resolved.value()["hookTrust"], json!([HASH_A, HASH_B]));
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 4, "{diagnostics:?}");
    for (diagnostic, key) in
        diagnostics
            .iter()
            .zip(["hookTrust.1", "hookTrust.2", "hookTrust.5", "hookTrust.6"])
    {
        assert_eq!(diagnostic.code, "hook_trust_invalid");
        assert_eq!(diagnostic.key_path, key);
        assert!(diagnostic.message.contains("user layer"));
    }
}
