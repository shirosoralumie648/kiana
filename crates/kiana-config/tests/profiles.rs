//! Profile selection, inheritance, and configuration layering.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::profiles::{ProfileCatalog, ProfileError};
use kiana_config::settings::strict::Severity;
use kiana_config::settings::{
    ConfigPaths, ProfileSelector, ProfileSelectorOrigin, SettingsManager,
    SettingsManagerCreateOptions,
};
use kiana_json::stringify;
use serde_json::{Value, json};

fn manager(root: &Path, trusted: bool) -> SettingsManager {
    let agent = root.join("agent");
    let system_dir = root.join("system");
    SettingsManager::create_with_config_paths(
        root.to_str().unwrap(),
        agent.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(trusted),
        },
        &ConfigPaths {
            user_settings: agent.join("settings.json"),
            managed_settings: system_dir.join("managed-settings.json"),
            enterprise_settings: system_dir.join("enterprise-settings.json"),
            system_dir,
        },
    )
}

fn write_settings(root: &Path, path: &str, value: Value) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, stringify(&value)).unwrap();
}

fn catalog(entries: Value) -> ProfileCatalog {
    ProfileCatalog::from_layers(&ConfigLayers::new().with_layer(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"profiles": entries}),
    )))
}

fn flag(name: &str) -> Option<ProfileSelector> {
    ProfileSelector::from_inputs(Some(name.to_owned()), None)
}

fn assert_snapshot(name: &str, body: &str) {
    let snapshot = format!(
        "---\nsource: crates/kiana-config/tests/profiles.rs\nexpression: {name}\n---\n{body}\n"
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("profiles__{name}.snap"));
    let expected = match fs::read_to_string(&path) {
        Ok(expected) => expected,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => panic!("read {}: {error}", path.display()),
    };
    // Match the settings_env test's insta-format workflow without adding a dev-dependency.
    if snapshot != expected {
        fs::write(path.with_extension("snap.new"), &snapshot).unwrap();
    }
    assert_eq!(snapshot, expected, "review with cargo insta review");
}

#[test]
fn profile_layer_sits_between_local_and_cli() {
    let root = tempfile::tempdir().unwrap();
    write_settings(
        root.path(),
        "agent/settings.json",
        json!({"profiles": {"ci": {"defaultModel": "profile-model"}}}),
    );
    write_settings(
        root.path(),
        ".kiana/settings.local.json",
        json!({"defaultModel": "local-model"}),
    );
    let manager = manager(root.path(), true);
    assert_eq!(
        manager.resolved().origin("defaultModel"),
        Some(ConfigLayerSource::Local)
    );

    manager.set_profile_selector(flag("ci"));
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["defaultModel"], "profile-model");
    assert_eq!(
        resolved.origins()["defaultModel"],
        ConfigLayerSource::Profile
    );
    manager.set_cli_overrides(json!({"defaultModel": "cli-model"}));
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["defaultModel"], "cli-model");
    assert_eq!(
        resolved.origins()["defaultModel"],
        ConfigLayerSource::CliFlag
    );
}

#[test]
fn raw_catalog_uses_highest_whole_definition() {
    let mut layers = ConfigLayers::new();
    layers.push(ConfigLayer::new(
        ConfigLayerSource::Local,
        json!({"profiles": {
            "ci": {"theme": "local-theme"},
            "release": {"defaultModel": "local-release"}
        }}),
    ));
    layers.push(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"profiles": {
            "ci": {"theme": "user-theme", "defaultProvider": "user"},
            "release": {"defaultModel": "user-release"}
        }}),
    ));
    layers.push(
        ConfigLayer::new(
            ConfigLayerSource::Local,
            json!({"profiles": {"ci": {"defaultModel": "local-model"}}}),
        )
        .with_path("local.json"),
    );
    let catalog = ProfileCatalog::from_layers(&layers);
    let resolved = catalog.resolve_profile("ci").unwrap();
    assert_eq!(resolved.value, json!({"defaultModel": "local-model"}));
    assert_eq!(resolved.defined_in, ConfigLayerSource::Local);
    assert_eq!(resolved.path, Some(PathBuf::from("local.json")));
    let release = catalog.resolve_profile("release").unwrap();
    assert_eq!(release.value["defaultModel"], "local-release");
    assert_eq!(release.defined_in, ConfigLayerSource::Local);
}

#[test]
fn cli_profile_beats_env_profile() {
    let root = tempfile::tempdir().unwrap();
    write_settings(
        root.path(),
        "agent/settings.json",
        json!({"profiles": {
            "ci": {"defaultModel": "ci-model"},
            "env": {"defaultModel": "env-model"}
        }}),
    );
    let manager = manager(root.path(), true);
    manager.set_profile_selector(ProfileSelector::from_inputs(None, Some("env".to_owned())));
    assert_eq!(manager.resolved().value()["defaultModel"], "env-model");
    assert_eq!(
        manager.profile_selector().unwrap().origin,
        ProfileSelectorOrigin::Env
    );

    let selector = ProfileSelector::from_inputs(Some("ci".to_owned()), Some("env".to_owned()));
    manager.set_profile_selector(selector.clone());
    assert_eq!(manager.profile_selector(), selector);
    assert_eq!(manager.resolved().value()["defaultModel"], "ci-model");
    assert_eq!(
        manager.profile_selector().unwrap().origin,
        ProfileSelectorOrigin::Flag
    );
    assert_eq!(
        ProfileSelector::from_inputs(None, Some(String::new())),
        None
    );
}

