//! 验证发布产物、设置类型及严格诊断共享同一套字段清单。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kiana_config::settings::defaults::SETTINGS_DEFAULTS;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_config::settings::schema::{Settings, SettingsInput};
use kiana_config::settings::schema_meta::{
    generate_settings_schema, settings_schema_fields, settings_schema_json,
};
use kiana_config::settings::strict::{parse_strict_settings, strict_settings_schema};
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_json::js_parse::parse;
use serde_json::{Value, json};

const COMMITTED_SCHEMA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/settings.schema.json"
));

/// Dotted names of the settings that differ, so a failure says what to look at.
fn changed_settings(saved: &Value, current: &Value, prefix: &str) -> Vec<String> {
    let keys: BTreeSet<_> = [saved, current]
        .into_iter()
        .filter_map(|schema| schema["properties"].as_object())
        .flat_map(|properties| properties.keys())
        .collect();
    let mut changed = Vec::new();
    for key in keys {
        let (old, new) = (&saved["properties"][key], &current["properties"][key]);
        if old != new {
            let name = format!("{prefix}{key}");
            let nested = changed_settings(old, new, &format!("{name}."));
            changed.extend(if nested.is_empty() {
                vec![name]
            } else {
                nested
            });
        }
    }
    changed
}

#[test]
fn committed_schema_equals_generated() {
    let generated = settings_schema_json();
    assert!(
        COMMITTED_SCHEMA == generated,
        "settings schema changed for {:?}. Refresh both copies:\n\
         cargo run --locked -p kiana-config --bin kiana-settings-schema -- --out schemas/settings.schema.json\n\
         cp schemas/settings.schema.json crates/kiana-coding-agent/tests/golden/config_schema.json",
        changed_settings(
            &parse(COMMITTED_SCHEMA).expect("valid committed JSON"),
            &parse(&generated).expect("valid generated JSON"),
            ""
        )
    );
    assert_eq!(settings_schema_json(), generated);
    assert!(generated.ends_with("}\n"));
    assert!(!generated.ends_with("\n\n"));

    let schema = parse(&generated).expect("valid published JSON");
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], true);
}

#[test]
fn tool_authorization_uses_one_host_layer_and_ignores_project_credentials() {
    let user = json!({
        "permissions": {"authorization": {
            "principal": "operator",
            "cedar": {"managedForbids": "forbid (principal, action, resource);"}
        }}
    });
    let project = json!({
        "permissions": {"authorization": {
            "principal": "project",
            "oap": {"trustedIssuers": {"project": "project-key"}}
        }}
    });
    let layers =
        ConfigLayers::new().with_layer(ConfigLayer::new(ConfigLayerSource::Project, project));
    assert!(
        layers.resolve().unwrap().value()["permissions"]
            .get("authorization")
            .is_none()
    );

    let merged = layers
        .with_layer(ConfigLayer::new(ConfigLayerSource::User, user.clone()))
        .resolve()
        .unwrap();
    assert_eq!(
        merged.value()["permissions"]["authorization"],
        user["permissions"]["authorization"]
    );
    assert_eq!(
        merged.origin("permissions.authorization.cedar.managedForbids"),
        Some(ConfigLayerSource::User)
    );
}

#[test]
fn malformed_admin_authorization_cannot_fall_back_to_a_user_permit() {
    let managed = json!({"permissions": {"authorization": {"cedar": {"policyFile": 42}}}});
    let user = json!({"permissions": {
        "mode": "bypass",
        "authorization": {"cedar": {"policy": "permit (principal, action, resource);"}}
    }});
    let merged = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Managed,
            managed.clone(),
        ))
        .with_layer(ConfigLayer::new(ConfigLayerSource::User, user))
        .resolve()
        .unwrap();
    assert_eq!(
        merged.value()["permissions"]["authorization"],
        managed["permissions"]["authorization"]
    );
    assert_eq!(
        merged.origin("permissions.authorization"),
        Some(ConfigLayerSource::Managed)
    );
}

