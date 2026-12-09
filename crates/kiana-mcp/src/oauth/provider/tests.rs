use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use crate::oauth::errors::OAuthFailure;
use crate::oauth::flow::CredentialKind;
use crate::oauth::types::{
    OAuthClientInformationMixed, OAuthClientMetadata, OAuthDiscoveryState, OAuthTokens,
};

use super::credentials::now_ms;
use super::{
    McpOAuthProvider, McpOAuthProviderOptions, McpOAuthState, McpOAuthStateStore,
    MemoryOAuthStateStore, OnRedirectFn,
};

fn no_redirect() -> OnRedirectFn {
    Arc::new(|_url| Box::pin(async { Ok(()) }))
}

fn options(
    server_url: &str,
    store: Option<Arc<dyn McpOAuthStateStore>>,
) -> McpOAuthProviderOptions {
    McpOAuthProviderOptions {
        server_url: server_url.to_owned(),
        redirect_url: "http://127.0.0.1/callback".to_owned(),
        client_metadata: OAuthClientMetadata::from_fields(
            json!({ "client_name": "test" })
                .as_object()
                .expect("object")
                .clone(),
        ),
        client_metadata_document: None,
        client_id: None,
        client_secret: None,
        store,
        on_redirect: no_redirect(),
    }
}

fn tokens(pairs: Value) -> OAuthTokens {
    OAuthTokens::from_fields(pairs.as_object().expect("object").clone())
}

#[test]
fn normalizes_the_server_url_and_client_metadata() {
    let provider =
        McpOAuthProvider::new(options("https://EXAMPLE.example:443/mcp", None)).expect("provider");
    assert_eq!(provider.server_url(), "https://example.example/mcp");
    let metadata = provider.client_metadata();
    assert_eq!(
        metadata.to_value(),
        json!({
            "client_name": "test",
            "redirect_uris": ["http://127.0.0.1/callback"],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        })
    );
    // 键序：原有键在前，默认值按书写顺序追加。
    assert_eq!(
        metadata.fields().keys().cloned().collect::<Vec<_>>(),
        vec![
            "client_name",
            "redirect_uris",
            "grant_types",
            "response_types",
            "token_endpoint_auth_method"
        ]
    );
}

#[test]
fn client_secret_post_is_the_default_auth_method_with_a_secret() {
    let mut options = options("https://example.example/mcp", None);
    options.client_secret = Some("secret".to_owned());
    let provider = McpOAuthProvider::new(options).expect("provider");
    assert_eq!(
        provider.client_metadata().token_endpoint_auth_method(),
        Some("client_secret_post")
    );
}

#[test]
fn an_invalid_server_url_is_a_type_error() {
    let secret = "oauth-provider-token";
    let error = McpOAuthProvider::new(options(&format!("not a url?token={secret}"), None))
        .expect_err("invalid URL");
    assert_eq!(error.name(), "TypeError");
    let message = error.message();
    assert!(message.contains("MCP server URL"));
    assert!(message.contains("Supply a complete HTTPS URL"));
    assert!(!message.contains(secret));
}

#[tokio::test]
async fn explicit_client_metadata_fields_are_kept() {
    let mut options = options("https://example.example/mcp", None);
    options.client_metadata = OAuthClientMetadata::from_fields(
        json!({
            "redirect_uris": ["https://app.example/cb"],
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "client_secret_basic",
        })
        .as_object()
        .expect("object")
        .clone(),
    );
    let provider = McpOAuthProvider::new(options).expect("provider");
    assert_eq!(
        provider.client_metadata().to_value(),
        json!({
            "redirect_uris": ["https://app.example/cb"],
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "client_secret_basic",
        })
    );
}

#[tokio::test]
async fn the_state_is_generated_once_and_persisted() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let provider =
        McpOAuthProvider::new(options("https://example.example/mcp", Some(store.clone())))
            .expect("provider");
    let first = provider.state().await.expect("state");
    assert_eq!(first.len(), 64);
    assert!(
        first
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
    );
    assert_eq!(provider.state().await.expect("state"), first);
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(stored.oauth_state.as_deref(), Some(first.as_str()));
}

