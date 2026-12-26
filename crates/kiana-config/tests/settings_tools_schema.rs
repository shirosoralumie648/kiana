use std::fs;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::schema::{
    ApplyPatchSetting, FindSortSetting, SettingsInput, WebFetchSettings,
};
use kiana_config::settings::strict::{Severity, parse_strict_settings, strict_settings_schema};
use kiana_json::js_object::stringify;
use serde_json::{Value, json};

fn load_layers(sources: &[(ConfigLayerSource, Value)]) -> ConfigLayers {
    let dir = tempfile::tempdir().unwrap();
    let mut layers = ConfigLayers::new();
    for (source, value) in sources {
        let path = dir.path().join(format!("{}.json", source.as_str()));
        fs::write(&path, stringify(value)).unwrap();
        let layer = ConfigLayer::load_file(*source, &path, LayerLoadMode::default_for(*source))
            .unwrap()
            .unwrap();
        layers.push(layer);
    }
    layers
}

#[test]
fn apply_patch_settings() {
    let structured = json!({"models": ["GPT-5*"], "requireRead": true});
    for (source, key, patch) in [
        (ConfigLayerSource::Managed, "applyPatch", structured.clone()),
        (ConfigLayerSource::Enterprise, "apply_patch", structured),
        (ConfigLayerSource::Managed, "applyPatch", json!(["GPT-5*"])),
        (
            ConfigLayerSource::Enterprise,
            "apply_patch",
            json!(["GPT-5*"]),
        ),
        (
            ConfigLayerSource::Managed,
            "applyPatch",
            json!({"models": []}),
        ),
    ] {
        let value = json!({"tools": {(key): patch}});
        let input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(input.raw("tools"), value.get("tools").cloned());
        let resolved = load_layers(&[(source, value.clone())]).resolve().unwrap();
        assert!(
            resolved.diagnostics().is_empty(),
            "{:?}",
            resolved.diagnostics()
        );
        let settings = resolved.to_settings();
        assert_eq!(settings.raw("tools"), value.get("tools").cloned());
        let tools = settings.tools.unwrap();
        let parsed = if key == "applyPatch" {
            tools.apply_patch
        } else {
            tools.legacy_apply_patch
        };
        match parsed.unwrap() {
            ApplyPatchSetting::Settings(settings) => {
                assert!(settings.models.is_some());
                assert_eq!(settings.require_read, patch["requireRead"].as_bool());
            }
            ApplyPatchSetting::Models(models) => assert_eq!(models, ["GPT-5*"]),
        }
    }

    let resolved = load_layers(&[(
        ConfigLayerSource::Managed,
        json!({"tools": {"applyPatch": {"models": ["GPT-5*"], "freeform": true}}}),
    )])
    .resolve()
    .unwrap();
    assert_eq!(resolved.diagnostics().len(), 1);
    let diagnostic = &resolved.diagnostics()[0];
    assert_eq!(diagnostic.key_path, "tools.applyPatch.freeform");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert!(diagnostic.message.contains("not yet supported"));
    assert!(resolved.to_settings().tools.is_some());

    let (_, diagnostics) = parse_strict_settings(
        std::path::Path::new("settings.json"),
        r#"{"tools":{"applyPatch":{"models":"GPT-5*"}}}"#,
        &strict_settings_schema(),
    )
    .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].key_path, "tools.applyPatch.models");
}

#[test]
fn settings_compat() {
    let resolved = load_layers(&[
        (ConfigLayerSource::User, json!({"theme": "dark"})),
        (
            ConfigLayerSource::Project,
            json!({"defaultModel": "local-model"}),
        ),
        (
            ConfigLayerSource::Local,
            json!({"retry": {"enabled": false}}),
        ),
        (
            ConfigLayerSource::Managed,
            json!({"defaultThinkingLevel": "medium"}),
        ),
    ])
    .resolve()
    .unwrap();
    assert!(
        resolved.diagnostics().is_empty(),
        "{:?}",
        resolved.diagnostics()
    );
    let settings = resolved.to_settings();
    assert_eq!(settings.theme.as_deref(), Some("dark"));
    assert_eq!(settings.default_model.as_deref(), Some("local-model"));
    assert_eq!(settings.retry.unwrap().enabled, Some(false));
    assert_eq!(
        settings.default_thinking_level,
        Some(kiana_ai::ModelThinkingLevel::Medium)
    );
    assert!(settings.tools.is_none());
    assert!(settings.web.is_none());
}

