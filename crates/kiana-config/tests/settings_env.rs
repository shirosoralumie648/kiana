use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::schema::{Settings, SettingsInput};
use kiana_config::settings::strict::{Severity, StrictDiagnostic};
use kiana_config::settings::{
    InMemorySettingsStorage, SettingsManager, SettingsScope, SettingsStorage,
};
use kiana_json::{parse, stringify};
use serde_json::{Value, json};

fn assert_snapshot(name: &str, body: &str) {
    let snapshot = format!(
        "---\nsource: crates/kiana-config/tests/settings_env.rs\nexpression: {name}\n---\n{body}\n"
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(format!("settings_env__{name}.snap"));
    let expected = match fs::read_to_string(&path) {
        Ok(expected) => expected,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => panic!("read {}: {error}", path.display()),
    };
    // Match cli_config's insta-format review workflow without adding a dev-dependency.
    if snapshot != expected {
        fs::write(path.with_extension("snap.new"), &snapshot).unwrap();
    }
    assert_eq!(snapshot, expected, "review with cargo insta review");
}

fn load_strict_layer(source: ConfigLayerSource, value: &Value) -> ConfigLayer {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    fs::write(&path, stringify(value)).unwrap();
    ConfigLayer::load_file(source, &path, LayerLoadMode::Strict)
        .unwrap()
        .unwrap()
}

fn assert_warning(diagnostics: &[StrictDiagnostic], key_path: &str, code: &str) {
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.key_path == key_path)
        .unwrap_or_else(|| panic!("no diagnostic for {key_path:?} in {diagnostics:?}"));
    assert_eq!(diagnostic.severity, Severity::Warning, "{key_path:?}");
    assert_eq!(diagnostic.code, code, "{key_path:?}");
    assert!(
        diagnostic
            .suggestion
            .as_deref()
            .is_some_and(|suggestion| !suggestion.is_empty()),
        "{key_path:?}"
    );
}

#[test]
fn env_and_profiles_are_the_last_typed_keys() {
    for (keys, expected_len) in [
        (SettingsInput::known_keys(), 63),
        (Settings::known_keys(), 61),
    ] {
        assert_eq!(keys.len(), expected_len);
        assert_eq!(keys.first(), Some(&"$schema"));
        assert_eq!(&keys[expected_len - 2..], ["env", "profiles"]);
    }

    let value = json!({
        "env": {"Z_VAR": "last alphabetically", "A_VAR": "first alphabetically"},
        "profiles": {"z": {"theme": "dark"}, "a": {}},
    });
    let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
    assert!(input.extra.is_empty(), "{:?}", input.extra);
    let settings: Settings = serde_json::from_value(value).unwrap();
    assert!(settings.extra.is_empty(), "{:?}", settings.extra);

    for env in [input.raw("env").unwrap(), settings.raw("env").unwrap()] {
        assert_eq!(
            env.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["Z_VAR", "A_VAR"]
        );
    }
    for profiles in [
        input.raw("profiles").unwrap(),
        settings.raw("profiles").unwrap(),
    ] {
        assert_eq!(
            profiles.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["z", "a"]
        );
    }
}