#[tokio::test]
async fn configured_clients_are_immutable() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let mut options = options("https://example.example/mcp", Some(store.clone()));
    options.client_id = Some("configured".to_owned());
    options.client_secret = Some("secret".to_owned());
    let provider = McpOAuthProvider::new(options).expect("provider");
    assert_eq!(
        provider
            .client_information()
            .await
            .expect("client")
            .map(|client| client.to_value()),
        Some(json!({ "client_id": "configured", "client_secret": "secret" }))
    );
    provider
        .save_client_information(&OAuthClientInformationMixed::from_fields(
            json!({ "client_id": "saved" })
                .as_object()
                .expect("object")
                .clone(),
        ))
        .await
        .expect("save");
    assert_eq!(
        provider
            .client_information()
            .await
            .expect("client")
            .map(|client| client.to_value()),
        Some(json!({ "client_id": "configured", "client_secret": "secret" }))
    );
    assert!(store.load().await.expect("load").is_none());
}

#[tokio::test]
async fn credentials_are_bound_to_the_server_url() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let first = McpOAuthProvider::new(options("https://one.example/mcp", Some(store.clone())))
        .expect("provider");
    first
        .save_tokens(&tokens(
            json!({ "access_token": "secret", "token_type": "Bearer" }),
        ))
        .await
        .expect("save");
    assert_eq!(
        first
            .tokens()
            .await
            .expect("tokens")
            .and_then(|tokens| tokens.access_token().map(str::to_owned)),
        Some("secret".to_owned())
    );
    let second = McpOAuthProvider::new(options("https://two.example/mcp", Some(store.clone())))
        .expect("provider");
    assert!(second.tokens().await.expect("tokens").is_none());
    // 第二个 provider 的写不会把第一个的凭据带过去。
    assert_eq!(
        store.load().await.expect("load").expect("state").server_url,
        "https://one.example/mcp"
    );
}

/// 保存一次令牌并取回持久化的 `tokensExpireAt`。
async fn save_and_read_expire_at(
    provider: &McpOAuthProvider,
    store: &MemoryOAuthStateStore,
    expires_in: Value,
) -> Option<f64> {
    provider
        .save_tokens(&tokens(json!({
            "access_token": "a",
            "token_type": "Bearer",
            "expires_in": expires_in,
        })))
        .await
        .expect("save");
    store
        .load()
        .await
        .expect("load")
        .expect("state")
        .tokens_expire_at
}

#[tokio::test]
async fn tokens_expire_at_follows_js_expires_in_coercion() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let provider =
        McpOAuthProvider::new(options("https://example.example/mcp", Some(store.clone())))
            .expect("provider");

    // 数字：`Date.now() + expires_in * 1000`。
    let before = now_ms();
    let expire_at = save_and_read_expire_at(&provider, &store, json!(3600))
        .await
        .expect("tokensExpireAt");
    assert!(expire_at >= before + 3_600_000.0);
    assert!(expire_at <= now_ms() + 3_600_000.0);

    // `null` 走 `Number(null) === 0`，得到 `Date.now()`（TS 同样写数字，不删除键）。
    let before = now_ms();
    let expire_at = save_and_read_expire_at(&provider, &store, Value::Null)
        .await
        .expect("tokensExpireAt");
    assert!(expire_at >= before);
    assert!(expire_at <= now_ms());

    // 数字字符串 `Number("3600") === 3600`。
    let before = now_ms();
    let expire_at = save_and_read_expire_at(&provider, &store, json!("3600"))
        .await
        .expect("tokensExpireAt");
    assert!(expire_at >= before + 3_600_000.0);
    assert!(expire_at <= now_ms() + 3_600_000.0);

    // 布尔：`true` → 1 秒，`false` → 0。
    let before = now_ms();
    let expire_at = save_and_read_expire_at(&provider, &store, json!(true))
        .await
        .expect("tokensExpireAt");
    assert!(expire_at >= before + 1_000.0);
    assert!(expire_at <= now_ms() + 1_000.0);
    let before = now_ms();
    let expire_at = save_and_read_expire_at(&provider, &store, json!(false))
        .await
        .expect("tokensExpireAt");
    assert!(expire_at >= before);
    assert!(expire_at <= now_ms());

    // 无法转换 → `NaN`；`JSON.stringify` 把它写成 `null`。
    let expire_at = save_and_read_expire_at(&provider, &store, json!("abc"))
        .await
        .expect("tokensExpireAt");
    assert!(expire_at.is_nan());
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(
        serde_json::to_value(&stored).expect("serialize")["tokensExpireAt"],
        Value::Null
    );

    // 只有属性缺省（`undefined`）才删除 `tokensExpireAt`。
    provider
        .save_tokens(&tokens(
            json!({ "access_token": "b", "token_type": "Bearer" }),
        ))
        .await
        .expect("save");
    assert!(
        store
            .load()
            .await
            .expect("load")
            .expect("state")
            .tokens_expire_at
            .is_none()
    );
}

