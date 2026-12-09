//! WP16-AC22: 旧配置通过文件加载路径后保留原有生效值和 apply_patch 配置。

use std::fs;

use kiana_config::settings::layers::ConfigLayerSource::{Builtin, Local, Managed, Project, User};
use kiana_config::settings::schema::ApplyPatchSetting;
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_json::{deep_equal, parse};
use serde_json::json;

const LEGACY_USER: &str = include_str!("fixtures/settings/legacy_v0/unversioned.json");
const LEGACY_EFFECTIVE: &str =
    include_str!("fixtures/settings/legacy_v0/unversioned.expected_effective.json");
const LEGACY_PROJECT: &str = r#"{"defaultModel":"project-model","compaction":{"enabled":false}}"#;
const LEGACY_LOCAL: &str = r#"{"defaultModel":"local-model","retry":{"enabled":false}}"#;
const LEGACY_MANAGED: &str = r#"{"defaultModel":"managed-model","retry":{"maxRetries":5}}"#;

fn assert_no_diagnostics(manager: &SettingsManager) {
    assert_eq!(manager.resolve_error(), None);
    let errors = manager.drain_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let load_diagnostics = manager.layer_load_diagnostics();
    assert!(load_diagnostics.is_empty(), "{load_diagnostics:?}");
    let resolved = manager.resolved();
    assert!(
        resolved.diagnostics().is_empty(),
        "{:?}",
        resolved.diagnostics()
    );
}

#[test]
fn settings_compat_legacy_four_layers_keep_effective_values_and_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("project");
    let agent_dir = root.join("agent");
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed-settings.json"),
        enterprise_settings: root.join("enterprise-settings.json"),
        user_settings: agent_dir.join("settings.json"),
    };
    let fixtures = [
        (Managed, paths.managed_settings.clone(), LEGACY_MANAGED),
        (User, paths.user_settings.clone(), LEGACY_USER),
        (Project, cwd.join(".kiana/settings.json"), LEGACY_PROJECT),
        (Local, cwd.join(".kiana/settings.local.json"), LEGACY_LOCAL),
    ];
    for (_, path, contents) in &fixtures {
        let value = parse(contents).unwrap();
        for key in ["settingsVersion", "tools", "web"] {
            assert!(value.get(key).is_none(), "{}: {key}", path.display());
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    let manager = SettingsManager::create_with_config_paths(
        cwd.to_str().unwrap(),
        agent_dir.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    );
    assert_no_diagnostics(&manager);
    let resolved = manager.resolved();
    let layers = resolved.layer_fingerprints();
    for (source, path, _) in &fixtures {
        assert!(
            layers.iter().any(|layer| {
                layer.source == *source
                    && layer.applied
                    && layer.path.as_deref() == Some(path.as_path())
            }),
            "missing applied layer {source}"
        );
    }
    for (key, source) in [
        ("defaultProvider", User),
        ("defaultModel", Managed),
        ("compaction.enabled", Project),
        ("compaction.keepRecentTokens", Builtin),
        ("retry.enabled", Local),
        ("retry.maxRetries", Managed),
        ("retry.baseDelayMs", Builtin),
    ] {
        assert_eq!(resolved.origin(key), Some(source), "{key}");
    }

    let settings = manager.get_settings();
    assert!(settings.tools.is_none());
    assert!(settings.web.is_none());
    assert!(manager.get_default_tools().is_none());

    let mut expected = parse(LEGACY_EFFECTIVE).unwrap();
    expected["defaultModel"] = json!("managed-model");
    expected["compaction"]["enabled"] = json!(false);
    expected["retry"]["enabled"] = json!(false);
    expected["retry"]["maxRetries"] = json!(5);
    let actual = serde_json::to_value(settings).unwrap();
    assert!(
        deep_equal(&actual, &expected),
        "actual: {actual:#}\nexpected: {expected:#}"
    );
}

#[test]
fn settings_compat_apply_patch_object_and_array_keep_raw_and_typed_forms() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("project");
    let agent_dir = temp.path().join("agent");
    let paths = ConfigPaths {
        system_dir: temp.path().join("system"),
        managed_settings: temp.path().join("managed-settings.json"),
        enterprise_settings: temp.path().join("enterprise-settings.json"),
        user_settings: agent_dir.join("settings.json"),
    };
    let models = json!(["GPT-5*", "o4-mini"]);
    for (key, patch, require_read, freeform) in [
        ("apply_patch", json!({"models": models}), None, None),
        ("apply_patch", models.clone(), None, None),
        (
            "applyPatch",
            json!({"models": models, "requireRead": true, "freeform": false}),
            Some(true),
            Some(false),
        ),
    ] {
        let tools = json!({(key): patch});
        fs::write(
            &paths.managed_settings,
            kiana_json::stringify(&json!({"tools": tools})),
        )
        .unwrap();
        let manager = SettingsManager::create_with_config_paths(
            cwd.to_str().unwrap(),
            agent_dir.to_str().unwrap(),
            SettingsManagerCreateOptions::default(),
            &paths,
        );
        assert_no_diagnostics(&manager);
        let settings = manager.get_settings();
        assert_eq!(settings.raw("tools"), Some(tools));
        let typed = settings.tools.unwrap();
        let (configured, other_spelling) = if key == "applyPatch" {
            (typed.apply_patch, typed.legacy_apply_patch)
        } else {
            (typed.legacy_apply_patch, typed.apply_patch)
        };
        assert!(other_spelling.is_none());
        match configured.unwrap() {
            ApplyPatchSetting::Settings(value) if patch.is_object() => {
                assert_eq!(value.models.unwrap(), ["GPT-5*", "o4-mini"]);
                assert_eq!(value.require_read, require_read);
                assert_eq!(value.freeform, freeform);
            }
            ApplyPatchSetting::Models(value) if patch.is_array() => {
                assert_eq!(value, ["GPT-5*", "o4-mini"]);
            }
            unexpected => panic!("{key} {patch}: unexpected typed value {unexpected:?}"),
        }
    }
}