#[test]
fn env_scalar_coercion_table() {
    let cases = [
        (r#""  a\nb  ""#, Some("  a\nb  ")),
        (r#""""#, Some("")),
        ("42", Some("42")),
        ("1.0", Some("1")),
        ("1e21", Some("1e+21")),
        ("-0", Some("0")),
        ("true", Some("true")),
        ("false", Some("false")),
        ("null", None),
        ("[]", None),
        ("{}", None),
    ];
    let mut table = String::new();
    for (raw, expected) in cases {
        let value = json!({"env": {"VALUE": parse(raw).unwrap()}});
        let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
        assert!(!input.extra.contains_key("env"), "{raw}");
        assert_eq!(
            input
                .raw("env")
                .as_ref()
                .and_then(|env| env.get("VALUE"))
                .and_then(Value::as_str),
            expected,
            "{raw}"
        );

        let resolved = ConfigLayers::new()
            .with_layer(ConfigLayer::new(ConfigLayerSource::User, value))
            .resolve()
            .unwrap();
        let actual = resolved.value().pointer("/env/VALUE");
        assert_eq!(actual.and_then(Value::as_str), expected, "{raw}");
        let diagnostics = resolved.diagnostics();
        assert_eq!(diagnostics.len(), usize::from(expected.is_none()), "{raw}");
        let output = actual.map_or_else(|| "(ignored)".to_owned(), stringify);
        writeln!(table, "{raw} => {output} (warnings: {})", diagnostics.len()).unwrap();
    }
    assert_snapshot("coercion", table.trim_end());
}

#[test]
fn env_invalid_entries_are_diagnosed() {
    let layer = load_strict_layer(
        ConfigLayerSource::Managed,
        &json!({
            "theme": "dark",
            "env": {
                "KEEP": "unchanged",
                "WITH.DOT": true,
                "": "empty",
                "WITH=EQUALS": "equals",
                "WITH\0NUL": "nul",
                "NULL": null,
                "ARRAY": [1],
                "OBJECT": {"a": 1}
            }
        }),
    );
    let resolved = ConfigLayers::new().with_layer(layer).resolve().unwrap();
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 6, "{diagnostics:?}");
    for key in ["env.", "env.WITH=EQUALS", "env.WITH\0NUL"] {
        assert_warning(diagnostics, key, "invalid-value");
    }
    for key in ["env.NULL", "env.ARRAY", "env.OBJECT"] {
        assert_warning(diagnostics, key, "invalid-type");
    }
    assert_eq!(resolved.value()["theme"], "dark");
    assert_eq!(
        resolved.value()["env"],
        json!({"KEEP": "unchanged", "WITH.DOT": "true"})
    );

    let value = json!({"env": [], "theme": "dark"});
    let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
    assert!(input.env.is_none());
    assert!(!input.extra.contains_key("env"));
    let layer = load_strict_layer(ConfigLayerSource::Managed, &value);
    let resolved = ConfigLayers::new().with_layer(layer).resolve().unwrap();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_warning(resolved.diagnostics(), "env", "invalid-type");
    assert!(resolved.value().get("env").is_none());
    assert_eq!(resolved.value()["theme"], "dark");
}

#[test]
fn profiles_must_be_object_of_objects() {
    let value = json!({"profiles": false, "theme": "dark"});
    let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
    assert!(input.profiles.is_none());
    assert!(!input.extra.contains_key("profiles"));
    let layer = load_strict_layer(ConfigLayerSource::Managed, &value);
    let resolved = ConfigLayers::new().with_layer(layer).resolve().unwrap();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_warning(resolved.diagnostics(), "profiles", "invalid-type");
    assert!(resolved.value().get("profiles").is_none());
    assert_eq!(resolved.value()["theme"], "dark");

    let profile = json!({"theme": [42], "custom": {"nested": null}});
    let value = json!({
        "profiles": {
            "ci": profile,
            "empty": {},
            "array": [],
            "null": null,
            "number": 3,
        }
    });
    let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
    assert!(!input.extra.contains_key("profiles"));
    let expected = json!({"ci": profile, "empty": {}});
    assert_eq!(input.raw("profiles").unwrap(), expected);
    let layer = load_strict_layer(ConfigLayerSource::Managed, &value);
    assert_eq!(layer.value["profiles"]["ci"], profile);
    let resolved = ConfigLayers::new().with_layer(layer).resolve().unwrap();
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    for key in ["profiles.array", "profiles.null", "profiles.number"] {
        assert_warning(diagnostics, key, "invalid-type");
    }
    assert_eq!(resolved.value()["profiles"], expected);
}

#[test]
fn layer_null_is_absent_but_env_entry_null_warns() {
    let lower = ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"env": {"KEEP": "lower"}, "profiles": {"ci": {"theme": "dark"}}}),
    );
    let null = json!({"env": null, "profiles": null});
    let input: SettingsInput = serde_json::from_value(null.clone()).unwrap();
    assert!(input.env.is_none() && input.profiles.is_none());
    assert!(input.extra.is_empty(), "{:?}", input.extra);
    let layer_null = load_strict_layer(ConfigLayerSource::Project, &null);
    let alone = ConfigLayers::new()
        .with_layer(layer_null.clone())
        .resolve()
        .unwrap();
    assert!(alone.diagnostics().is_empty());
    assert_eq!(alone.value(), &json!({}));
    let resolved = ConfigLayers::new()
        .with_layer(lower.clone())
        .with_layer(layer_null)
        .resolve()
        .unwrap();
    assert!(resolved.diagnostics().is_empty());
    assert_eq!(resolved.value(), &lower.value);

    let entry_null = ConfigLayer::new(ConfigLayerSource::Project, json!({"env": {"KEEP": null}}));
    let resolved = ConfigLayers::new()
        .with_layer(lower)
        .with_layer(entry_null)
        .resolve()
        .unwrap();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_warning(resolved.diagnostics(), "env.KEEP", "invalid-type");
    assert_eq!(resolved.value()["env"]["KEEP"], "lower");
}

