#[path = "gateway_model_catalog/accounts.rs"]
mod accounts;

use std::path::Path;

use kiana_ai::types::{ModelThinkingLevel, ModelType};
use kiana_config::models::remote_catalog::{DiscoveryError, ModelCatalogSource, preflight_model};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn initial_choice(
    runtime: &ModelRuntime,
    provider: &str,
) -> kiana_config::models::resolver::InitialModelResult {
    use kiana_config::models::resolver::{FindInitialModelOptions, find_initial_model};
    find_initial_model(&FindInitialModelOptions {
        scoped_models: &[],
        is_continuing: false,
        default_provider: Some(provider),
        default_model_id: None,
        default_thinking_level: None,
        model_thinking_levels: None,
        model_runtime: runtime,
    })
    .await
}

async fn runtime(dir: &Path) -> ModelRuntime {
    ModelRuntime::create(CreateModelRuntimeOptions {
        auth_path: Some(dir.join("auth.json").display().to_string()),
        models_path: ModelsPathOption::Path(dir.join("models.json").display().to_string()),
        ..CreateModelRuntimeOptions::default()
    })
    .await
    .expect("create runtime")
}

fn write_models(dir: &Path, providers: Value) {
    std::fs::write(
        dir.join("models.json"),
        kiana_json::stringify(&json!({"providers":providers})),
    )
    .expect("write models.json");
}

