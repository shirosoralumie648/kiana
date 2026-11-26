//! WP01-S1 的层栈、元数据隔离和 v0 有效配置兼容性。

use std::fs;
use std::path::Path;

use kiana_config::settings::defaults::SETTINGS_DEFAULTS;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, MergedConfig};
use kiana_config::settings::{
    ConfigPaths, SettingsManager, SettingsManagerCreateOptions, SettingsScope,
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
    for key in ["$schema", "settingsVersion", "profiles"] {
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
    assert!(manager.get_settings().raw("profiles").is_none());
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
    assert!(manager.get_theme().is_none(), "Local is wired in S2");

    manager.set_theme("light".to_string());
    let saved = parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap();
    for key in ["$schema", "settingsVersion", "profiles"] {
        assert_eq!(saved[key], user[key], "{key}");
    }
    assert_eq!(saved["theme"], "light");
    assert!(!temp.path().join("agent/settings.json").exists());
    assert_no_metadata(&manager.resolved());
    assert_eq!(
        manager.resolved().origin("theme"),
        Some(ConfigLayerSource::User)
    );
    assert!(manager.drain_errors().is_empty());

    let local_only = ConfigLayers::new()
        .with_layer(ConfigLayer::new(ConfigLayerSource::Local, local).with_path(local_path))
        .resolve()
        .unwrap();
    assert_no_metadata(&local_only);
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
            ConfigLayerSource::Project,
            ConfigLayerSource::CliFlag,
            ConfigLayerSource::Session,
        ]
    );

    manager.clear_session_layers();
    assert_eq!(manager.get_theme().as_deref(), Some("new cli"));
    manager.clear_cli_overrides();
    assert_eq!(manager.get_theme().as_deref(), Some("user"));
    let saved = parse(&fs::read_to_string(&paths.user_settings).unwrap()).unwrap();
    assert_eq!(saved, json!({"theme": "user", "defaultModel": "written"}));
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