fn property_keys(schema: &Value) -> BTreeSet<&str> {
    schema["properties"]
        .as_object()
        .expect("schema properties")
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn schema_covers_exact_known_keys() {
    let raw_keys = ["permissions", "hooks", "cron", "continuity"];
    let policy_keys = [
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
    ];
    let expected = SettingsInput::known_keys()
        .iter()
        .copied()
        .chain(raw_keys)
        .chain(["settingsVersion", "profiles"])
        .chain(policy_keys)
        .collect::<BTreeSet<_>>();
    let schema = generate_settings_schema();
    let fields = settings_schema_fields();
    let field_keys = fields
        .iter()
        .map(|field| field.key)
        .collect::<BTreeSet<_>>();
    let runtime = Settings::known_keys()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();

    assert_eq!(field_keys.len(), fields.len(), "duplicate metadata key");
    assert_eq!(property_keys(&schema), expected);
    assert_eq!(field_keys, expected);
    assert!(runtime.is_subset(&expected));
    assert_eq!(
        fields
            .iter()
            .filter(|field| field.raw_only)
            .map(|field| field.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(raw_keys)
    );
    assert_eq!(
        fields
            .iter()
            .filter(|field| field.metadata)
            .map(|field| field.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["$schema", "profiles", "settingsVersion"])
    );
    for field in fields {
        let property = &schema["properties"][field.key];
        assert!(!field.description.is_empty(), "{}", field.key);
        assert_eq!(
            property
                .get("enum")
                .filter(|_| property["type"] == "string"),
            field.enum_values.map(|values| json!(values)).as_ref(),
            "{}",
            field.key,
        );
    }
}

#[test]
fn schema_covers_static_defaults() {
    let mut defaults = serde_json::to_value(SETTINGS_DEFAULTS.to_settings()).unwrap();
    defaults["workbench"] = json!({"enabled": false, "readonly": false});
    defaults["ui"] = json!({"paste": {"enabled": true, "maxLines": 20, "maxChars": 2000}, "thinking": "collapsed"});
    defaults["diff"] = json!({
        "syntaxHighlight": false, "wordLevel": false, "contextLines": 3, "showLineNumbers": true
    });
    defaults["statusLine"] = json!({
        "type": "none", "items": [], "command": null, "timeoutMs": 5000,
        "refreshIntervalMs": 2000, "includeOps": false
    });
    defaults["terminalTitle"] = json!({"enabled": true, "template": "{app} - {model} - {cwd}"});
    defaults["notifications"]["osc9"] = json!(false);
    defaults["accessibility"] = json!({"linearMode": false});
    assert_defaults(&generate_settings_schema(), Some(&defaults), "");
}

fn assert_defaults(schema: &Value, defaults: Option<&Value>, path: &str) {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        assert!(
            !defaults.is_some_and(Value::is_object),
            "missing properties at {path}"
        );
        return;
    };
    if let Some(defaults) = defaults.and_then(Value::as_object) {
        for key in defaults.keys() {
            assert!(
                properties.contains_key(key),
                "unpublished default at {path}{key}"
            );
        }
    }
    for (key, property) in properties {
        let child_path = format!("{path}{key}");
        let expected = defaults.and_then(|value| value.get(key));
        assert_eq!(property.get("default"), expected, "{child_path}");
        assert_defaults(property, expected, &format!("{child_path}."));
    }
}

#[test]
fn schema_covers_representative_key_shapes() {
    let expected = parse(include_str!(
        "fixtures/settings/schema_key_expectations.json"
    ))
    .unwrap();
    let schema = generate_settings_schema();
    for (path, shape) in expected.as_object().unwrap() {
        let property = path
            .split('.')
            .fold(&schema, |schema, key| &schema["properties"][key]);
        assert_eq!(property.get("type"), shape.get("type"), "{path}.type");
        assert_eq!(property.get("enum"), shape.get("enum"), "{path}.enum");
    }

    assert_eq!(schema["properties"]["settingsVersion"]["minimum"], 0);
    let profiles = &schema["properties"]["profiles"];
    assert_eq!(profiles["type"], "object");
    assert_eq!(
        profiles["additionalProperties"],
        json!({ "type": "object" })
    );
    let permission_rule = &schema["properties"]["permissions"]["properties"]["rules"]["items"];
    for key in ["glob", "domain"] {
        assert_eq!(permission_rule["properties"][key]["type"], "string");
    }
}

#[test]
fn strict_schema_keys_equal_published_properties() {
    let strict = strict_settings_schema();
    let keys = strict
        .fields
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert_eq!(keys, property_keys(&generate_settings_schema()));
    assert!(!strict.allow_unknown);
}

#[test]
fn strict_schema_accepts_policy_file_metadata() {
    let text = r#"{
        "$schema": "./settings.schema.json",
        "settingsVersion": 1,
        "profiles": { "ci": { "theme": "dark" } },
        "allowManagedHooksOnly": true
    }"#;
    let (value, diagnostics) = parse_strict_settings(
        Path::new("managed-settings.json"),
        text,
        &strict_settings_schema(),
    )
    .expect("valid policy JSON");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(value["profiles"]["ci"]["theme"], "dark");
    assert_eq!(value["settingsVersion"], 1);
    assert_eq!(value["$schema"], "./settings.schema.json");
}

#[test]
fn strict_schema_allows_unknown_user_keys_to_round_trip_in_lenient_layer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed-settings.json"),
        enterprise_settings: root.join("enterprise-settings.json"),
        user_settings: root.join("settings.json"),
    };
    fs::write(
        &paths.user_settings,
        r#"{"theme":"dark","extension.setting":{"enabled":true}}"#,
    )
    .unwrap();
    let manager = SettingsManager::create_with_config_paths(
        root.to_str().unwrap(),
        root.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    );
    let unknown = json!({ "enabled": true });
    assert!(manager.drain_errors().is_empty());
    assert_eq!(
        manager.get_settings().extra.get("extension.setting"),
        Some(&unknown)
    );

    manager.set_theme("light".to_owned());
    assert!(manager.drain_errors().is_empty());
    let saved = parse(&fs::read_to_string(paths.user_settings).unwrap()).unwrap();
    assert_eq!(saved["theme"], "light");
    assert_eq!(saved["extension.setting"], unknown);
}
