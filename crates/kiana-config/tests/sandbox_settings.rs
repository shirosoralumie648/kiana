use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::schema::Settings;
use kiana_config::settings::strict::{
    StrictDiagnosticKind, parse_strict_settings, strict_settings_schema,
};
use kiana_config::settings::{
    ConfigPaths, DiagnosticKind, FingerprintExpectation, SandboxBackendSetting,
    SandboxFilesystemSettings, SandboxModeSetting, SandboxNetworkSettings, SandboxSettings,
    SettingsManager, SettingsManagerCreateOptions, SettingsScope, parse_sandbox_value,
};
use kiana_json::js_object::{sort_js_keys, stringify_pretty};
use kiana_json::{parse, stringify};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn manager_at(root: &Path) -> SettingsManager {
    SettingsManager::create_with_config_paths(
        root.to_str().unwrap(),
        root.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &ConfigPaths {
            system_dir: root.join("system"),
            managed_settings: root.join("managed-settings.json"),
            enterprise_settings: root.join("enterprise-settings.json"),
            user_settings: root.join("settings.json"),
        },
    )
}

#[test]
fn sandbox_value_defaults() {
    let (settings, diagnostics) = parse_sandbox_value(None);
    assert_eq!(
        settings,
        SandboxSettings {
            mode: SandboxModeSetting::Auto,
            backend: SandboxBackendSetting::Auto,
            bwrap_path: None,
            filesystem: SandboxFilesystemSettings {
                writable_roots: vec![],
                read_only_subpaths: vec![],
                protect_defaults: true,
            },
            network: SandboxNetworkSettings { enabled: false },
        }
    );
    assert!(diagnostics.is_empty());
}

#[test]
fn sandbox_value_partial_override() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().to_path_buf();
    let raw = json!({
        "mode": "workspace-write",
        "filesystem": {"writableRoots": [root]},
        "network": {"enabled": true},
    });
    let (settings, diagnostics) = parse_sandbox_value(Some(&raw));
    assert_eq!(
        settings,
        SandboxSettings {
            mode: SandboxModeSetting::WorkspaceWrite,
            filesystem: SandboxFilesystemSettings {
                writable_roots: vec![root],
                ..Default::default()
            },
            network: SandboxNetworkSettings { enabled: true },
            ..Default::default()
        }
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn sandbox_value_type_and_spelling_errors() {
    for (field, value, allowed) in [
        (
            "mode",
            json!(3),
            "auto|read-only|workspace-write|danger-full-access",
        ),
        (
            "mode",
            json!("readonly"),
            "auto|read-only|workspace-write|danger-full-access",
        ),
        (
            "backend",
            json!(3),
            "auto|bubblewrap|landlock|seatbelt|none",
        ),
        (
            "backend",
            json!("bwrap"),
            "auto|bubblewrap|landlock|seatbelt|none",
        ),
    ] {
        let (settings, diagnostics) = parse_sandbox_value(Some(&json!({field: value})));
        assert_eq!(settings, SandboxSettings::default(), "{field}");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].kind, DiagnosticKind::Error);
        assert!(diagnostics[0].message.contains(&format!("sandbox.{field}")));
        assert!(diagnostics[0].message.contains(allowed));
    }
}

#[test]
fn sandbox_settings_round_trip_is_canonical() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    let original = json!({"settingsVersion": 1, "theme": "dark", "externalEditor": "vi"});
    fs::write(&path, stringify(&original)).unwrap();
    let manager = manager_at(temp.path());
    let sandbox = SandboxSettings {
        mode: SandboxModeSetting::WorkspaceWrite,
        backend: SandboxBackendSetting::Bubblewrap,
        filesystem: SandboxFilesystemSettings {
            writable_roots: vec![temp.path().to_path_buf()],
            protect_defaults: false,
            ..Default::default()
        },
        network: SandboxNetworkSettings { enabled: true },
        ..Default::default()
    };
    let typed = Settings {
        sandbox: Some(sandbox.clone()),
        ..Default::default()
    };
    let value = typed.raw("sandbox").unwrap();
    let expected_sandbox = json!({
        "mode": "workspace-write",
        "backend": "bubblewrap",
        "filesystem": {
            "writableRoots": [temp.path()],
            "readOnlySubpaths": [],
            "protectDefaults": false
        },
        "network": {"enabled": true},
    });
    assert_eq!(value, expected_sandbox);
    assert!(
        manager
            .set_value(
                SettingsScope::Global,
                "sandbox",
                value,
                &FingerprintExpectation::Any
            )
            .unwrap()
            .modified
    );
    let bytes = fs::read(&path).unwrap();
    let mut expected = original;
    expected["sandbox"] = expected_sandbox;
    assert_eq!(
        bytes,
        stringify_pretty(&sort_js_keys(&expected), 2).as_bytes()
    );
    let saved = parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(
        stringify(&sort_js_keys(&saved)),
        stringify(&sort_js_keys(&expected))
    );
    assert_eq!(
        manager.get_sandbox_settings_with_diagnostics(),
        (sandbox.clone(), vec![])
    );
    assert_eq!(
        manager_at(temp.path()).get_settings().sandbox,
        Some(sandbox)
    );
}

