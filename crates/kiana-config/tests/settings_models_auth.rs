use std::fs;

use async_trait::async_trait;
use kiana_ai::api::text_verbosity::TextVerbosity;
use kiana_ai::auth::types::{AuthError, AuthOperationOptions};
use kiana_ai::types::{Model, ModelThinkingLevel};
use kiana_config::models::resolver::{
    FindInitialModelOptions, ModelResolverRuntime, ScopedModel, find_initial_model_with_settings,
    resolve_fallback_models,
};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode};
use kiana_config::settings::schema::SettingsInput;
use kiana_config::settings::strict::Severity;
use kiana_config::settings::{
    ConfigPaths, Settings, SettingsManager, SettingsManagerCreateOptions,
    effective_default_thinking_level,
};
use kiana_json::js_object::stringify;
use serde_json::{Value, json};

fn model(provider: &str, id: &str) -> Model {
    Model {
        name: id.into(),
        provider: provider.into(),
        id: id.into(),
        reasoning: Some(true),
        ..Model::default()
    }
}

fn manager(root: &std::path::Path, value: Value) -> SettingsManager {
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: root.join("user.json"),
    };
    fs::write(&paths.user_settings, stringify(&value)).unwrap();
    SettingsManager::create_with_config_paths(
        root.to_str().unwrap(),
        root.join("agent").to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    )
}

#[test]
fn fallback_models_parse_and_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let models = [
        model("openai", "gpt-5.6-mini"),
        model("anthropic", "claude-haiku-4-5"),
    ];
    let ids = ["anthropic/claude-haiku-4-5", "openai/gpt-5.6-mini"];
    let manager = manager(dir.path(), json!({"fallbackModels": ids}));
    assert_eq!(manager.get_fallback_models(), ids);
    let (resolved, warnings) = resolve_fallback_models(&manager.get_settings(), &models);
    assert_eq!(resolved, [models[1].clone(), models[0].clone()]);
    assert!(warnings.is_empty());

    let cleared = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"fallbackModels": ids}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Project,
            json!({"fallbackModels": []}),
        ))
        .resolve()
        .unwrap();
    assert_eq!(cleared.to_settings().fallback_models, Some(vec![]));
    assert_eq!(
        cleared.origin("fallbackModels"),
        Some(ConfigLayerSource::Project)
    );
    assert_eq!(cleared.origin("fallbackModels.0"), None);

    for raw in [json!({}), json!({"fallbackModels": []})] {
        let settings = serde_json::from_value(raw).unwrap();
        assert_eq!(
            resolve_fallback_models(&settings, &models),
            (vec![], vec![])
        );
    }
}

#[test]
fn unknown_fallback_model_is_reported_not_fatal() {
    let models = [model("anthropic", "claude-haiku-4-5")];
    let settings: Settings = serde_json::from_value(json!({
        "fallbackModels": ["nope/x", "anthropic/no-such-model", "anthropic/claude-haiku-4-5"]
    }))
    .unwrap();
    let (resolved, warnings) = resolve_fallback_models(&settings, &models);
    assert_eq!(resolved, models);
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("nope/x"));
    assert!(warnings[1].contains("anthropic/no-such-model"));
}

#[test]
fn invalid_fallback_models_shape_warns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    for (raw, expected_path, expected) in [
        (json!("oops"), "fallbackModels", None),
        (json!([1]), "fallbackModels.0", Some(vec![])),
        (
            json!(["a/b", 1, "c/d"]),
            "fallbackModels.1",
            Some(vec!["a/b".into(), "c/d".into()]),
        ),
    ] {
        let value = json!({"fallbackModels": raw});
        let typed_input: SettingsInput = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(typed_input.fallback_models, expected);
        fs::write(&path, stringify(&value)).unwrap();
        for source in [ConfigLayerSource::User, ConfigLayerSource::Managed] {
            let layer = ConfigLayer::load_file(source, &path, LayerLoadMode::default_for(source))
                .unwrap()
                .unwrap();
            let merged = ConfigLayers::new().with_layer(layer).resolve().unwrap();
            assert_eq!(merged.diagnostics().len(), 1);
            let diagnostic = &merged.diagnostics()[0];
            assert_eq!(diagnostic.severity, Severity::Warning);
            assert_eq!(diagnostic.key_path, expected_path);
            assert_eq!(diagnostic.code, "invalid-type");
            assert_eq!(
                merged.to_settings().fallback_models.unwrap_or_default(),
                expected.clone().unwrap_or_default()
            );
        }
    }
}

