//! Temporary keys and loopback responses only. Every cache read replays
//! the same verification that runs on newly downloaded bytes.
use super::*;
use crate::models::{
    config_file::{ModelsJsonModel, ModelsJsonProvider},
    remote_catalog::CatalogMetadata,
};
use ed25519_dalek::{Signer, SigningKey};
use kiana_ai::types::{AnyModel, Model};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

fn signed(version: i64, data: &Value) -> (wire::Envelope, String) {
    let bytes = kiana_json::stringify_native(data);
    let payload = kiana_json::stringify_native(&json!({"kind":"kiana.model-catalog.v1","schema":1,
        "version":version,"bytes":bytes.len(),"sha256":sha(bytes.as_bytes()),"legacy":{}}));
    let signature = hex::encode(
        SigningKey::from_bytes(&[39; 32])
            .sign(payload.as_bytes())
            .to_bytes(),
    );
    (wire::Envelope { payload, signature }, bytes)
}

fn key() -> String {
    hex::encode(SigningKey::from_bytes(&[39; 32]).verifying_key().as_bytes())
}

fn sample(version: i64, window: u64) -> Value {
    let mut stamps = json!({});
    for field in [
        "contextWindow",
        "maxTokens",
        "input",
        "reasoning",
        "tools",
        "thinkingLevels",
        "cost.input",
        "cost.output",
        "cost.cacheRead",
        "cost.cacheWrite",
    ] {
        stamps[field] = json!({"source":"official","updatedAt":version});
    }
    json!({"schema":1,"version":version,"providers":{"native":{
        "example":{"contextWindow":window,"maxTokens":4096,"reasoning":true,
        "input":["text","image"],"tools":true,"thinkingLevels":["off","high"],
        "cost":{"input":2.0,"output":3.0,"cacheRead":1.0,"cacheWrite":0.0},"sources":stamps}}}})
}