#[test]
fn sandbox_absent_is_default() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("settings.json"),
        stringify(&json!({"theme": "dark"})),
    )
    .unwrap();
    let manager = manager_at(temp.path());
    assert_eq!(
        manager.get_sandbox_settings_with_diagnostics(),
        (SandboxSettings::default(), vec![])
    );
    assert!(manager.resolved().diagnostics().is_empty());
    assert!(manager.drain_errors().is_empty());
    assert!(manager.get_settings().raw("sandbox").is_none());
    manager.set_theme("light".into());
    let saved = parse(&fs::read_to_string(temp.path().join("settings.json")).unwrap()).unwrap();
    assert!(saved.get("sandbox").is_none());
}

#[test]
fn sandbox_validation_matrix() {
    use DiagnosticKind::{Error, Warning};

    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let root = parent.join("workspace");
    let other = parent.join("other");
    let missing = parent.join("missing");
    let protected = root.join(".git");
    let filesystem_root = parent.ancestors().last().unwrap();
    fs::create_dir(&root).unwrap();
    fs::create_dir(&other).unwrap();

    let invalid = [
        (
            vec![json!({"mode": "readonly"}), json!({"mode": 3})],
            Error,
            "auto|read-only|workspace-write|danger-full-access",
        ),
        (
            vec![json!({"backend": "bwrap"}), json!({"backend": 3})],
            Error,
            "auto|bubblewrap|landlock|seatbelt|none",
        ),
        (
            ["relative/bwrap", "", "~/.local/bin/bwrap"]
                .map(|path| json!({"backend": "auto", "bwrapPath": path}))
                .to_vec(),
            Error,
            "absolute",
        ),
        (
            ["relative", "~/.cache"]
                .map(|path| json!({"filesystem": {"writableRoots": [path]}}))
                .to_vec(),
            Error,
            "absolute",
        ),
        (
            vec![json!({"filesystem": {"writableRoots": [filesystem_root]}})],
            Error,
            "must not be",
        ),
        (
            vec![json!({"filesystem": {"writableRoots": [missing]}})],
            Warning,
            "does not exist",
        ),
        (
            vec![json!({"filesystem": {"readOnlySubpaths": ["relative"]}})],
            Error,
            "absolute",
        ),
        (
            vec![
                json!({"filesystem": {"writableRoots": [root], "readOnlySubpaths": [parent], "protectDefaults": false}}),
            ],
            Error,
            "ancestor of writable root",
        ),
        (
            vec![
                json!({"filesystem": {"writableRoots": [root.join("bad\nx")]}}),
                json!({"filesystem": {"readOnlySubpaths": [root.join("bad\tx")]}}),
                json!({"bwrapPath": parent.join("bad\0x")}),
            ],
            Error,
            "control character",
        ),
        (
            vec![
                json!({"network": {"enabled": "yes"}}),
                json!({"network": {"enabled": null}}),
            ],
            Error,
            "sandbox.network.enabled",
        ),
        (
            vec![json!({"filesystem": {"foo": 1}})],
            Warning,
            "sandbox.filesystem.foo",
        ),
        (vec![json!({"foo": 1})], Warning, "sandbox.foo"),
        (
            vec![Value::Null, json!([]), json!("sandbox"), json!(false)],
            Error,
            "sandbox must be an object",
        ),
        (
            vec![json!({"network": []}), json!({"filesystem": null})],
            Error,
            "must be an object",
        ),
    ];
    for (inputs, kind, message) in invalid {
        for input in inputs {
            let (settings, diagnostics) = parse_sandbox_value(Some(&input));
            assert_eq!(settings, SandboxSettings::default(), "{input}");
            assert_eq!(diagnostics.len(), 1, "{input}: {diagnostics:?}");
            assert_eq!(diagnostics[0].kind, kind, "{input}");
            assert!(
                diagnostics[0].message.contains(message),
                "{input}: {diagnostics:?}"
            );
        }
    }

    let bwrap = parent.join("bwrap");
    let legal = [
        (json!({}), SandboxSettings::default()),
        (
            json!({
                "mode": "danger-full-access", "backend": "bubblewrap", "bwrapPath": bwrap,
                "filesystem": {
                    "writableRoots": [root], "readOnlySubpaths": [protected], "protectDefaults": false
                },
                "network": {"enabled": true},
            }),
            SandboxSettings {
                mode: SandboxModeSetting::DangerFullAccess,
                backend: SandboxBackendSetting::Bubblewrap,
                bwrap_path: Some(bwrap),
                filesystem: SandboxFilesystemSettings {
                    writable_roots: vec![root.clone()],
                    read_only_subpaths: vec![protected.clone()],
                    protect_defaults: false,
                },
                network: SandboxNetworkSettings { enabled: true },
            },
        ),
        (
            json!({
                "filesystem": {
                    "writableRoots": [root, root, other], "readOnlySubpaths": [protected, protected],
                },
            }),
            SandboxSettings {
                filesystem: SandboxFilesystemSettings {
                    writable_roots: vec![root.clone(), other],
                    read_only_subpaths: vec![protected],
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        (json!({"bwrapPath": null}), SandboxSettings::default()),
    ];
    for (input, expected) in legal {
        let (settings, diagnostics) = parse_sandbox_value(Some(&input));
        assert_eq!(settings, expected, "{input}");
        assert!(diagnostics.is_empty(), "{input}: {diagnostics:?}");
    }

    let input = json!({
        "mode": "read-only", "backend": "landlock", "network": {"enabled": true},
        "filesystem": {"writableRoots": [missing], "readOnlySubpaths": [parent], "protectDefaults": false},
    });
    let (settings, diagnostics) = parse_sandbox_value(Some(&input));
    assert_eq!(settings.mode, SandboxModeSetting::ReadOnly);
    assert_eq!(settings.backend, SandboxBackendSetting::Landlock);
    assert!(settings.network.enabled);
    assert_eq!(settings.filesystem, SandboxFilesystemSettings::default());
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].kind, Error);
    assert!(diagnostics[0].message.contains("ancestor of writable root"));
}

#[test]
fn strict_accepts_sandbox() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("managed-settings.json");
    let sandbox = json!({
        "mode": "workspace-write",
        "backend": "bubblewrap",
        "bwrapPath": null,
        "filesystem": {
            "writableRoots": [temp.path()],
            "readOnlySubpaths": [temp.path().join(".git")],
            "protectDefaults": false,
        },
        "network": {"enabled": true},
    });
    fs::write(&path, stringify(&json!({"sandbox": sandbox}))).unwrap();
    let layer = ConfigLayer::load_file(ConfigLayerSource::Managed, &path, LayerLoadMode::Strict)
        .unwrap()
        .unwrap();
    assert!(layer.diagnostics.is_empty(), "{:?}", layer.diagnostics);
    assert_eq!(layer.value["sandbox"], sandbox);
    let manager = manager_at(temp.path());
    assert_eq!(
        manager.get_sandbox_settings().mode,
        SandboxModeSetting::WorkspaceWrite
    );
    assert!(manager.get_sandbox_settings_with_diagnostics().1.is_empty());
}