#[tokio::test]
async fn invalidate_credentials_clears_the_expected_parts() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let provider =
        McpOAuthProvider::new(options("https://example.example/mcp", Some(store.clone())))
            .expect("provider");
    provider
        .save_client_information(&OAuthClientInformationMixed::from_fields(
            json!({ "client_id": "client" })
                .as_object()
                .expect("object")
                .clone(),
        ))
        .await
        .expect("save");
    provider
        .save_tokens(&tokens(
            json!({ "access_token": "a", "token_type": "Bearer", "expires_in": 3600 }),
        ))
        .await
        .expect("save");
    provider.save_code_verifier("verifier").await.expect("save");
    provider.state().await.expect("state");
    provider
        .save_discovery_state(&OAuthDiscoveryState {
            authorization_server_url: "https://example.example".to_owned(),
            ..OAuthDiscoveryState::default()
        })
        .await
        .expect("save");

    provider
        .invalidate_credentials(CredentialKind::Tokens)
        .await
        .expect("invalidate");
    let state = store.load().await.expect("load").expect("state");
    assert!(state.tokens.is_none());
    assert!(state.tokens_expire_at.is_none());
    assert!(state.client_information.is_some());
    assert!(state.code_verifier.is_some());
    assert!(state.discovery.is_some());
    assert!(state.oauth_state.is_some());

    provider
        .invalidate_credentials(CredentialKind::All)
        .await
        .expect("invalidate");
    let state = store.load().await.expect("load").expect("state");
    assert!(state.client_information.is_none());
    assert!(state.tokens.is_none());
    assert!(state.tokens_expire_at.is_none());
    assert!(state.code_verifier.is_none());
    assert!(state.discovery.is_none());
    assert!(state.oauth_state.is_none());
    assert_eq!(state.server_url, "https://example.example/mcp");
}

#[tokio::test]
async fn a_missing_code_verifier_is_an_error() {
    let provider =
        McpOAuthProvider::new(options("https://example.example/mcp", None)).expect("provider");
    let error = provider
        .code_verifier()
        .await
        .expect_err("missing verifier");
    assert_eq!(error.name(), "Error");
    assert_eq!(error.message(), "No OAuth PKCE code verifier is stored");
}

#[tokio::test]
async fn a_failed_write_allows_later_reads_and_writes() {
    struct FailingStore {
        saves: Mutex<u32>,
        value: MemoryOAuthStateStore,
    }

    #[async_trait]
    impl McpOAuthStateStore for FailingStore {
        async fn load(&self) -> Result<Option<McpOAuthState>, OAuthFailure> {
            self.value.load().await
        }

        async fn save(&self, state: McpOAuthState) -> Result<(), OAuthFailure> {
            {
                let mut saves = self.saves.lock().expect("lock");
                *saves += 1;
                if *saves == 1 {
                    return Err(OAuthFailure::error("disk full"));
                }
            }
            self.value.save(state).await
        }
    }

    let store = Arc::new(FailingStore {
        saves: Mutex::new(0),
        value: MemoryOAuthStateStore::new(),
    });
    let provider = McpOAuthProvider::new(options(
        "https://example.example/mcp",
        Some(store.clone() as Arc<dyn McpOAuthStateStore>),
    ))
    .expect("provider");
    let error = provider
        .save_code_verifier("first")
        .await
        .expect_err("first save fails");
    assert_eq!(error.message(), "disk full");
    assert!(provider.tokens().await.expect("later read").is_none());
    provider
        .save_code_verifier("second")
        .await
        .expect("later write succeeds");
    assert_eq!(
        provider.code_verifier().await.expect("saved verifier"),
        "second"
    );
    assert_eq!(*store.saves.lock().expect("lock"), 2);
}

