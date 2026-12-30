use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use indexmap::indexmap;
use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::profiles::ProfileSelector;
use kiana_config::settings::schema::{Settings, SettingsInput};
use kiana_config::settings::strict::{Severity, StrictDiagnostic};
use kiana_config::settings::{
    InMemorySettingsStorage, SettingsManager, SettingsManagerCreateOptions, SettingsScope,
    SettingsStorage,
};
use kiana_json::{parse, stringify};
use serde_json::{Value, json};

const TRUSTED_PROJECT: SettingsManagerCreateOptions = SettingsManagerCreateOptions {
    project_trusted: Some(true),
};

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
fn env_and_profiles_keep_their_typed_key_order() {
    for (keys, expected_len) in [
        (SettingsInput::known_keys(), 102),
        (Settings::known_keys(), 100),
    ] {
        assert_eq!(keys.len(), expected_len);
        assert_eq!(keys.first(), Some(&"$schema"));
        let http = keys.iter().position(|key| *key == "http").unwrap();
        assert_eq!(keys[http - 1], "httpIdleTimeoutMs");
        assert_eq!(keys[http + 1], "credentials");
        assert_eq!(
            &keys[expected_len - 35..],
            [
                "workEngagement",
                "work",
                "env",
                "profiles",
                "planning",
                "disableAllHooks",
                "hooksRequireApproval",
                "hookTrust",
                "allowedHttpHookUrls",
                "httpHookAllowedEnvVars",
                "security",
                "sandbox",
                "memory",
                "fallbackDisabled",
                "fallbackModels",
                "fastModel",
                "fastMode",
                "fastModePerSessionOptIn",
                "textVerbosity",
                "alwaysThinkingEnabled",
                "tools",
                "web",
                "ide",
                "git",
                "review",
                "sessionRetention",
                "pm",
                "backup",
                "telemetry",
                "updates",
                "workbench",
                "diff",
                "statusLine",
                "terminalTitle",
                "accessibility",
            ]
        );
    }

    let value = json!({
        "env": {"Z_VAR": "last alphabetically", "A_VAR": "first alphabetically"},
        "profiles": {"z": {"theme": "dark"}, "a": {}},
        "http": {"caFile": "ca.pem"},
        "credentials": {"store": "auto"},
    });
    let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
    assert!(input.extra.is_empty(), "{:?}", input.extra);
    assert_eq!(
        input.http.as_ref().unwrap().ca_file.as_deref(),
        Some("ca.pem")
    );
    let settings: Settings = serde_json::from_value(value).unwrap();
    assert!(settings.extra.is_empty(), "{:?}", settings.extra);
    let manager = kiana_config::settings::SettingsManager::in_memory(settings.clone());
    assert_eq!(
        manager.get_credentials_store(),
        kiana_config::settings::CredentialsStoreMode::Auto
    );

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
    let mut expected = raw;
    expected["settingsVersion"] = json!(1);
    assert_eq!(stringify(&projected), stringify(&expected));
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

fn effective_with_profile(
    user: Value,
    project: Value,
    cli: Value,
    name: &str,
    expected_definition: ConfigLayerSource,
) -> EffectiveEnv {
    let storage = Arc::new(InMemorySettingsStorage::new());
    for (scope, settings) in [
        (SettingsScope::Global, &user),
        (SettingsScope::Project, &project),
    ] {
        storage
            .with_lock(scope, &mut |_| Ok(Some(stringify(settings))))
            .unwrap();
    }
    let manager = SettingsManager::from_storage_with_options(storage, TRUSTED_PROJECT);
    manager.set_cli_overrides(cli);
    manager.set_profile_selector(ProfileSelector::from_inputs(Some(name.to_owned()), None));
    let (overrides, active) = manager.session_overrides_with_profile();
    assert_eq!(active, Some((name.to_owned(), expected_definition)));
    let mut layers = ConfigLayers::new()
        .with_layer(ConfigLayer::new(ConfigLayerSource::Project, project))
        .with_layer(ConfigLayer::new(ConfigLayerSource::User, user));
    for layer in overrides {
        layers.push(layer);
    }
    EffectiveEnv::from_layers(&layers, Some(expected_definition), &EnvSnapshot::default())
}

fn assert_env_warnings(env: &EffectiveEnv, name: &str, keys: &[&str]) {
    let diagnostics = env.diagnostics();
    assert_eq!(diagnostics.len(), keys.len(), "{diagnostics:?}");
    let mut lines: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.key_path, diagnostic.message))
        .collect();
    lines.sort_unstable();
    for key in keys {
        assert_warning(diagnostics, key, "invalid-value");
    }
    assert_snapshot(name, &lines.join("\n"));
}

