use crate::model_runtime as harness;

use std::fs;

use harness::{Harness, local_refresh};
use kiana_ai::api::simple_options::resolve_sampling_params;
use kiana_ai::models::get_supported_thinking_levels;
use kiana_ai::types::{ModelThinkingLevel, ThinkingLevel};
use kiana_config::models::config_file::ModelConfig;
use serde_json::{Value, json};

const SEED_ID: &str = "claude-sonnet-4-6";

#[tokio::test]
async fn two_field_patch_preserves_seed_metadata_and_reports_only_bad_entries() {
    let baseline = Harness::new();
    let (_, baseline) = baseline.registry().await;
    let mut expected = baseline.find("anthropic", SEED_ID).expect("seed model");

    let harness = Harness::new();
    harness.write_providers(json!({
        "anthropic": { "models": {
            (SEED_ID): {
                "mode": "override",
                "contextWindow": 242_000,
                "thinking": { "budgets": {
                    "minimal": 1025, "low": 2049, "medium": 8193,
                    "high": 16385, "xhigh": 32769, "max": 65537
                } }
            },
            "bad-model": { "mode": "define", "api": "anthropic-messages", "baseUrl": "https://example.test", "contextWindow": -1 },
            "good-model": { "mode": "define", "api": "anthropic-messages", "baseUrl": "https://local.example.test" }
        } },
        "openai": { "headers": { "bad-header": 2 } },
        "local": { "models": [
            { "id": "missing-endpoint", "api": "openai-completions" },
            { "id": "minimal", "mode": "define", "api": "openai-completions", "baseUrl": "http://127.0.0.1:1234/v1" }
        ] }
    }));

    let (_, registry) = harness.registry().await;
    let mut seed = registry.find("anthropic", SEED_ID).expect("patched seed");
    let budgets = seed.thinking_budgets().expect("six configured budgets");
    for (level, value) in [
        (ThinkingLevel::Minimal, 1025),
        (ThinkingLevel::Low, 2049),
        (ThinkingLevel::Medium, 8193),
        (ThinkingLevel::High, 16385),
        (ThinkingLevel::Xhigh, 32769),
        (ThinkingLevel::Max, 65537),
    ] {
        assert_eq!(budgets.for_level(level), Some(value));
    }
    let original_compat = expected.compat.as_ref().and_then(Value::as_object);
    let compat = seed.compat.as_mut().and_then(Value::as_object_mut).unwrap();
    compat.shift_remove("thinkingBudgets");
    if compat.is_empty() && original_compat.is_none() {
        seed.compat = None;
    }
    expected.context_window = Some(242_000);
    assert_eq!(seed, expected);
    assert!(registry.find("anthropic", "good-model").is_some());
    assert!(registry.find("anthropic", "bad-model").is_none());
    let minimal = registry
        .find("local", "minimal")
        .expect("minimal definition");
    assert_eq!(minimal.context_window, Some(128_000));
    assert_eq!(minimal.max_tokens, Some(16_384));
    assert_eq!(
        baseline
            .get_all()
            .into_iter()
            .filter(|model| model.provider == "openai")
            .collect::<Vec<_>>(),
        registry
            .get_all()
            .into_iter()
            .filter(|model| model.provider == "openai")
            .collect::<Vec<_>>(),
    );
    let warnings = registry.model_config_diagnostics();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|warning| warning.file == harness.models_json_path)
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.model_id.as_deref() == Some("bad-model")
                && warning.message.contains("contextWindow"))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.provider_id.as_deref() == Some("openai")
                && warning.model_id.is_none()
                && warning.message.contains("headers"))
    );
    assert!(warnings.iter().any(
        |warning| warning.model_id.as_deref() == Some("missing-endpoint")
            && warning.location.ends_with("models[0]")
            && warning.message.contains("baseUrl")
    ));
}

fn write_drop_in(directory: &std::path::Path, name: &str, providers: Value) {
    fs::write(
        directory.join(name),
        kiana_json::stringify(&json!({ "providers": providers })),
    )
    .expect("write drop-in");
}