#[tokio::test]
async fn memory_store_deep_clones_on_load_and_save() {
    let store = MemoryOAuthStateStore::new();
    let mut state = McpOAuthState::new("https://example.example/mcp");
    state.oauth_state = Some("first".to_owned());
    store.save(state).await.expect("save");

    let mut loaded = store.load().await.expect("load").expect("state");
    loaded.oauth_state = Some("mutated".to_owned());
    // 修改返回值不影响存储（structuredClone）。
    assert_eq!(
        store
            .load()
            .await
            .expect("load")
            .expect("state")
            .oauth_state
            .as_deref(),
        Some("first")
    );
}

#[test]
fn state_serializes_with_camel_case_and_omits_missing_fields() {
    let mut state = McpOAuthState::new("https://example.example/mcp");
    state.tokens_expire_at = Some(1_700_000_000_000.0);
    let value = serde_json::to_value(&state).expect("serialize");
    assert_eq!(
        value,
        json!({
            "serverUrl": "https://example.example/mcp",
            "tokensExpireAt": 1_700_000_000_000i64,
        })
    );
    // 整数样式：文本里不能出现 `.0`。
    let text = kiana_json::js_object::stringify(&value);
    assert_eq!(
        text,
        r#"{"serverUrl":"https://example.example/mcp","tokensExpireAt":1700000000000}"#
    );
    let round_trip: McpOAuthState = serde_json::from_value(value).expect("deserialize");
    assert_eq!(round_trip, state);
}

#[tokio::test]
async fn unknown_state_fields_survive_read_modify_write() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    // TS 的 `{...value}` 会把 mcp-auth.json 里的未知键原样带进下一次写入。
    store
        .save(
            serde_json::from_value(json!({
                "serverUrl": "https://example.example/mcp",
                "extraField": { "a": 1 },
                "note": "hi",
            }))
            .expect("state"),
        )
        .await
        .expect("save");
    let provider = McpOAuthProvider::new(options(
        "https://example.example/mcp",
        Some(store.clone() as Arc<dyn McpOAuthStateStore>),
    ))
    .expect("provider");

    provider.save_code_verifier("v").await.expect("save");
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(
        stored.extra,
        json!({ "extraField": { "a": 1 }, "note": "hi" })
            .as_object()
            .expect("object")
            .clone()
    );
    let value = serde_json::to_value(&stored).expect("serialize");
    assert_eq!(
        value,
        json!({
            "serverUrl": "https://example.example/mcp",
            "extraField": { "a": 1 },
            "note": "hi",
            "codeVerifier": "v",
        })
    );
    // 未知键保持原位，新键追加到末尾。
    assert_eq!(
        object_keys(&value),
        vec!["serverUrl", "extraField", "note", "codeVerifier"]
    );

    provider
        .save_tokens(&tokens(
            json!({ "access_token": "a", "token_type": "Bearer" }),
        ))
        .await
        .expect("save");
    let value =
        serde_json::to_value(store.load().await.expect("load").expect("state")).expect("serialize");
    assert_eq!(
        object_keys(&value),
        vec!["serverUrl", "extraField", "note", "codeVerifier", "tokens"]
    );
}

