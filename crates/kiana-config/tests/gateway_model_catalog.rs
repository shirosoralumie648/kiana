use std::path::Path;

use kiana_ai::types::ModelThinkingLevel;
use kiana_config::models::remote_catalog::{DiscoveryError, ModelCatalogSource, preflight_model};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