#[test]
fn project_profile_hidden_when_untrusted() {
    let root = tempfile::tempdir().unwrap();
    write_settings(
        root.path(),
        ".kiana/settings.json",
        json!({"profiles": {"ci": {"defaultModel": "project-model"}}}),
    );
    let manager = manager(root.path(), false);
    manager.set_profile_selector(flag("ci"));
    assert_eq!(manager.active_profile(), None);
    assert_eq!(
        manager.profile_error().unwrap().to_string(),
        r#"unknown profile "ci""#
    );

    manager.set_project_trusted(true);
    assert_eq!(
        manager.active_profile(),
        Some(("ci".to_owned(), ConfigLayerSource::Project))
    );
    assert_eq!(manager.resolved().value()["defaultModel"], "project-model");

    manager.set_project_trusted(false);
    assert_eq!(manager.active_profile(), None);
    assert_ne!(manager.resolved().value()["defaultModel"], "project-model");
    assert_eq!(
        manager.profile_error().unwrap().to_string(),
        r#"unknown profile "ci""#
    );
}

#[test]
fn unknown_env_profile_warns_once() {
    let root = tempfile::tempdir().unwrap();
    let manager = manager(root.path(), true);
    manager.set_profile_selector(ProfileSelector::from_inputs(None, Some("nope".to_owned())));
    manager.set_cli_overrides(json!({"theme": "dark"}));
    manager.push_session_layer(json!({"defaultModel": "session-model"}));

    assert_eq!(manager.active_profile(), None);
    assert!(manager.profile_error().is_none());
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["defaultModel"], "session-model");
    let warnings: Vec<_> = resolved
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.code == "unknown-profile")
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].severity, Severity::Warning);
    assert_eq!(
        warnings[0].message,
        r#"unknown profile "nope" (from KIANA_PROFILE)"#
    );
}

#[test]
fn extends_chain_child_wins() {
    let resolved = catalog(json!({
        "base": {
            "defaultModel": "parent-model",
            "defaultProvider": "retained-provider",
            "permissions": {"allow": ["command:git status"], "mode": "read-only"}
        },
        "ci": {
            "extends": "base",
            "defaultModel": "child-model",
            "theme": "dark",
            "permissions": {"allow": ["command:cargo check", "command:git status"]}
        }
    }))
    .resolve_profile("ci")
    .unwrap();
    assert_eq!(
        resolved.value,
        json!({
            "defaultModel": "child-model",
            "defaultProvider": "retained-provider",
            "theme": "dark",
            "permissions": {
                "allow": ["command:git status", "command:cargo check"],
                "mode": "read-only"
            }
        })
    );
}

#[test]
fn multi_parent_later_wins() {
    let resolved = catalog(json!({
        "a": {"defaultModel": "a-model", "theme": "dark"},
        "b": {"defaultModel": "b-model", "defaultProvider": "b-provider"},
        "ci": {"extends": ["a", "b"]}
    }))
    .resolve_profile("ci")
    .unwrap();
    assert_eq!(
        resolved.value,
        json!({"defaultModel": "b-model", "theme": "dark", "defaultProvider": "b-provider"})
    );
}

#[test]
fn inherited_default_tools_respect_an_explicit_empty_base() {
    let root = tempfile::tempdir().unwrap();
    write_settings(
        root.path(),
        "agent/settings.json",
        json!({"profiles": {
            "base": {"defaultTools": []},
            "child": {"extends": "base", "defaultTools": ["+grep"]},
            "ci": {"extends": "child"}
        }}),
    );
    let unconfigured = manager(root.path(), true);
    unconfigured.set_profile_selector(flag("ci"));
    assert_eq!(unconfigured.get_default_tools().unwrap(), ["grep"]);

    write_settings(
        root.path(),
        ".kiana/settings.local.json",
        json!({"defaultTools": ["read"]}),
    );
    let with_local = manager(root.path(), true);
    with_local.set_profile_selector(flag("ci"));
    assert_eq!(with_local.get_default_tools().unwrap(), ["read", "grep"]);
}

#[test]
fn extends_cycle_is_error() {
    let error = catalog(json!({"a": {"extends": "b"}, "b": {"extends": "a"}}))
        .resolve_profile("a")
        .unwrap_err();
    assert_snapshot("extends_cycle", &error.to_string());
}