#[tokio::test]
async fn deleted_keys_are_appended_again_at_the_end() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    let provider = McpOAuthProvider::new(options(
        "https://example.example/mcp",
        Some(store.clone() as Arc<dyn McpOAuthStateStore>),
    ))
    .expect("provider");
    provider
        .save_client_information(&client(json!({ "client_id": "c" })))
        .await
        .expect("save");
    provider
        .save_tokens(&tokens(
            json!({ "access_token": "a", "token_type": "Bearer", "expires_in": 60 }),
        ))
        .await
        .expect("save");
    assert_eq!(
        object_keys(
            &serde_json::to_value(store.load().await.expect("load").expect("state"))
                .expect("serialize")
        ),
        vec!["serverUrl", "clientInformation", "tokens", "tokensExpireAt"]
    );
    provider
        .invalidate_credentials(CredentialKind::Tokens)
        .await
        .expect("invalidate");
    provider.save_code_verifier("v").await.expect("save");
    provider
        .save_tokens(&tokens(
            json!({ "access_token": "b", "token_type": "Bearer", "expires_in": 60 }),
        ))
        .await
        .expect("save");
    // `delete` 之后再添加的键追加到末尾（TS 的对象插入历史）。
    assert_eq!(
        object_keys(
            &serde_json::to_value(store.load().await.expect("load").expect("state"))
                .expect("serialize")
        ),
        vec![
            "serverUrl",
            "clientInformation",
            "codeVerifier",
            "tokens",
            "tokensExpireAt"
        ]
    );
}

/// `tests/fixtures/oauth_provider_state_golden.json`：TS 参照实现（Node 26）在同一操作序列
/// 下的输出快照；随机 `oauthState` 与时刻相关的 `tokensExpireAt` 已归一化为占位符。
const GOLDEN: &str = include_str!("../../../tests/fixtures/oauth_provider_state_golden.json");

/// 把持久化状态序列化成 JS 对象形状，随机/时刻值替换为占位符。
fn normalized(state: &McpOAuthState) -> Value {
    let mut value = serde_json::to_value(state).expect("serialize");
    let fields = value.as_object_mut().expect("object");
    if fields.contains_key("oauthState") {
        fields.insert("oauthState".to_owned(), Value::String("<state>".to_owned()));
    }
    if fields.contains_key("tokensExpireAt") {
        fields.insert(
            "tokensExpireAt".to_owned(),
            Value::String("<tokensExpireAt>".to_owned()),
        );
    }
    value
}

/// 序列化后的键序（`Object.keys()` 顺序，TS 的插入历史）。
fn object_keys(value: &Value) -> Vec<String> {
    value.as_object().expect("object").keys().cloned().collect()
}

/// 快照里的 `*Keys` 数组（生成时按 TS 的插入历史）。
fn golden_keys(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("keys")
        .iter()
        .map(|key| key.as_str().expect("key").to_owned())
        .collect()
}

fn client(pairs: Value) -> OAuthClientInformationMixed {
    OAuthClientInformationMixed::from_fields(pairs.as_object().expect("object").clone())
}