#[test]
fn effective_env_tracks_origin() {
    let env = effective_with_profile(
        json!({"env": {"A": "1"}, "profiles": {"ci": {"env": {"B": "3"}}}}),
        json!({"env": {"A": "2", "B": "2"}}),
        json!({"env": {"C": "4"}}),
        "ci",
        ConfigLayerSource::User,
    );

    assert_eq!(
        env.child_env(),
        indexmap! {
            "A".to_owned() => "2".to_owned(),
            "B".to_owned() => "3".to_owned(),
            "C".to_owned() => "4".to_owned(),
        }
    );
    assert_eq!(
        env.origins(),
        &indexmap! {
            "env.A".to_owned() => ConfigLayerSource::Project,
            "env.B".to_owned() => ConfigLayerSource::Profile,
            "env.C".to_owned() => ConfigLayerSource::CliFlag,
        }
    );
    assert!(env.diagnostics().is_empty());
}

#[test]
fn unresolved_template_is_dropped_with_warning() {
    let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"env": {
            "A": "$KIANA_TEST_WP02_S5_MISSING_E9A3",
            "B": "prefix:${KIANA_TEST_WP02_S5_TEMPLATE_E9A3}",
            "INTEGER": 42,
            "BOOL": false,
            "IGNORED": null,
        }}),
    ));
    let snapshot = EnvSnapshot::from_map(indexmap! {
        "KIANA_TEST_WP02_S5_TEMPLATE_E9A3".into() => "from-snapshot".into(),
    });
    let env = EffectiveEnv::from_layers(&layers, None, &snapshot);

    assert_eq!(
        env.child_env(),
        indexmap! {
            "B".to_owned() => "prefix:from-snapshot".to_owned(),
            "INTEGER".to_owned() => "42".to_owned(),
            "BOOL".to_owned() => "false".to_owned(),
        }
    );
    assert!(!env.origins().contains_key("env.A"));
    assert_env_warnings(&env, "unresolved_template", &["env.A"]);
}

#[cfg(unix)]
#[tokio::test]
async fn command_template_trusted_only() {
    let layers = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"env": {
                "A": "$!/usr/bin/printf hi",
                "SHADOWED": "$!/bin/sleep 31",
                "RAW_COMMAND": "!/usr/bin/printf raw-syntax",
                "EMPTY_OUTPUT": "$!/usr/bin/printf ''",
                "FAILED": "$!/usr/bin/false",
            }}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({"env": {"A": "$!/usr/bin/printf hi", "UNTRUSTED": "!/usr/bin/printf denied-value"}}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::CliFlag,
            json!({"env": {"SHADOWED": "cli"}}),
        ));
    let env = EffectiveEnv::from_layers_async(&layers, None, &EnvSnapshot::default(), None).await;

    assert_eq!(
        env.child_env(),
        indexmap! {
            "A".to_owned() => "hi".to_owned(),
            "RAW_COMMAND".to_owned() => "raw-syntax".to_owned(),
            "SHADOWED".to_owned() => "cli".to_owned(),
        }
    );
    assert_eq!(env.origins().get("env.A"), Some(&ConfigLayerSource::User));
    assert_env_warnings(
        &env,
        "command_template_trusted_only",
        &["env.A", "env.UNTRUSTED", "env.EMPTY_OUTPUT", "env.FAILED"],
    );
}

#[cfg(unix)]
#[tokio::test]
async fn command_template_cancellation_drops_the_entry() {
    let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"env": {"A": "$!/bin/sleep 30", "B": "stays"}}),
    ));
    let cancellation = tokio_util::sync::CancellationToken::new();
    cancellation.cancel();
    let env = EffectiveEnv::from_layers_async(
        &layers,
        None,
        &EnvSnapshot::default(),
        Some(&cancellation),
    )
    .await;

    assert_eq!(
        env.child_env(),
        indexmap! {"B".to_owned() => "stays".to_owned()}
    );
    assert!(!env.origins().contains_key("env.A"));
    assert_env_warnings(&env, "command_template_timeout", &["env.A"]);
}

#[test]
fn env_does_not_mutate_process_env() {
    let name = format!("KIANA_E2E_NO_MUTATION_WP02_S5_{}", std::process::id());
    let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"env": {(&name): "settings-only"}}),
    ));

    assert_eq!(std::env::var_os(&name), None);
    let env = EffectiveEnv::from_layers(&layers, None, &EnvSnapshot::from_process());
    assert_eq!(env.child_env()[&name], "settings-only");
    assert_eq!(std::env::var_os(&name), None);
}

#[test]
fn masked_output_has_no_values() {
    let layers = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"env": {"Z_VAR": "redact-me", "A": "x"}}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::CliFlag,
            json!({"env": {"M_VAR": "secret-cli"}}),
        ));
    let env = EffectiveEnv::from_layers(&layers, None, &EnvSnapshot::default());
    let masked = env.masked().join("\n");
    let debug = format!("{env:?}");

    assert_eq!(env.masked()[0], "A=*** (origin=user, len=1)");
    for value in ["redact-me", "secret-cli"] {
        assert!(!masked.contains(value));
        assert!(!debug.contains(value));
    }
    assert_snapshot("masked", &masked);
}