#[test]
fn env_merges_by_variable_name() {
    let resolved = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"env": {"ONLY_USER": "user", "SHARED": "lower"}}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({"env": {"SHARED": 2, "ONLY_PROJECT": false}}),
        ))
        .resolve()
        .unwrap();
    assert!(resolved.diagnostics().is_empty());
    assert_eq!(
        stringify(&resolved.value()["env"]),
        r#"{"ONLY_USER":"user","SHARED":"2","ONLY_PROJECT":"false"}"#
    );
    assert_eq!(
        resolved.origin("env.ONLY_USER"),
        Some(ConfigLayerSource::User)
    );
    assert_eq!(
        resolved.origin("env.SHARED"),
        Some(ConfigLayerSource::Project)
    );
}

#[test]
fn profiles_replace_whole_members_across_layers() {
    let lower = json!({"ci": {"theme": "dark", "ui": {"locale": "zh-CN"}}, "user": {}});
    let higher = json!({"ci": {"ui": {"showProvider": true}}, "project": {}});
    let layers = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"profiles": lower}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({"profiles": higher}),
        ));
    assert_eq!(layers.layers()[0].value["profiles"], lower);
    assert_eq!(layers.layers()[1].value["profiles"], higher);

    let resolved = layers.resolve().unwrap();
    assert!(resolved.diagnostics().is_empty());
    assert_eq!(
        stringify(&resolved.value()["profiles"]),
        r#"{"ci":{"ui":{"showProvider":true}},"user":{},"project":{}}"#
    );
    assert_eq!(resolved.origin("profiles.ci.theme"), None);
    assert_eq!(resolved.origin("profiles.ci.ui.locale"), None);
    assert_eq!(
        resolved.origin("profiles.ci.ui.showProvider"),
        Some(ConfigLayerSource::Project)
    );
}

#[test]
fn scoped_session_layer_projection_preserves_raw_records() {
    let raw = json!({
        "theme": "dark",
        "env": {"VALID": true, "INVALID": null},
        "profiles": {"ci": {"future": null}, "invalid": false},
    });
    let storage = Arc::new(InMemorySettingsStorage::new());
    storage
        .with_lock(SettingsScope::Global, &mut |_| Ok(Some(stringify(&raw))))
        .unwrap();
    let manager = SettingsManager::from_storage(storage);
    let typed = manager.get_global_settings();
    assert_eq!(typed.raw("env"), Some(json!({"VALID": "true"})));
    assert_eq!(typed.raw("profiles"), Some(json!({"ci": {"future": null}})));

    let projected = manager.scoped_config_layer_value(SettingsScope::Global);
    assert_eq!(stringify(&projected), stringify(&raw));
    let layer = ConfigLayer::new(ConfigLayerSource::User, projected);
    assert_eq!(layer.diagnostics.len(), 2);
    assert_warning(&layer.diagnostics, "env.INVALID", "invalid-type");
    assert_warning(&layer.diagnostics, "profiles.invalid", "invalid-type");
}

#[test]
fn legacy_settings_load_unchanged() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/settings/v0_effective_baseline/user_project");
    let mut layers = ConfigLayers::new();
    for (source, name) in [
        (ConfigLayerSource::User, "user.json"),
        (ConfigLayerSource::Project, "project.json"),
    ] {
        let layer = ConfigLayer::load_file(source, &fixture.join(name), LayerLoadMode::Strict)
            .unwrap()
            .unwrap();
        layers.push(layer);
    }

    let resolved = layers.resolve().unwrap();
    assert!(
        resolved.diagnostics().is_empty(),
        "{:?}",
        resolved.diagnostics()
    );
    assert_snapshot("legacy_resolved", &stringify(resolved.value()));
}