#[tokio::test]
async fn matches_the_typescript_provider_golden() {
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden fixture");

    let store = Arc::new(MemoryOAuthStateStore::new());
    let provider = McpOAuthProvider::new(McpOAuthProviderOptions {
        server_url: "https://EXAMPLE.example:443/mcp".to_owned(),
        redirect_url: "http://127.0.0.1:1234/callback".to_owned(),
        client_metadata: OAuthClientMetadata::from_fields(
            json!({ "client_name": "test" })
                .as_object()
                .expect("object")
                .clone(),
        ),
        client_metadata_document: None,
        client_id: None,
        client_secret: None,
        store: Some(store.clone() as Arc<dyn McpOAuthStateStore>),
        on_redirect: no_redirect(),
    })
    .expect("provider");

    assert_eq!(
        provider.server_url(),
        golden["serverUrl"].as_str().expect("serverUrl")
    );
    assert_eq!(
        provider.redirect_url(),
        golden["redirectUrl"].as_str().expect("redirectUrl")
    );
    assert_eq!(
        provider.client_metadata().to_value(),
        golden["clientMetadata"]
    );
    assert_eq!(
        json!(
            provider
                .client_metadata()
                .fields()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        ),
        golden["clientMetadataKeys"]
    );
    let error = provider
        .code_verifier()
        .await
        .expect_err("missing verifier");
    assert_eq!(
        error.message(),
        golden["codeVerifierError"].as_str().expect("message")
    );

    provider
        .save_client_information(&client(json!({ "client_id": "c", "client_secret": "s" })))
        .await
        .expect("save client");
    provider
        .save_code_verifier("verifier")
        .await
        .expect("save verifier");
    let state = provider.state().await.expect("state");
    assert_eq!(
        state.len() as u64,
        golden["stateLength"].as_u64().expect("stateLength")
    );
    assert_eq!(
        state
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch)),
        golden["stateIsLowerHex"]
            .as_bool()
            .expect("stateIsLowerHex")
    );
    assert_eq!(provider.state().await.expect("state again"), state);
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(normalized(&stored), golden["afterClientAndVerifier"]);
    // 键序 = 插入历史（saveClientInformation → saveCodeVerifier → state）。
    assert_eq!(
        object_keys(&normalized(&stored)),
        object_keys(&golden["afterClientAndVerifier"])
    );

    provider
        .save_tokens(&tokens(json!({
            "access_token": "a",
            "token_type": "Bearer",
            "expires_in": 3600,
        })))
        .await
        .expect("save tokens");
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(
        object_keys(&serde_json::to_value(&stored).expect("serialize")),
        golden_keys(&golden["afterTokensKeys"])
    );
    assert!(stored.tokens_expire_at.expect("tokensExpireAt").fract() == 0.0);
    assert_eq!(normalized(&stored), golden["afterTokens"]);
    assert_eq!(
        provider
            .tokens()
            .await
            .expect("tokens")
            .map(|value| value.to_value()),
        Some(golden["afterTokens"]["tokens"].clone())
    );
    assert_eq!(
        provider
            .client_information()
            .await
            .expect("client")
            .map(|value| value.to_value()),
        Some(golden["afterTokens"]["clientInformation"].clone())
    );

    provider
        .save_discovery_state(&OAuthDiscoveryState {
            authorization_server_url: "https://example.example".to_owned(),
            ..OAuthDiscoveryState::default()
        })
        .await
        .expect("save discovery");
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(
        object_keys(&serde_json::to_value(&stored).expect("serialize")),
        golden_keys(&golden["afterDiscoveryKeys"])
    );

    provider
        .invalidate_credentials(CredentialKind::Tokens)
        .await
        .expect("invalidate tokens");
    let stored = store.load().await.expect("load").expect("state");
    assert_eq!(
        object_keys(&serde_json::to_value(&stored).expect("serialize")),
        golden_keys(&golden["afterInvalidateTokensKeys"])
    );
    assert_eq!(normalized(&stored), golden["afterInvalidateTokens"]);

    provider
        .invalidate_credentials(CredentialKind::All)
        .await
        .expect("invalidate all");
    let cleared = store.load().await.expect("load").expect("state");
    assert_eq!(normalized(&cleared), golden["afterInvalidateAll"]);
    // `all` 之后只剩 `serverUrl`（键序也只剩它）。
    assert_eq!(
        object_keys(&normalized(&cleared)),
        object_keys(&golden["afterInvalidateAll"])
    );

    // 配置的客户端不可被 store 覆盖。
    let configured = McpOAuthProvider::new(McpOAuthProviderOptions {
        server_url: "https://EXAMPLE.example:443/mcp".to_owned(),
        redirect_url: "http://127.0.0.1:1234/callback".to_owned(),
        client_metadata: OAuthClientMetadata::from_fields(
            json!({ "client_name": "test" })
                .as_object()
                .expect("object")
                .clone(),
        ),
        client_metadata_document: None,
        client_id: Some("client".to_owned()),
        client_secret: Some("secret".to_owned()),
        store: Some(Arc::new(MemoryOAuthStateStore::new()) as Arc<dyn McpOAuthStateStore>),
        on_redirect: no_redirect(),
    })
    .expect("provider");
    assert_eq!(
        configured
            .client_information()
            .await
            .expect("client")
            .map(|value| value.to_value()),
        Some(golden["configuredClient"].clone())
    );
    configured
        .save_client_information(&client(json!({ "client_id": "other" })))
        .await
        .expect("save client");
    assert_eq!(
        configured
            .client_information()
            .await
            .expect("client")
            .map(|value| value.to_value()),
        Some(golden["configuredClientAfterSave"].clone())
    );

    // 只有 secret：默认 token_endpoint_auth_method 为 client_secret_post。
    let mut secret_only_options = options("https://example.example/mcp", None);
    secret_only_options.client_metadata = OAuthClientMetadata::from_fields(Map::new());
    secret_only_options.client_secret = Some("secret".to_owned());
    let secret_only = McpOAuthProvider::new(secret_only_options).expect("provider");
    assert_eq!(
        secret_only.client_metadata().to_value(),
        golden["secretOnlyMetadata"]
    );
    assert_eq!(
        json!(
            secret_only
                .client_metadata()
                .fields()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        ),
        golden["secretOnlyMetadataKeys"]
    );

    // 显式元数据原样保留。
    let mut explicit_options = options("https://example.example/mcp", None);
    explicit_options.client_metadata = OAuthClientMetadata::from_fields(
        json!({
            "redirect_uris": ["https://app.example/cb"],
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "client_secret_basic",
        })
        .as_object()
        .expect("object")
        .clone(),
    );
    let explicit = McpOAuthProvider::new(explicit_options).expect("provider");
    assert_eq!(
        explicit.client_metadata().to_value(),
        golden["explicitMetadata"]
    );
    assert_eq!(
        json!(
            explicit
                .client_metadata()
                .fields()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        ),
        golden["explicitMetadataKeys"]
    );

    // 非法 URL 抛 TypeError("Invalid URL")。
    let mut invalid_options = options("not a url", None);
    invalid_options.redirect_url = "x".to_owned();
    let error = McpOAuthProvider::new(invalid_options).expect_err("invalid URL");
    assert_eq!(
        error.name(),
        golden["invalidUrl"]["name"].as_str().expect("name")
    );
    assert_eq!(
        error.message(),
        golden["invalidUrl"]["message"].as_str().expect("message")
    );

    // 写链毒化：第一次 save 失败后，后续写入与读取都以同一错误失败。
    struct FailingStore {
        saves: Mutex<u32>,
    }

    #[async_trait]
    impl McpOAuthStateStore for FailingStore {
        async fn load(&self) -> Result<Option<McpOAuthState>, OAuthFailure> {
            Ok(None)
        }

        async fn save(&self, _state: McpOAuthState) -> Result<(), OAuthFailure> {
            let mut saves = self.saves.lock().expect("lock");
            *saves += 1;
            if *saves == 1 {
                return Err(OAuthFailure::error("disk full"));
            }
            Ok(())
        }
    }

    let failing = Arc::new(FailingStore {
        saves: Mutex::new(0),
    });
    let mut poison_options = options(
        "https://example.example/mcp",
        Some(failing.clone() as Arc<dyn McpOAuthStateStore>),
    );
    poison_options.client_metadata = OAuthClientMetadata::from_fields(Map::new());
    let provider = McpOAuthProvider::new(poison_options).expect("provider");
    // Transient store write errors must fail only the current call without permanently poisoning
    // subsequent saves or reads.
    let first_error = provider
        .save_code_verifier("v0")
        .await
        .expect_err("first transient save error");
    assert_eq!(first_error.message(), "disk full");
    provider
        .save_code_verifier("v1")
        .await
        .expect("subsequent save recovers");
    provider
        .save_code_verifier("v2")
        .await
        .expect("later save keeps working");
    assert_eq!(provider.tokens().await.expect("tokens load"), None);
    assert_eq!(*failing.saves.lock().expect("lock"), 3);
}