#[tokio::test]
async fn gateway_catalog_sends_etag_and_restores_patched_models_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let gateway = json!({
        "baseUrl": server.uri(),
        "api": "openai-completions",
        "discoverModels": true,
        "apiKey": "fixture-secret",
        "models": {"chat": {"mode":"override", "contextWindow":32000}}
    });
    write_models(dir.path(), json!({"gateway":gateway}));
    let first_runtime = runtime(dir.path()).await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer fixture-secret"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"catalog-1\"")
                .set_body_json(json!({"data":[
                    {"id":"chat", "display_name":"Chat", "context_window":16000},
                    {"id":"other", "name":"echo fixture-secret"}, {"id":3}, {"id":"chat"},
                    {"id":"echo-fixture-secret"}
                ]})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let discovered = first_runtime.discover_models("gateway").await.unwrap();
    assert_eq!(discovered.models.len(), 2);
    assert_eq!(discovered.models[1].model().name, "other");
    assert!(discovered.fetched_at > 0);
    assert_eq!(discovered.etag.as_deref(), Some("\"catalog-1\""));
    assert!(!discovered.offline);
    assert_eq!(
        first_runtime.model_catalog_source("gateway", "chat"),
        ModelCatalogSource::Override
    );
    assert_eq!(
        first_runtime.model_catalog_source("gateway", "other"),
        ModelCatalogSource::Discovered
    );
    let model = first_runtime.get_model("gateway", "chat").unwrap();
    assert_eq!(model.context_window, Some(32_000));
    assert_eq!(model.base_url, format!("{}/v1", server.uri()));
    let cache = std::fs::read_to_string(dir.path().join("models-store.json")).unwrap();
    assert!(cache.contains("fetched_at"));
    assert!(!cache.contains("fixture-secret"));
    server.verify().await;
    server.reset().await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("if-none-match", "\"catalog-1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let unchanged = first_runtime.discover_models("gateway").await.unwrap();
    assert_eq!(unchanged.fetched_at, discovered.fetched_at);
    assert!(!unchanged.offline);
    server.verify().await;
    server.reset().await;

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let restarted = runtime(dir.path()).await;
    assert_eq!(
        restarted
            .get_model("gateway", "chat")
            .unwrap()
            .context_window,
        Some(32_000)
    );
    let offline = restarted.discover_models("gateway").await.unwrap();
    assert!(offline.offline);
    assert_eq!(offline.models, discovered.models);
    assert_eq!(offline.fetched_at, discovered.fetched_at);
    assert!(
        offline
            .warnings
            .iter()
            .any(|warning| warning.contains("503"))
    );

    let mut different_endpoint = gateway;
    different_endpoint["baseUrl"] = json!(format!("{}/different/v1", server.uri()));
    write_models(dir.path(), json!({"gateway":different_endpoint}));
    restarted
        .refresh(kiana_ai::models::ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(restarted.get_model("gateway", "chat").is_none());
    assert_eq!(
        restarted.discover_models("gateway").await.unwrap_err(),
        DiscoveryError::Status(404)
    );
}

#[tokio::test]
async fn discovers_native_gateway_lists_and_validates_unauthenticated_streams() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({
            "anthropic-gateway": {"baseUrl":format!("{}/anthropic", server.uri()), "api":"anthropic-messages", "apiKey":"fixture-anthropic"},
            "google-gateway": {"baseUrl":format!("{}/google", server.uri()), "api":"google-genai", "apiKey":"fixture-google"},
            "local": {"baseUrl":server.uri(), "api":"openai-completions", "auth":{"kind":"none"}}
        }),
    );
    Mock::given(method("GET"))
        .and(path("/anthropic/v1/models"))
        .and(query_param_is_missing("after_id"))
        .and(header("x-api-key", "fixture-anthropic"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({"data":[{"id":"claude-test", "display_name":"Claude Test"}], "has_more":true, "last_id":"claude-test"}),
            ),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/anthropic/v1/models"))
        .and(query_param("after_id", "claude-test"))
        .and(header("x-api-key", "fixture-anthropic"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"claude-next"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/google/v1beta/models"))
        .and(query_param_is_missing("pageToken"))
        .and(header("x-goog-api-key", "fixture-google"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models":[
            {"name":"models/gemini-test", "displayName":"Gemini Test", "inputTokenLimit":32000, "supportedGenerationMethods":["generateContent"]},
            {"name":"models/embedding-test", "supportedGenerationMethods":["embedContent"]}
        ], "nextPageToken": "gemini-page-2"}))).expect(1).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/google/v1beta/models"))
        .and(query_param("pageToken", "gemini-page-2"))
        .and(header("x-goog-api-key", "fixture-google"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"models":[{"name":"models/gemini-next"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"chat"}]})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST")).and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(concat!(
            "data: {\"id\":\"test\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"test\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ), "text/event-stream")).expect(2).mount(&server).await;

    let runtime = runtime(dir.path()).await;
    runtime.discover_models("anthropic-gateway").await.unwrap();
    let anthropic = runtime
        .get_model("anthropic-gateway", "claude-test")
        .unwrap();
    assert_eq!(anthropic.name, "Claude Test");
    assert_eq!(anthropic.base_url, format!("{}/anthropic", server.uri()));
    assert!(
        runtime
            .get_model("anthropic-gateway", "claude-next")
            .is_some()
    );
    runtime.discover_models("google-gateway").await.unwrap();
    assert_eq!(
        runtime
            .get_model("google-gateway", "gemini-test")
            .unwrap()
            .context_window,
        Some(32_000)
    );
    assert!(
        runtime
            .get_model("google-gateway", "embedding-test")
            .is_none()
    );
    assert!(runtime.get_model("google-gateway", "gemini-next").is_some());
    runtime.discover_models("local").await.unwrap();
    let model = runtime.get_model("local", "chat").unwrap();
    let success = preflight_model(&runtime, &model, ModelThinkingLevel::Off, false).await;
    assert!(success.ok, "{success:?}");
    let failed = preflight_model(&runtime, &model, ModelThinkingLevel::Off, true).await;
    assert!(!failed.ok);
    assert!(failed.error.unwrap().contains("tool call"));
    for request in server.received_requests().await.unwrap() {
        if matches!(request.url.path(), "/v1/models" | "/v1/chat/completions") {
            assert!(!request.headers.contains_key("authorization"));
        }
    }
}