#[test]
fn strict_reports_nested_unknown() {
    let json = r#"{"sandbox":{"foo":1,"filesystem":{"foo":1},"network":{"foo":1}}}"#;
    let (_, diagnostics) = parse_strict_settings(
        Path::new("managed-settings.json"),
        json,
        &strict_settings_schema(),
    )
    .unwrap();
    assert_eq!(
        diagnostics
            .iter()
            .map(|item| item.key_path.as_str())
            .collect::<Vec<_>>(),
        [
            "sandbox.foo",
            "sandbox.filesystem.foo",
            "sandbox.network.foo"
        ]
    );
    assert!(
        diagnostics
            .iter()
            .all(|item| item.kind == StrictDiagnosticKind::UnknownField)
    );
}

#[test]
fn legacy_settings_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    let original = "{\n  \"theme\": \"dark\", \"permissions\": { \"mode\": \"workspace\" }\n}\n";
    fs::write(&path, original).unwrap();
    let manager = manager_at(temp.path());
    assert!(
        !manager
            .set_value(
                SettingsScope::Global,
                "theme",
                json!("dark"),
                &FingerprintExpectation::Any
            )
            .unwrap()
            .modified
    );
    assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    assert!(manager.get_sandbox_settings_with_diagnostics().1.is_empty());
    assert!(manager.drain_errors().is_empty());
}

