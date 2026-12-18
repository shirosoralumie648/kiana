use super::*;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

#[tokio::test]
async fn credential_changes_restore_the_right_cache_and_supersede_pending_responses() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    write_models(
        dir.path(),
        json!({"fixture": {
            "baseUrl":server.uri(), "api":"openai-completions", "apiKey":"original-credential"
        }}),
    );
    let rt = Arc::new(runtime(dir.path()).await);
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer original-credential"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"original"}]})))
        .expect(1)
        .mount(&server)
        .await;
    rt.discover_models("fixture").await.unwrap();
    assert!(rt.get_model("fixture", "original").is_some());
    server.reset().await;
    rt.set_runtime_api_key("fixture", "temporary-credential", Default::default())
        .await
        .unwrap();
    assert!(rt.get_model("fixture", "original").is_none());
    assert!(!rt.has_account_catalog("fixture"));
    assert!(server.received_requests().await.unwrap().is_empty());

    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer temporary-credential"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data":[{"id":"temporary"}]}))
                .set_delay(Duration::from_millis(1500)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let pending = {
        let rt = Arc::clone(&rt);
        tokio::spawn(async move { rt.discover_models("fixture").await })
    };
    timeout(Duration::from_secs(4), async {
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("request started");
    timeout(
        Duration::from_secs(1),
        rt.remove_runtime_api_key("fixture", Default::default()),
    )
    .await
    .expect("local credential synchronization must not wait for the network")
    .unwrap();
    assert!(rt.gateway_model_info("fixture", "original").unwrap().cached);
    assert_eq!(
        pending.await.unwrap().unwrap_err(),
        DiscoveryError::Superseded
    );
    assert!(rt.get_model("fixture", "temporary").is_none());
    assert!(rt.get_model("fixture", "original").is_some());
    rt.set_runtime_api_key("fixture", "temporary-credential", Default::default())
        .await
        .unwrap();
    assert!(rt.get_model("fixture", "original").is_none());
    assert!(
        rt.gateway_model_info("fixture", "temporary")
            .unwrap()
            .cached
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn openrouter_uses_bearer_auth_and_preserves_per_model_message_routes() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = kiana_ai::providers::openrouter::openrouter_provider();
    let native = provider
        .get_models()
        .into_iter()
        .find(|m| m.api == "anthropic-messages")
        .expect("Messages seed");
    write_models(
        dir.path(),
        json!({"openrouter": {
            "baseUrl":server.uri(), "apiKey":"route-key"
        }}),
    );
    Mock::given(method("GET"))
        .and(path("/v1/models/user"))
        .and(header("authorization", "Bearer route-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[
            {"id":native.id},{"id":"another/brand-new-model"}
        ]})))
        .expect(1)
        .mount(&server)
        .await;
    let rt = runtime(dir.path()).await;
    let reports = rt
        .discover_configured_models(Some(&["openrouter".into()]), true)
        .await;
    assert_eq!(reports[0].count, 2, "{reports:?}");
    let messages = rt.get_model("openrouter", &native.id).unwrap();
    assert_eq!(messages.api, "anthropic-messages");
    assert_eq!(messages.base_url, server.uri());
    let chat = rt
        .get_model("openrouter", "another/brand-new-model")
        .unwrap();
    assert_eq!(chat.api, "openai-completions");
    assert_eq!(chat.base_url, format!("{}/v1", server.uri()));
}