#[tokio::test]
async fn rotating_gateway_credentials_or_tenant_cannot_reuse_a_private_listing_or_etag() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let configure = |key: &str, tenant: &str| {
        write_models(
            dir.path(),
            json!({"gateway":{
                "baseUrl":server.uri(), "api":"openai-completions", "discoverModels":true,
                "apiKey":key, "headers":{"X-Tenant":tenant}
            }}),
        )
    };
    configure("private-key-alpha", "tenant-alpha");
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer private-key-alpha"))
        .and(header("x-tenant", "tenant-alpha"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "alpha-listing")
                .set_body_json(json!({"data":[{"id":"only-alpha"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let first = runtime(dir.path()).await;
    first.discover_models("gateway").await.unwrap();
    assert!(first.get_model("gateway", "only-alpha").is_some());
    server.verify().await;
    server.reset().await;
    let cache = std::fs::read_to_string(dir.path().join("models-store.json")).unwrap();
    assert!(!cache.contains("private-key-alpha") && !cache.contains("tenant-alpha"));
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    for (key, tenant) in [
        ("private-key-beta", "tenant-alpha"),
        ("private-key-alpha", "tenant-beta"),
    ] {
        configure(key, tenant);
        let next = runtime(dir.path()).await;
        assert!(next.get_model("gateway", "only-alpha").is_none());
        assert_eq!(
            next.discover_models("gateway").await.unwrap_err(),
            DiscoveryError::Status(503)
        );
    }
    for request in server.received_requests().await.unwrap() {
        assert!(!request.headers.contains_key("if-none-match"));
    }
    configure("private-key-alpha", "tenant-alpha");
    let original = runtime(dir.path()).await;
    assert!(original.get_model("gateway", "only-alpha").is_some());
    server.reset().await;
    Mock::given(method("GET"))
        .and(header("if-none-match", "alpha-listing"))
        .respond_with(ResponseTemplate::new(403))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        original.discover_models("gateway").await.unwrap_err(),
        DiscoveryError::Status(403)
    );
    assert!(original.get_model("gateway", "only-alpha").is_none());
    let after_denial = runtime(dir.path()).await;
    assert!(after_denial.get_model("gateway", "only-alpha").is_none());
}

#[tokio::test]
async fn account_catalog_replaces_seed_even_when_empty_and_respects_explicit_models() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({
            "openai": {
                "baseUrl":server.uri(), "api":"openai-completions", "apiKey":"fixture-test",
                "models": {
                    "my-private": {"mode":"define","contextWindow":10000,"maxTokens":4000},
                    "listed": {"mode":"override","contextWindow":64000, "thinking":{"supportedLevels":["off","high"]}}
                }
            }
        }),
    );
    let initial = runtime(dir.path()).await;
    let visible = |rt: &ModelRuntime| {
        rt.get_available_snapshot()
            .into_iter()
            .filter(|m| m.provider == "openai")
            .map(|m| m.id)
            .collect::<Vec<_>>()
    };
    assert!(visible(&initial).len() > 1);
    let ids = ["openai".to_owned()];
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer fixture-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[
            {"id":"listed","context_window":128000,"api":"openai-responses",
             "supported_reasoning_efforts":["low","high","max"]},
            {"id":"retired","lifecycle":"retired"}
        ]})))
        .expect(1)
        .mount(&server)
        .await;
    let report = initial.discover_configured_models(Some(&ids), false).await;
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].warning, None);
    assert_eq!(report[0].count, 1);
    assert!(
        initial
            .discover_configured_models(Some(&ids), false)
            .await
            .is_empty()
    );
    assert_eq!(visible(&initial), ["listed", "my-private"]);
    assert_eq!(
        initial_choice(&initial, "openai").await.model.unwrap().id,
        "my-private"
    );
    let listed = initial.get_model("openai", "listed").unwrap();
    assert_eq!(listed.api, "openai-completions");
    assert_eq!(listed.context_window, Some(64000));
    assert_eq!(
        kiana_ai::models::get_supported_thinking_levels(&listed),
        [ModelThinkingLevel::Off, ModelThinkingLevel::High]
    );
    let info = initial.gateway_model_info("openai", "listed").unwrap();
    assert!(!info.cached);
    let declared = info.declared.unwrap();
    assert_eq!(declared.context_window, Some(128000));
    assert_eq!(declared.thinking_levels.unwrap().len(), 3);
    let restored = runtime(dir.path()).await;
    assert_eq!(visible(&restored), visible(&initial));
    assert!(
        restored
            .gateway_model_info("openai", "listed")
            .unwrap()
            .cached
    );
    assert!(restored.get_model("openai", "retired").is_none());
    server.verify().await;
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[]})))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        initial.discover_configured_models(Some(&ids), true).await[0].count,
        0
    );
    assert_eq!(visible(&initial), ["my-private"]);
    let available = initial
        .get_available(Some("openai"), Default::default())
        .await
        .unwrap();
    assert_eq!(available.len(), 1);
    assert_eq!(visible(&runtime(dir.path()).await), ["my-private"]);
}