#[tokio::test]
async fn sorted_drop_ins_merge_independent_fields_and_refresh_from_disk() {
    let harness = Harness::new();
    harness.write_providers(json!({ "local": {
        "models": [{ "id": "chat", "mode": "define", "api": "openai-completions",
            "baseUrl": "https://original.example.test/v1",
            "headers": { "X-Mode": "definition", "X-Original": "keep" },
            "vendor_object": { "keep": true }
        }]
    }}));
    let directory = harness.dir().join("models.d");
    fs::create_dir(&directory).unwrap();
    write_drop_in(
        &directory,
        "30-final.json",
        json!({ "local": { "models": { "chat": {
            "mode": "override", "baseUrl": "https://final.example.test/v1", "maxTokens": 7000,
            "cost": { "output": 3.0 }, "headers": { "X-Mode": "final" },
            "thinkingBudgets": { "max": 6000 }, "extraBody": {"vendor_options": {"final": true }}
        }}}}),
    );
    write_drop_in(
        &directory,
        "10-first.json",
        json!({ "local": { "models": { "chat": {
            "mode": "override", "contextWindow": 65536, "maxTokens": 5000,
            "cost": { "input": 1.5 }, "headers": { "X-Mode": "first", "X-First": "keep" },
            "thinking": { "supportedLevels": ["off", "high", "xhigh", "max"],
                "budgets": { "high": 2000, "xhigh": 4000 },
                "wireMapping": { "style": "effort_and_budget", "levelValues": { "xhigh": "extreme" } }
            },
            "compat": { "supportsStore": false, "extraBody": {"vendor_options": {"first": true }} }
        }}}}),
    );
    fs::write(directory.join("20-broken.json"), "{ invalid").unwrap();
    fs::write(directory.join("99-ignored.txt"), "{ invalid").unwrap();
    write_drop_in(
        &directory,
        "40-invalid.json",
        json!({ "local": { "models": { "chat": {
            "mode": "override", "contextWindow": 12, "thinkingBudgets": { "xhigh": "bad" }
        }}}}),
    );

    let (runtime, registry) = harness.registry().await;
    let model = registry.find("local", "chat").expect("configured model");
    assert_eq!(model.base_url, "https://final.example.test/v1");
    assert_eq!(model.context_window, Some(65536));
    assert_eq!(model.max_tokens, Some(7000));
    assert_eq!(model.cost.input, 1.5);
    assert_eq!(model.cost.output, 3.0);
    let compat = model.compat.as_ref().expect("compat");
    assert_eq!(compat["supportsStore"], false);
    assert_eq!(compat["supportsReasoningEffort"], true);
    assert_eq!(compat["supportsThinkingTokenBudget"], true);
    let budgets = model.thinking_budgets().unwrap();
    assert_eq!(
        (budgets.high, budgets.xhigh, budgets.max),
        (Some(2000), Some(4000), Some(6000))
    );
    assert_eq!(
        model.thinking_level_map.as_ref().unwrap()[&ModelThinkingLevel::Xhigh].as_deref(),
        Some("extreme")
    );
    assert!(
        !model
            .thinking_level_map
            .as_ref()
            .unwrap()
            .contains_key(&ModelThinkingLevel::Off)
    );
    assert_eq!(
        get_supported_thinking_levels(&model),
        [
            ModelThinkingLevel::Off,
            ModelThinkingLevel::High,
            ModelThinkingLevel::Xhigh,
            ModelThinkingLevel::Max,
        ]
    );
    let params = resolve_sampling_params(&model, ModelThinkingLevel::Xhigh, None).unwrap();
    assert_eq!(params["vendor_object"], json!({ "keep": true }));
    assert_eq!(
        params["vendor_options"],
        json!({ "first": true, "final": true })
    );
    let headers = runtime
        .get_compatibility_request_config(&model)
        .unwrap()
        .headers
        .unwrap();
    assert_eq!(headers["X-Mode"].as_deref(), Some("final"));
    assert_eq!(headers["X-Original"].as_deref(), Some("keep"));
    assert_eq!(headers["X-First"].as_deref(), Some("keep"));
    let warnings = registry.model_config_diagnostics();
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].file.ends_with("20-broken.json"));
    assert!(warnings[1].file.ends_with("40-invalid.json"));

    fs::remove_file(directory.join("20-broken.json")).unwrap();
    fs::remove_file(directory.join("30-final.json")).unwrap();
    local_refresh(&runtime)
        .await
        .expect("refresh reads overlays again");
    let model = registry
        .find("local", "chat")
        .expect("model survived reload");
    assert_eq!(model.max_tokens, Some(5000));
    assert_eq!(model.base_url, "https://original.example.test/v1");
    assert_eq!(registry.model_config_diagnostics().len(), 1);
}

#[tokio::test]
async fn drop_ins_load_without_the_primary_file_and_strict_load_stays_single_file() {
    let harness = Harness::new();
    let directory = harness.dir().join("models.d");
    fs::create_dir(&directory).unwrap();
    write_drop_in(
        &directory,
        "10-extra.json",
        json!({ "local": {
            "models": { "extra": { "mode": "define", "api": "openai-completions", "baseUrl": "https://example.test" } }
        }}),
    );

    let path = harness.models_path_string();
    assert!(
        ModelConfig::load(Some(&path))
            .await
            .get_provider_ids()
            .is_empty()
    );
    assert_eq!(
        ModelConfig::load_overlays(Some(&path))
            .await
            .get_provider_ids(),
        ["local"]
    );
    let (_, registry) = harness.registry().await;
    assert!(registry.find("local", "extra").is_some());
}

async fn auto_choice(providers: Value) -> kiana_config::models::resolver::InitialModelResult {
    use kiana_config::models::resolver::{FindInitialModelOptions, find_initial_model};
    let harness = Harness::new();
    harness.write_providers(providers);
    let runtime = harness.create().await;
    find_initial_model(&FindInitialModelOptions {
        scoped_models: &[],
        is_continuing: false,
        default_provider: None,
        default_model_id: None,
        default_thinking_level: None,
        model_thinking_levels: None,
        model_runtime: runtime.as_ref(),
    })
    .await
}

#[tokio::test]
async fn private_definitions_keep_file_order_even_without_window_metadata() {
    for ids in [vec!["z"], vec!["z", "a"], vec!["a", "z"]] {
        let models: Vec<_> = ids.iter().map(|id| json!({"id":id})).collect();
        let result = auto_choice(json!({"my-gateway":{
            "api":"openai-completions", "baseUrl":"https://example.invalid/v1",
            "apiKey":"fixture-test", "models":models
        }}))
        .await;
        assert_eq!(result.model.unwrap().id, ids[0]);
        if ids.len() > 1 {
            let notice = result.fallback_message.unwrap();
            assert!(notice.contains(&format!("用的是 {}", ids[0])) && notice.contains("/model"));
        }
    }
}

#[tokio::test]
async fn explicitly_configured_openai_endpoint_keeps_recommendation() {
    let result = auto_choice(json!({"openai":{
        "baseUrl":"https://example.invalid/v1", "apiKey":"fixture-test"
    }}))
    .await;
    let selected = result.model.unwrap();
    assert_eq!(selected.id, "gpt-5.5");
    assert_eq!(selected.base_url, "https://example.invalid/v1");
}