#[test]
fn managed_web_limits_are_enforced_while_ordinary_tool_fields_merge() {
    let resolved = load_layers(&[
        (ConfigLayerSource::Managed, json!({
            "tools": {
                "read": {"encoding": "auto", "maxFileBytes": 4096, "futureReadOption": {"a": 1}},
                "find": {"sort": "mtime", "maxScanEntries": 50},
                "ls": {"maxEntries": 12},
                "lsp": {"servers": {"rust": {"command": "rust-analyzer"}}},
                "futureTool": {"enabled": true}
            },
            "web": {
                "fetch": {
                    "maxContentBytes": 4096, "maxMarkdownChars": 200,
                    "extractModel": "provider/model", "proxy": "none",
                    "preapprovedHosts": ["example.test"],
                    "rateLimit": {"maxRequests": 10, "windowMs": 60000},
                    "futureFetchOption": true
                },
                "search": {
                    "braveApiKey": "test-brave", "googleCseApiKey": "test-google",
                    "googleCseCx": "cx", "bingApiKey": "test-bing", "maxUses": 3
                },
                "futureWebOption": {}
            }
        })),
        (ConfigLayerSource::User, json!({
            "tools": {"read": {"lineNumbers": false, "futureReadOption": {"b": 2}}},
            "web": {"search": {"maxUses": 5}}
        })),
    ]).resolve().unwrap();
    assert!(
        resolved.diagnostics().is_empty(),
        "{:?}",
        resolved.diagnostics()
    );
    let settings = resolved.to_settings();
    assert_eq!(
        settings.raw("tools").as_ref(),
        resolved.value().get("tools")
    );
    assert_eq!(settings.raw("web").as_ref(), resolved.value().get("web"));
    let tools = settings.tools.unwrap();
    let read = tools.read.unwrap();
    assert_eq!(read.max_file_bytes, Some(4096));
    assert_eq!(read.line_numbers, Some(false));
    assert_eq!(read.extra["futureReadOption"], json!({"a": 1, "b": 2}));
    assert_eq!(tools.find.unwrap().sort, Some(FindSortSetting::Mtime));
    assert_eq!(tools.ls.unwrap().max_entries, Some(12));
    let web = settings.web.unwrap();
    let fetch = web.fetch.as_ref().unwrap();
    assert_eq!(fetch.rate_limit.as_ref().unwrap().max_requests, Some(10));
    assert_eq!(fetch.extra["extractModel"], json!("provider/model"));
    assert!(!WebFetchSettings::known_keys().contains(&"extractModel"));
    assert_eq!(
        serde_json::to_value(fetch).unwrap()["extractModel"],
        json!("provider/model")
    );
    let search = web.search.unwrap();
    assert_eq!(search.brave_api_key.as_deref(), Some("test-brave"));
    assert_eq!(search.max_uses, Some(3));
    assert_eq!(
        resolved.origin("web.search.maxUses"),
        Some(ConfigLayerSource::Managed)
    );
}

#[test]
fn removed_web_fetch_extract_model_is_preserved_as_extra_without_diagnostics() {
    let resolved = load_layers(&[(
        ConfigLayerSource::User,
        json!({
            "web": {"fetch": {"extractModel": "provider/legacy", "maxContentBytes": 12345}}
        }),
    )])
    .resolve()
    .unwrap();
    assert!(
        resolved.diagnostics().is_empty(),
        "{:?}",
        resolved.diagnostics()
    );
    let settings = resolved.to_settings();
    let fetch = settings.web.unwrap().fetch.unwrap();
    assert_eq!(fetch.extra["extractModel"], json!("provider/legacy"));
    assert!(!WebFetchSettings::known_keys().contains(&"extractModel"));
    let serialized = serde_json::to_value(&fetch).unwrap();
    assert_eq!(serialized["extractModel"], json!("provider/legacy"));
    assert_eq!(serialized["maxContentBytes"], json!(12345));
}