/// TS 的 `{...value}` 保留已知键的显式 `null`（消费者用 `!== undefined` 判断"有值"）。
#[tokio::test]
async fn explicit_nulls_survive_read_modify_write() {
    let store = Arc::new(MemoryOAuthStateStore::new());
    store
        .save(
            serde_json::from_value(json!({
                "serverUrl": "https://example.example/mcp",
                "clientInformation": null,
                "tokens": null,
                "tokensExpireAt": null,
                "oauthState": null,
                "discovery": null,
            }))
            .expect("state"),
        )
        .await
        .expect("save");
    let provider = McpOAuthProvider::new(options(
        "https://example.example/mcp",
        Some(store.clone() as Arc<dyn McpOAuthStateStore>),
    ))
    .expect("provider");

    provider.save_code_verifier("v").await.expect("save");
    let stored = store.load().await.expect("load").expect("state");
    // `tokensExpireAt: null` 不会被当成 `undefined`：它是"有值且已过期"。
    assert!(stored.tokens_expire_at.is_none());
    assert!(stored.is_explicit_null("tokensExpireAt"));
    let value = serde_json::to_value(&stored).expect("serialize");
    assert_eq!(
        value,
        json!({
            "serverUrl": "https://example.example/mcp",
            "clientInformation": null,
            "tokens": null,
            "tokensExpireAt": null,
            "oauthState": null,
            "discovery": null,
            "codeVerifier": "v",
        })
    );
    // codeVerifier 覆盖原来的 null，键序不变。
    assert_eq!(
        object_keys(&value),
        vec![
            "serverUrl",
            "clientInformation",
            "tokens",
            "tokensExpireAt",
            "oauthState",
            "discovery",
            "codeVerifier",
        ]
    );

    // `saveTokens` 没有 `expires_in` → `delete next.tokensExpireAt`（显式 null 也删掉）。
    provider
        .save_tokens(&tokens(
            json!({ "access_token": "a", "token_type": "Bearer" }),
        ))
        .await
        .expect("save");
    let value =
        serde_json::to_value(store.load().await.expect("load").expect("state")).expect("serialize");
    assert_eq!(value.get("tokensExpireAt"), None);
    assert_eq!(
        value["tokens"],
        json!({ "access_token": "a", "token_type": "Bearer" })
    );

    // `invalidateCredentials(All)` 删掉所有键（显式 null 也一并清掉）。
    provider
        .invalidate_credentials(CredentialKind::All)
        .await
        .expect("invalidate");
    let value =
        serde_json::to_value(store.load().await.expect("load").expect("state")).expect("serialize");
    assert_eq!(value, json!({ "serverUrl": "https://example.example/mcp" }));
}