#[tokio::test]
async fn sparse_and_rich_model_descriptions_are_distinct_and_cannot_supply_request_secrets() {
    use kiana_ai::types::ModelInputModality;
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({
            "gateway": {"baseUrl":server.uri(),"auth":{"kind":"none"},
                "models":{"native":{"mode":"override","api":"openai-responses",
                    "capabilities":{"tools":true,"vision":true}}}},
            "disabled": {"baseUrl":server.uri(),"api":"openai-completions","discoverModels":false,"auth":{"kind":"none"}}
        }),
    );
    Mock::given(method("GET")).and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[
            {"id":"qwen3-sparse"},
            {"id":"rich","context_length":98000, "architecture":{"input_modalities":["text","image"]},
                "top_provider":{"max_completion_tokens":3000}, "supported_parameters":["tools","reasoning"],
                "supported_endpoints":["/v1/responses"], "reasoning_efforts":["high","low","bad","low"],
                "headers":{"X-Token":"do-not-cache"}, "baseUrl":"https://do-not-cache.invalid",
                "compat":{"extraBody":{"evil":true}}},
            {"id":"off","capabilities":{"reasoning":false,"vision":false},"thinking_levels":["high"],
                "api":"do-not-cache","max_tokens":0},
            {"id":"native","capabilities":{"thinking":{"supported":true,"types":{"disabled":{"supported":true}}},
            "effort":{"supported":true,"max":{"supported":false},"high":{"supported":true},"medium":true}},
            "max_input_tokens":100000,"max_tokens":7000}
        ]}))).expect(1).mount(&server).await;
    let rt = runtime(dir.path()).await;
    assert!(server.received_requests().await.unwrap().is_empty());
    let providers = ["gateway".into(), "disabled".into()];
    let reports = rt.discover_configured_models(Some(&providers), false).await;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].count, 4);
    let model = |id: &str| rt.get_model("gateway", id).unwrap();
    assert_eq!(model("qwen3-sparse").reasoning, None);
    assert_eq!(model("qwen3-sparse").context_window, None);
    let choice = initial_choice(&rt, "gateway").await;
    assert!(choice.model.is_none());
    let hint = choice.fallback_message.unwrap();
    assert!(
        hint.contains("4 个可用模型") && hint.contains("--model") && hint.contains("/model"),
        "{hint}"
    );
    let facts = rt
        .gateway_model_info("gateway", "qwen3-sparse")
        .unwrap()
        .declared
        .unwrap();
    assert_eq!(facts.context_window, None);
    assert_eq!(facts.thinking_levels, None);
    let rich = model("rich");
    assert_eq!(rich.context_window, Some(98000));
    assert_eq!(rich.max_tokens, Some(3000));
    assert_eq!(rich.api, "openai-responses");
    assert_eq!(rich.base_url, format!("{}/v1", server.uri()));
    assert!(rich.headers.is_none());
    assert!(rich.input.contains(&ModelInputModality::Image));
    assert_eq!(
        rt.gateway_model_info("gateway", "rich")
            .unwrap()
            .declared
            .unwrap()
            .tools,
        Some(true)
    );
    assert_eq!(
        kiana_ai::models::get_supported_thinking_levels(&rich),
        [ModelThinkingLevel::Low, ModelThinkingLevel::High]
    );
    let native = model("native");
    let profile = rt.model_profile(&native);
    assert_eq!(native.api, "openai-responses");
    assert_eq!(profile.tools, Some(true));
    assert!(profile.image_input);
    assert_eq!(model("off").reasoning, Some(false));
    assert_eq!(model("off").api, "openai-completions");
    assert_eq!(
        kiana_ai::models::get_supported_thinking_levels(&model("native")),
        [
            ModelThinkingLevel::Off,
            ModelThinkingLevel::Medium,
            ModelThinkingLevel::High
        ]
    );
    let cache = std::fs::read_to_string(dir.path().join("models-store.json")).unwrap();
    assert!(!cache.contains("do-not-cache") && !cache.contains("evil"));
    let restored = runtime(dir.path()).await;
    assert_eq!(restored.get_model("gateway", "rich").unwrap(), rich);
    assert_eq!(
        restored.discover_models("disabled").await.unwrap_err(),
        DiscoveryError::Disabled
    );
}