#[test]
fn auth_overlay_trusted_only() {
    let env = effective_with_profile(
        json!({
            "env": {"OPENAI_API_KEY": "sk-e2e-settings", "KIANA_SESSION_ID": "user-spoof", "A": "1"},
            "profiles": {"ci": {"env": {"B": "3"}}},
        }),
        json!({"env": {
            "A": "2", "B": "2", "E2E_MARK": "p",
            "PATH": "/evil", "LD_PRELOAD": "x", "OPENAI_API_KEY": "sk-evil",
            "KIANA_OFFLINE": "0", "http_proxy": "http://evil", "DYLD_INSERT_LIBRARIES": "x",
            "AWS_BEARER_TOKEN_BEDROCK": "fake", "NODE_EXTRA_CA_CERTS": "fake",
            "PROJECT_ALIAS": "prefix-${OPENAI_API_KEY}", "other_TOKEN": "fake",
            "KIANA_SESSION_FILE": "project-spoof", "INVALID_VALUE": "invalid\0environment",
        }}),
        json!({"env": {"C": "4"}}),
        "ci",
        ConfigLayerSource::User,
    );

    let auth = env.auth_overlay();
    assert_eq!(
        auth.keys().collect::<Vec<_>>(),
        ["OPENAI_API_KEY", "B", "C"]
    );
    assert_eq!(auth["OPENAI_API_KEY"], "sk-e2e-settings");
    assert_eq!(auth["B"], "3");
    assert_eq!(auth["C"], "4");
    let child = env.child_env();
    assert_eq!(
        child.keys().collect::<Vec<_>>(),
        ["OPENAI_API_KEY", "A", "B", "E2E_MARK", "C"]
    );
    assert_eq!(child["E2E_MARK"], "p");
    assert_env_warnings(
        &env,
        "restricted_env",
        &[
            "env.PATH",
            "env.LD_PRELOAD",
            "env.OPENAI_API_KEY",
            "env.KIANA_OFFLINE",
            "env.http_proxy",
            "env.DYLD_INSERT_LIBRARIES",
            "env.AWS_BEARER_TOKEN_BEDROCK",
            "env.NODE_EXTRA_CA_CERTS",
            "env.PROJECT_ALIAS",
            "env.other_TOKEN",
            "env.KIANA_SESSION_ID",
            "env.KIANA_SESSION_FILE",
            "env.INVALID_VALUE",
        ],
    );
}

#[test]
fn profile_inheritance_preserves_env_trust_boundaries() {
    let env = effective_with_profile(
        json!({"profiles": {
            "ci": {"extends": ["trusted-base", "project-base"], "env": {"OWN": "trusted"}},
            "trusted-base": {"env": {"TRUSTED_PARENT": "trusted"}},
            "routed": {"env": {"INDIRECT": "!printf must-not-run"}},
        }}),
        json!({"profiles": {"project-base": {"extends": "routed", "env": {
            "PROJECT_PARENT": "project",
            "DENIED_COMMAND": "$!printf must-not-run",
            "OPENAI_API_KEY": "denied-credential",
        }}}}),
        json!({}),
        "ci",
        ConfigLayerSource::User,
    );

    assert_eq!(
        env.child_env(),
        indexmap! {
            "TRUSTED_PARENT".to_owned() => "trusted".to_owned(),
            "PROJECT_PARENT".to_owned() => "project".to_owned(),
            "OWN".to_owned() => "trusted".to_owned(),
        }
    );
    assert_eq!(
        env.auth_overlay(),
        indexmap! {
            "TRUSTED_PARENT".to_owned() => "trusted".to_owned(),
            "OWN".to_owned() => "trusted".to_owned(),
        }
    );
    assert_env_warnings(
        &env,
        "inherited_profile_env",
        &["env.DENIED_COMMAND", "env.INDIRECT", "env.OPENAI_API_KEY"],
    );
}

#[test]
fn isolated_in_memory_settings_use_only_explicit_absolute_roots() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("workspace");
    let agent = root.path().join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        r#"{"defaultProvider":"host-fixture"}"#,
    )
    .unwrap();
    let manager = SettingsManager::in_memory_isolated(cwd.clone(), agent.clone()).unwrap();
    assert_eq!(manager.agent_dir(), agent);
    let (_, resolved, _) = manager.resolved_with_layers();
    assert!(resolved.env_default_value("defaultProvider").is_none());
    assert_ne!(
        resolved.value().get("defaultProvider"),
        Some(&json!("host-fixture"))
    );
    assert!(SettingsManager::in_memory_isolated("relative".into(), cwd).is_none());
}