/// TS 的浅拷贝保留 `discovery` 里未知的嵌套属性；`update` 不能把它们丢掉。
#[tokio::test]
async fn unknown_nested_discovery_fields_survive_read_modify_write() {
    let discovery = json!({
        "authorizationServerUrl": "https://auth.example",
        "extraTop": 1,
        "resourceMetadataUrl": "https://auth.example/rm",
        "authorizationServerMetadata": {
            "issuer": "https://auth.example",
            "extraNested": true,
        },
    });
    let store = Arc::new(MemoryOAuthStateStore::new());
    store
        .save(
            serde_json::from_value(json!({
                "serverUrl": "https://example.example/mcp",
                "discovery": discovery.clone(),
            }))
            .expect("state"),
        )
        .await
        .expect("save");
    let provider = McpOAuthProvider::new(options(
        "https://example.example/mcp",
        Some(store.clone() as Arc<dyn McpOAuthStateStore>),
    ))
    .expect("provider");

    provider.save_code_verifier("v").await.expect("save");
    let stored = store.load().await.expect("load").expect("state");
    // typed 视图只认识已知字段……
    assert_eq!(
        stored
            .discovery
            .as_ref()
            .map(|discovery| discovery.authorization_server_url.as_str()),
        Some("https://auth.example")
    );
    // ……但写回的 JSON 与读入时逐字一致（含未知的顶层/嵌套键与键序）。
    let value = serde_json::to_value(&stored).expect("serialize");
    assert_eq!(value["discovery"], discovery);
    assert_eq!(
        object_keys(&value["discovery"]),
        vec![
            "authorizationServerUrl",
            "extraTop",
            "resourceMetadataUrl",
            "authorizationServerMetadata",
        ]
    );
    assert_eq!(
        value["discovery"]["authorizationServerMetadata"]["extraNested"],
        json!(true)
    );

    // `saveDiscoveryState` 在 TS 里用新对象整体替换：旧对象的未知属性消失。
    provider
        .save_discovery_state(&OAuthDiscoveryState {
            authorization_server_url: "https://auth.example".to_owned(),
            ..OAuthDiscoveryState::default()
        })
        .await
        .expect("save discovery");
    let value =
        serde_json::to_value(store.load().await.expect("load").expect("state")).expect("serialize");
    assert_eq!(
        value["discovery"],
        json!({ "authorizationServerUrl": "https://auth.example" })
    );
}