#[test]
fn model_setting_accessors_apply_defaults_and_parse_values() {
    let dir = tempfile::tempdir().unwrap();
    let defaults = manager(dir.path(), json!({}));
    assert!(defaults.get_fallback_models().is_empty());
    assert!(!defaults.get_fast_mode());
    assert!(!defaults.get_fast_mode_per_session_opt_in());
    assert_eq!(defaults.get_text_verbosity(), None);
    assert!(defaults.get_always_thinking_enabled());

    for level in [
        TextVerbosity::Low,
        TextVerbosity::Medium,
        TextVerbosity::High,
    ] {
        let configured = manager(
            dir.path(),
            json!({
                "fastMode": true,
                "fastModePerSessionOptIn": true,
                "textVerbosity": level.as_str(),
                "alwaysThinkingEnabled": false
            }),
        );
        assert!(configured.get_fast_mode());
        assert!(configured.get_fast_mode_per_session_opt_in());
        assert_eq!(configured.get_text_verbosity(), Some(level));
        assert!(!configured.get_always_thinking_enabled());
    }
    let invalid = manager(dir.path(), json!({"textVerbosity": "verbose"}));
    assert_eq!(invalid.get_text_verbosity(), None);
    let resolved = invalid.resolved();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_eq!(resolved.diagnostics()[0].key_path, "textVerbosity");
    assert_eq!(resolved.diagnostics()[0].severity, Severity::Warning);
}

struct Runtime(Model);

#[async_trait]
impl ModelResolverRuntime for Runtime {
    fn get_models(&self) -> Vec<Model> {
        vec![self.0.clone()]
    }

    fn get_model(&self, provider: &str, id: &str) -> Option<Model> {
        (self.0.provider == provider && self.0.id == id).then(|| self.0.clone())
    }

    fn has_configured_auth(&self, provider: &str) -> bool {
        self.0.provider == provider
    }

    fn get_available_snapshot(&self) -> Vec<Model> {
        self.get_models()
    }

    async fn get_available(
        &self,
        _provider: Option<&str>,
        _options: AuthOperationOptions,
    ) -> Result<Vec<Model>, AuthError> {
        Ok(self.get_models())
    }
}

#[tokio::test]
async fn resolver_default_matches_session_default() {
    use ModelThinkingLevel::{High, Low, Medium, Off};

    let ordinary = model("test-provider", "ordinary");
    let mut required = model("test-provider", "thinking-required");
    required.thinking_level_map = Some([(Off, None), (ModelThinkingLevel::Minimal, None)].into());
    for (raw, model, level, warns) in [
        (json!({}), &ordinary, Medium, false),
        (
            json!({"alwaysThinkingEnabled": false}),
            &ordinary,
            Off,
            false,
        ),
        (
            json!({"alwaysThinkingEnabled": false}),
            &required,
            Low,
            true,
        ),
        (
            json!({"alwaysThinkingEnabled": false, "thinkingBudgets": {"low": 400}}),
            &required,
            Medium,
            false,
        ),
        (
            json!({"alwaysThinkingEnabled": false, "thinkingBudgets": {"xhigh": 400}}),
            &ordinary,
            Medium,
            false,
        ),
        (
            json!({"alwaysThinkingEnabled": false, "thinkingBudgets": {"max": 400}}),
            &ordinary,
            Medium,
            false,
        ),
        (
            json!({"alwaysThinkingEnabled": false, "thinkingBudgets": {"low": 0, "xhigh": 0, "max": 0}}),
            &ordinary,
            Off,
            false,
        ),
        (
            json!({"alwaysThinkingEnabled": false, "defaultThinkingLevel": "high"}),
            &required,
            High,
            false,
        ),
    ] {
        let settings = serde_json::from_value(raw).unwrap();
        let expected = effective_default_thinking_level(&settings, Some(model));
        assert_eq!(expected.0, level);
        assert_eq!(expected.1.is_some(), warns);
        let runtime = Runtime(model.clone());
        let scoped = [ScopedModel {
            model: model.clone(),
            thinking_level: None,
        }];
        let options = FindInitialModelOptions {
            scoped_models: &scoped,
            is_continuing: false,
            default_provider: Some(&model.provider),
            default_model_id: Some(&model.id),
            default_thinking_level: None,
            model_thinking_levels: None,
            model_runtime: &runtime,
        };
        for options in [
            options.clone(),
            FindInitialModelOptions {
                is_continuing: true,
                ..options.clone()
            },
            FindInitialModelOptions {
                is_continuing: true,
                default_provider: None,
                default_model_id: None,
                ..options
            },
        ] {
            let result = find_initial_model_with_settings(&options, &settings).await;
            assert_eq!(result.model.as_ref(), Some(model));
            assert_eq!((result.thinking_level, result.fallback_message), expected);
        }
    }
}