async fn serve(server: &MockServer, version: i64, window: u64, tamper: &str) {
    server.reset().await;
    let (mut envelope, mut body) = signed(version, &sample(version, window));
    let hash = sha(body.as_bytes());
    if tamper == "signature" {
        envelope.payload.push(' ');
    }
    if tamper == "data" {
        body = body.replace(&window.to_string(), "55555");
    }
    Mock::given(method("GET"))
        .and(path("/api/models/catalog/manifest.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v1\"")
                .set_body_json(&envelope),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/models/catalog/{hash}.json")))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn signatures_etags_and_rollback_survive_an_offline_restart() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("models.json");
    let open = || PublicCatalog::new(server.uri(), &key(), store.to_str(), 100);
    let first = open();
    serve(&server, 100, 50000, "").await;
    assert!(!first.refresh(false).await);
    let conflict = first.info("private", "example").unwrap();
    assert!(conflict.version.is_none());
    assert!(conflict.warning.unwrap().contains("同版本"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let first = open();
    serve(&server, 101, 50000, "").await;
    assert!(first.refresh(false).await);
    let second = open();
    assert!(second.info("private", "example").unwrap().cached);
    assert!(!second.refresh(false).await);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("cookie"));
    }
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/api/models/catalog/manifest.json"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    assert!(!second.refresh(true).await);
    assert!(second.info("private", "example").unwrap().warning.is_none());
    server.verify().await;
    for (version, kind, reason) in [
        (102, "signature", "签名"),
        (102, "data", "摘要"),
        (99, "", "旧版"),
        (101, "", "同版本"),
    ] {
        serve(&server, version, 60000, kind).await;
        assert!(!second.refresh(true).await);
        let view = second.info("private", "example").unwrap();
        assert!(
            view.cached && view.warning.unwrap().contains(reason),
            "{view:?}"
        );
        assert_eq!(view.version, Some(101));
        assert_eq!(
            open().info("private", "example").unwrap().version,
            Some(101)
        );
        if kind != "data" {
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }
    serve(&server, 103, 70000, "").await;
    assert!(second.refresh(true).await);
    assert_eq!(
        open().info("private", "example").unwrap().version,
        Some(103)
    );
    let ep = first.endpoint.as_ref().unwrap();
    let old = first.state().record.clone().unwrap();
    let path = ep.path.as_deref().unwrap();
    assert!(old.save(path, &ep.key, ep.builtin).is_err());
    let mut bytes = std::fs::read(path).unwrap();
    *bytes.last_mut().unwrap() = b'?';
    std::fs::write(path, bytes).unwrap();
    let corrupt = open().info("private", "example").unwrap();
    assert!(corrupt.warning.is_some() && corrupt.version.is_none());
}

#[tokio::test]
async fn signed_fields_fill_sparse_listings_without_replacing_user_or_account_authority() {
    let server = MockServer::start().await;
    let catalog = PublicCatalog::new(server.uri(), &key(), None, 100);
    serve(&server, 101, 200_000, "").await;
    assert!(catalog.refresh(false).await);
    let original = Model {
        provider: "private".into(),
        id: "example".into(),
        api: "openai-responses".into(),
        base_url: "http://127.0.0.1:1234/v1".into(),
        context_window: Some(8192),
        ..Default::default()
    };
    let mut models = vec![AnyModel::Chat(original.clone())];
    let incoming = HashMap::from([(
        "example".into(),
        CatalogMetadata {
            max_tokens: Some(777),
            tools: Some(false),
            ..Default::default()
        },
    )]);
    let overlay = catalog.overlay(Some(&incoming)).unwrap();
    overlay.apply(&mut models, None);
    assert_eq!(models.len(), 1);
    let mut result = models[0].model().clone();
    assert_eq!(result.context_window, Some(200_000));
    assert_eq!(result.max_tokens, Some(777));
    assert_eq!(result.api, original.api);
    assert_eq!(result.base_url, original.base_url);
    assert_eq!(result.headers, original.headers);
    assert_eq!(result.cost.input, 2.0);
    assert_eq!(result.compat.as_ref().unwrap()["supportsTools"], false);
    result.context_window = Some(55555);
    let mut defined = vec![AnyModel::Chat(result)];
    let config = ModelsJsonProvider {
        models: Some(vec![ModelsJsonModel {
            id: "example".into(),
            context_window: Some(55555.0),
            ..Default::default()
        }]),
        ..Default::default()
    };
    overlay.apply(&mut defined, Some(&config));
    assert_eq!(defined[0].model().context_window, Some(55555));
    let mut empty = vec![];
    overlay.apply(&mut empty, None);
    assert!(empty.is_empty());
}

#[test]
fn ambiguous_names_and_operational_fields_never_enter_the_overlay() {
    let key = SigningKey::from_bytes(&[39; 32]).verifying_key();
    let parse = |data: &Value| {
        let (envelope, body) = signed(101, data);
        let stamp = envelope.verify(&key).unwrap();
        wire::Snapshot::parse(&stamp, body.as_bytes())
    };
    let mut data = sample(101, 20000);
    data["providers"]["second"] = data["providers"]["native"].clone();
    let snapshot = parse(&data).unwrap();
    assert!(snapshot.lookup("third", "example").is_none());
    assert!(snapshot.lookup("native", "example").is_some());
    assert!(snapshot.lookup("third", "native/example").is_some());
    for field in ["api", "headers", "baseUrl", "compat", "auth", "command"] {
        let mut invalid = data.clone();
        invalid["providers"]["second"]["example"][field] = json!("unexpected");
        assert!(parse(&invalid).is_err());
    }
    data["version"] = json!(107);
    assert!(parse(&data).is_err());
}

#[tokio::test]
async fn a_redirect_or_invalid_key_cannot_send_a_request_to_another_origin() {
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    let bad = PublicCatalog::new(server.uri(), "invalid", None, 100);
    assert!(!bad.refresh(true).await);
    assert!(server.received_requests().await.unwrap().is_empty());
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", other.uri()))
        .mount(&server)
        .await;
    let catalog = PublicCatalog::new(server.uri(), &key(), None, 100);
    assert!(!catalog.refresh(true).await);
    assert!(
        catalog
            .info("private", "example")
            .unwrap()
            .warning
            .is_some()
    );
    assert!(other.received_requests().await.unwrap().is_empty());
}