#[test]
fn legacy_settings_survive_rollback() {
    // Model the pre-sandbox reader's known theme and lossless unknown-key storage.
    #[derive(Deserialize, Serialize)]
    struct LegacySettings {
        #[serde(rename = "settingsVersion")]
        settings_version: u64,
        theme: String,
        #[serde(flatten)]
        extra: IndexMap<String, Value>,
    }

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    fs::write(
        &path,
        stringify(&json!({"theme": "dark", "settingsVersion": 1})),
    )
    .unwrap();
    let raw = json!({
        "mode": "read-only",
        "bwrapPath": null,
        "filesystem": {"protectDefaults": true},
        "network": {"enabled": false},
    });
    let manager = manager_at(temp.path());
    manager
        .set_value(
            SettingsScope::Global,
            "sandbox",
            raw.clone(),
            &FingerprintExpectation::Any,
        )
        .unwrap();
    let before = fs::read_to_string(&path).unwrap();

    let legacy: LegacySettings = serde_json::from_value(parse(&before).unwrap()).unwrap();
    assert_eq!(legacy.extra["sandbox"], raw);
    let legacy_value = serde_json::to_value(legacy).unwrap();
    let after = stringify_pretty(&sort_js_keys(&legacy_value), 2);
    fs::write(&path, &after).unwrap();

    assert_eq!(before.as_bytes(), after.as_bytes());
    let upgraded = manager_at(temp.path());
    assert_eq!(upgraded.resolved().value()["sandbox"], raw);
    assert_eq!(
        upgraded.get_sandbox_settings().mode,
        SandboxModeSetting::ReadOnly
    );
}

#[test]
fn sandbox_layer_merge() {
    use ConfigLayerSource::{Project, User};

    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    let c = temp.path().join("c");
    for path in [&a, &b, &c] {
        fs::create_dir(path).unwrap();
    }
    let hidden = |root: &Path| root.join(".git");
    let lower = json!({"sandbox": {
        "bwrapPath": temp.path().join("bwrap"),
        "filesystem": {
            "writableRoots": [a, a, b],
            "readOnlySubpaths": [hidden(&a), hidden(&b)],
            "protectDefaults": false,
        },
    }});
    let higher = json!({"sandbox": {
        "bwrapPath": null,
        "filesystem": {"writableRoots": [b, c], "readOnlySubpaths": [hidden(&b), hidden(&c)]},
        "network": {"enabled": true},
    }});
    let mut layers = ConfigLayers::new();
    layers.push(ConfigLayer::new(User, lower.clone()));
    layers.push(ConfigLayer::new(Project, higher.clone()));
    let resolved = layers.resolve().unwrap();
    let sandbox = &resolved.value()["sandbox"];
    let ro_paths = [hidden(&a), hidden(&b), hidden(&c)];
    let roots = [a, b, c];
    assert_eq!(sandbox["filesystem"]["writableRoots"], json!(roots));
    assert_eq!(sandbox["filesystem"]["readOnlySubpaths"], json!(ro_paths));
    assert!(sandbox["bwrapPath"].is_null());
    for field in ["writableRoots", "readOnlySubpaths"] {
        let key = format!("sandbox.filesystem.{field}");
        assert_eq!(resolved.origin(&key), Some(Project));
        assert_eq!(resolved.origins()[&format!("{key}.0")], User);
        assert_eq!(resolved.origins()[&format!("{key}.1")], Project);
    }
    let (settings, diagnostics) = parse_sandbox_value(Some(sandbox));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(settings.filesystem.writable_roots, roots);
    assert_eq!(settings.filesystem.read_only_subpaths, ro_paths);
    assert_eq!(settings.bwrap_path, None::<PathBuf>);
    assert!(!settings.filesystem.protect_defaults);
    assert!(settings.network.enabled);

    fs::write(temp.path().join("settings.json"), stringify(&lower)).unwrap();
    let manager = manager_at(temp.path());
    manager.push_session_layer(higher);
    assert_eq!(
        manager.get_sandbox_settings_with_diagnostics(),
        (settings, vec![])
    );
    assert_eq!(
        manager.scoped_config_layer_value(SettingsScope::Global)["sandbox"],
        lower["sandbox"]
    );
}