#[test]
fn extends_depth_over_eight_is_error() {
    let catalog = catalog(json!({
        "a": {"extends": "b"},
        "b": {"extends": "c"},
        "c": {"extends": "d"},
        "d": {"extends": "e"},
        "e": {"extends": "f"},
        "f": {"extends": "g"},
        "g": {"extends": "h"},
        "h": {"extends": "i"},
        "i": {"theme": "dark"}
    }));
    assert_eq!(catalog.resolve_profile("b").unwrap().value["theme"], "dark");
    let error = catalog.resolve_profile("a").unwrap_err();
    assert_snapshot("extends_depth", &error.to_string());
}

#[test]
fn extends_missing_parent_is_error() {
    let error = catalog(json!({"y": {"extends": "x"}}))
        .resolve_profile("y")
        .unwrap_err();
    assert_snapshot("extends_missing_parent", &error.to_string());
}

#[test]
fn forbidden_keys_are_ignored_with_diagnostic() {
    let layer = ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"profiles": {
            "base": {
                "profiles": {"nested": {"defaultModel": "must-not-apply"}},
                "$schema": "elsewhere",
                "settingsVersion": 99
            },
            "ci": {"extends": "base", "theme": "dark"}
        }}),
    )
    .with_path("settings.json");
    let catalog = ProfileCatalog::from_layers(&ConfigLayers::new().with_layer(layer));
    let resolved = catalog.resolve_profile("ci").unwrap();
    assert!(matches!(
        catalog.resolve_profile("nested"),
        Err(ProfileError::UnknownProfile(name)) if name == "nested"
    ));
    let effective = ConfigLayers::new()
        .with_layer(ConfigLayer::new(ConfigLayerSource::Profile, resolved.value))
        .resolve()
        .unwrap();
    assert_eq!(effective.value(), &json!({"theme": "dark"}));
    let summary = resolved
        .diagnostics
        .iter()
        .map(|diagnostic| {
            format!(
                "{:?} [{}] {diagnostic}",
                diagnostic.severity, diagnostic.code
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_snapshot("forbidden_keys", &summary);
}

#[test]
fn managed_policy_wins_over_profile_and_cli() {
    let mut layers = ConfigLayers::new();
    layers.push(ConfigLayer::new(
        ConfigLayerSource::Managed,
        json!({"permissions": {"mode": "read-only", "disableBypassPermissionsMode": true}}),
    ));
    layers.push(ConfigLayer::new(
        ConfigLayerSource::Profile,
        json!({"permissions": {"mode": "bypassPermissions", "disableBypassPermissionsMode": false}}),
    ));
    let assert_mode = |layers: &ConfigLayers| {
        let resolved = layers.resolve().unwrap();
        assert_eq!(resolved.value()["permissions"]["mode"], "read-only");
        assert_eq!(
            resolved.origins()["permissions.mode"],
            ConfigLayerSource::Managed
        );
        assert!(resolved.policy().disable_bypass_permissions_mode);
    };
    assert_mode(&layers);
    layers.push(ConfigLayer::new(
        ConfigLayerSource::CliFlag,
        json!({"permissions": {"mode": "bypassPermissions", "disableBypassPermissionsMode": false}}),
    ));
    assert_mode(&layers);

    let managed_rule = json!({"command": "git status", "decision": "allow"});
    let resolved = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Managed,
            json!({"permissions": {
                "allowManagedPermissionRulesOnly": true, "rules": [managed_rule]
            }}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Profile,
            json!({"permissions": {
                "rules": [{"command": "git push", "decision": "allow"}]
            }}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::CliFlag,
            json!({"permissions": {
                "allowManagedPermissionRulesOnly": false,
                "rules": [{"command": "git commit", "decision": "allow"}]
            }}),
        ))
        .resolve()
        .unwrap();
    assert_eq!(
        resolved.value()["permissions"]["rules"],
        json!([managed_rule])
    );
    assert_eq!(
        resolved.origins()["permissions.rules.0.command"],
        ConfigLayerSource::Managed
    );
    assert!(resolved.policy().allow_managed_permission_rules_only);
}

#[test]
fn deprecated_keys_inside_profile_warn() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("agent/settings.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        r#"{
  "profiles": {
    "ci": {
      "queueMode": "all",
      "extends": "base"
    },
    "base": {"steeringMode": "one-at-a-time"}
  }
}"#,
    )
    .unwrap();
    let layer = ConfigLayer::load_file(ConfigLayerSource::User, &path, LayerLoadMode::Strict)
        .unwrap()
        .unwrap();
    assert_eq!(layer.diagnostics.len(), 1);
    let diagnostic = &layer.diagnostics[0];
    assert_eq!(diagnostic.code, "deprecated-key");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.key_path, "profiles.ci.queueMode");
    assert_eq!((diagnostic.line, diagnostic.column), (4, 7));

    let manager = manager(root.path(), true);
    manager.set_profile_selector(flag("ci"));
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["steeringMode"], "all");
    assert_eq!(
        resolved.origin("steeringMode"),
        Some(ConfigLayerSource::Profile)
    );
}
