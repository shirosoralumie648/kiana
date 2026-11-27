//! 用改造前的有效值和静态默认值验证旧设置仍能加载，并保持读取路径只读。

use std::fs;
use std::path::Path;

use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{
    ConfigPaths, Settings, SettingsManager, SettingsManagerCreateOptions,
};
use kiana_json::{deep_equal, parse};

fn read_legacy_settings(user: Option<&str>, project: Option<&str>, case: &str) -> Settings {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cwd = root.join("project");
    let agent_dir = root.join("agent");
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: agent_dir.join("settings.json"),
    };
    let project_settings = cwd.join(".kiana/settings.json");
    let files = [
        (ConfigLayerSource::User, &paths.user_settings, user),
        (ConfigLayerSource::Project, &project_settings, project),
    ];
    for (_, path, contents) in files {
        if let Some(contents) = contents {
            assert!(parse(contents).unwrap().get("settingsVersion").is_none());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    let manager = SettingsManager::create_with_config_paths(
        cwd.to_str().unwrap(),
        agent_dir.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    );
    let errors = manager.drain_errors();
    assert!(errors.is_empty(), "{case}: {errors:?}");
    assert_eq!(manager.resolve_error(), None, "{case}");
    let resolved = manager.resolved();
    let layers = resolved.layer_fingerprints();
    for (source, path, contents) in files {
        if let Some(contents) = contents {
            assert!(
                layers.iter().any(|layer| {
                    layer.source == source
                        && layer.applied
                        && layer.path.as_deref() == Some(path.as_path())
                }),
                "{case}: {source} layer missing"
            );
            assert_eq!(fs::read(path).unwrap(), contents.as_bytes(), "{case}");
        }
    }
    manager.get_settings()
}

#[test]
fn legacy_v0_fixtures_match_expected_effective_settings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings/legacy_v0");
    for case in [
        "unversioned",
        "legacy_keys",
        "unknown_keys",
        "top_level_array",
    ] {
        let input = fs::read_to_string(root.join(format!("{case}.json"))).unwrap();
        let expected =
            fs::read_to_string(root.join(format!("{case}.expected_effective.json"))).unwrap();
        let expected = parse(&expected).unwrap();
        let actual = serde_json::to_value(read_legacy_settings(Some(&input), None, case)).unwrap();
        assert!(
            deep_equal(&actual, &expected),
            "{case}\nactual: {actual:#}\nexpected: {expected:#}"
        );
    }
}

#[test]
fn legacy_persist_golden_inputs_load_without_writes() {
    let fixture = parse(include_str!("fixtures/settings/persist_golden.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        read_legacy_settings(case["initial"].as_str(), case["project"].as_str(), name);
    }
}