#[tokio::test]
async fn response_evidence_is_local_to_the_route_and_never_overwrites_declared_limits() {
    use kiana_ai::types::{AssistantMessage, StopReason, Usage};
    let dir = tempfile::tempdir().unwrap();
    write_models(
        dir.path(),
        json!({"gateway":{
            "baseUrl":"http://127.0.0.1:9089/v1", "api":"openai-completions",
            "auth":{"kind":"none"}, "discoverModels":false,
            "models":{"demo":{"mode":"define","contextWindow":32768,"maxTokens":2048,"reasoning":false}}
        }}),
    );
    let rt = runtime(dir.path()).await;
    let model = rt.get_model("gateway", "demo").unwrap();
    let mut message = AssistantMessage {
        model: model.id.clone(),
        provider: model.provider.clone(),
        api: model.api.clone(),
        usage: Usage {
            input: 90,
            cache_read: 9,
            cache_write: 1,
            output: 18,
            reasoning: Some(5),
            ..Default::default()
        },
        stop_reason: StopReason::Error,
        thinking_level: Some(ModelThinkingLevel::High),
        ..Default::default()
    };
    rt.observe_model_response(&model, &message);
    message.stop_reason = StopReason::Aborted;
    rt.observe_model_response(&model, &message);
    assert!(rt.model_observations(&model).is_none());
    message.stop_reason = StopReason::Stop;
    rt.observe_model_response(&model, &message);
    message.usage = Usage::default();
    rt.observe_model_response(&model, &message);
    let mut other = model.clone();
    other.api = "openai-responses".to_owned();
    rt.observe_model_response(&other, &message);
    assert!(rt.model_observations(&other).is_none());
    let observed = rt.model_observations(&model).unwrap();
    assert_eq!(observed.successes, 2);
    assert_eq!(observed.max_observed_input, Some(100));
    assert_eq!(observed.max_observed_output, Some(18));
    assert!(observed.reasoning_seen && !observed.tool_calls_seen);
    assert!(
        observed
            .requested_levels
            .contains(&ModelThinkingLevel::High)
    );
    assert_eq!(rt.get_model("gateway", "demo").unwrap(), model);
    assert_eq!(model.reasoning, Some(false));
    assert_eq!(model.context_window, Some(32768));
    rt.refresh(kiana_ai::models::ModelsRefreshOptions {
        allow_network: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(rt.model_observations(&model).is_none());
}

#[tokio::test]
async fn openrouter_uses_the_account_view_and_the_selected_route_limits() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({"openrouter": {
            "baseUrl": server.uri(), "api":"openai-completions", "apiKey":"test-key"
        }}),
    );
    Mock::given(method("GET"))
        .and(path("/v1/models/user"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[
            {"id":"example/embed","supported_endpoints":["/v1/embeddings"]},
            {"id":"example/image","architecture":{"output_modalities":["image"]}},
            {"id":"example/chat","context_length":131072,"top_provider":{
                "context_length":65536, "max_completion_tokens":2048
            },"pricing":{"prompt":"0.000002","completion":"0.000008"}}
        ]})))
        .expect(1)
        .mount(&server)
        .await;
    let rt = runtime(dir.path()).await;
    let listing = rt.discover_models("openrouter").await.unwrap();
    assert_eq!(listing.models.len(), 1);
    let chat = rt.get_model("openrouter", "example/chat").unwrap();
    assert_eq!(chat.context_window, Some(65536));
    assert_eq!(chat.max_tokens, Some(2048));
    assert_eq!(chat.cost.input, 2.0);
    assert_eq!(chat.cost.output, 8.0);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn account_catalog_keeps_same_named_chat_and_classifier_models() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({"openai": {
            "baseUrl": server.uri(), "api": "openai-completions", "apiKey": "fixture-test"
        }}),
    );
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer fixture-test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"gpt-6-luna"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let rt = runtime(dir.path()).await;
    let ids = ["openai".to_owned()];
    let reports = rt.discover_configured_models(Some(&ids), false).await;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].provider, "openai");
    assert_eq!(reports[0].warning, None);
    assert_eq!(reports[0].count, 2);

    let chat = rt.get_model("openai", "gpt-6-luna").expect("chat luna");
    assert_eq!(chat.model_type, None);
    assert_eq!(chat.reasoning, Some(true));
    assert_eq!(chat.api, "openai-completions");
    assert_eq!(
        chat.thinking_level_map
            .as_ref()
            .and_then(|map| map.get(&ModelThinkingLevel::High))
            .cloned()
            .flatten()
            .as_deref(),
        Some("high")
    );
    let classifier = rt
        .get_model_of_type(ModelType::Classifier, "openai", "gpt-6-luna")
        .expect("classifier luna");
    assert_eq!(classifier.model_type, Some(ModelType::Classifier));
    assert_eq!(classifier.api, "openai-decisions");
    assert!(
        rt.get_model_of_type(ModelType::Chat, "openai", "gpt-6-luna")
            .is_some()
    );
    let all = rt.get_all_models(Some("openai"));
    assert!(
        all.iter()
            .any(|model| model.model_type() == ModelType::Chat && model.model().id == "gpt-6-luna")
    );
    assert!(all.iter().any(
        |model| model.model_type() == ModelType::Classifier && model.model().id == "gpt-6-luna"
    ));
}
