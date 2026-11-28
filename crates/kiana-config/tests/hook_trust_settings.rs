use std::fs;
use std::path::Path;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::strict::Severity;
use kiana_config::settings::{
    CURRENT_SETTINGS_VERSION, ConfigPaths, FingerprintExpectation, SettingsManager,
    SettingsManagerCreateOptions, SettingsScope,
};
use serde_json::{Value, json};

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn manager(root: &Path, user: Value, project: Value, local: Value) -> SettingsManager {
    let cwd = root.join("project");
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: root.join("settings.json"),
    };
    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    for (path, value) in [
        (paths.user_settings.clone(), user),
        (cwd.join(".kiana/settings.json"), project),
        (cwd.join(".kiana/settings.local.json"), local),
    ] {
        fs::write(path, kiana_json::stringify(&value)).unwrap();
    }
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
    let expected = format!(
        "{{\n  \"settingsVersion\": {CURRENT_SETTINGS_VERSION},\n  \"hookTrust\": [\n    \"{HASH_A}\",\n    \"{HASH_B}\"\n  ]\n}}"
    );
    assert_eq!(file, expected.as_bytes());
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
fn invalid_hash_entries_are_ignored_but_valid_ones_apply() {
    let root = tempfile::tempdir().unwrap();
    let settings = manager(
        root.path(),
        json!({"hookTrust": [HASH_B, true, HASH_A.to_ascii_uppercase(), HASH_B, HASH_A]}),
        json!({}),
        json!({}),
    );
    let resolved = settings.resolved();
    assert_eq!(resolved.value()["hookTrust"], json!([HASH_A, HASH_B]));
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    for (diagnostic, key) in diagnostics.iter().zip(["hookTrust.1", "hookTrust.2"]) {
        assert_eq!(diagnostic.code, "hook_trust_invalid");
        assert_eq!(diagnostic.key_path, key);
        assert!(diagnostic.message.contains("user layer"));
    }
}
