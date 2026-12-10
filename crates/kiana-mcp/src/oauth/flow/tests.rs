//! 使用请求和凭据存储替身验证 OAuth 协议及授权流程。
//! 覆盖协议兼容性、错误回退、并发刷新和取消行为。

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{
    FetchInit, FetchResponse, JsHeaders, McpFetch, McpTransportError, UnauthorizedContext,
};
use crate::oauth::discovery::js_url;
use crate::oauth::errors::OAuthFailure;
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformation, OAuthClientInformationMixed,
    OAuthClientMetadata, OAuthDiscoveryState, OAuthProtectedResourceMetadata, OAuthTokens,
    parse_authorization_server_metadata, parse_oauth_tokens,
};

use super::authorization::BASE64URL;
use super::*;

// -----------------------------------------------------------------------
// fetch 测试替身
// -----------------------------------------------------------------------

/// 一次被记录下来的请求（`FetchInit` 的可观察形态）。
#[derive(Debug, Clone)]
struct RecordedRequest {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedRequest {
    fn path(&self) -> String {
        Url::parse(&self.url)
            .map(|url| url.path().to_owned())
            .unwrap_or_default()
    }

    fn body_json(&self) -> Value {
        serde_json::from_str(&self.body).expect("JSON request body")
    }

    fn body_params(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(self.body.as_bytes())
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect()
    }

    fn param(&self, name: &str) -> Option<String> {
        self.body_params()
            .into_iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }
}

type Responder = dyn Fn(&RecordedRequest) -> (u16, String) + Send + Sync;

/// 按闭包应答并记录请求的 [`McpFetch`]。
struct MockFetch {
    requests: Arc<StdMutex<Vec<RecordedRequest>>>,
    respond: Arc<Responder>,
}

impl MockFetch {
    fn new(
        respond: impl Fn(&RecordedRequest) -> (u16, String) + Send + Sync + 'static,
    ) -> Arc<MockFetch> {
        Arc::new(MockFetch {
            requests: Arc::new(StdMutex::new(Vec::new())),
            respond: Arc::new(respond),
        })
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn urls(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .map(|request| request.url)
            .collect()
    }

    fn shared(self: &Arc<Self>) -> Arc<dyn McpFetch> {
        Arc::clone(self) as Arc<dyn McpFetch>
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl McpFetch for MockFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let recorded = RecordedRequest {
            url: url.as_str().to_owned(),
            method: init.method.as_str().to_owned(),
            headers: init
                .headers
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            body: init
                .body
                .as_ref()
                .map(|body| String::from_utf8_lossy(&body.to_bytes()).into_owned())
                .unwrap_or_default(),
        };
        let (status, text) = (self.respond)(&recorded);
        self.requests.lock().unwrap().push(recorded);
        Ok(FetchResponse::from_bytes(
            status,
            HeaderMap::new(),
            text.into_bytes(),
        ))
    }
}

/// 永不主动应答的 fetch：收到 signal 后报 `AbortError`（模拟被取消的网络请求）。
struct StallingFetch {
    urls: Arc<StdMutex<Vec<String>>>,
}

impl StallingFetch {
    fn new() -> Arc<StallingFetch> {
        Arc::new(StallingFetch {
            urls: Arc::new(StdMutex::new(Vec::new())),
        })
    }

    fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }

    fn shared(self: &Arc<Self>) -> Arc<dyn McpFetch> {
        Arc::clone(self) as Arc<dyn McpFetch>
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl McpFetch for StallingFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        self.urls.lock().unwrap().push(url.as_str().to_owned());
        match init.signal {
            Some(signal) => {
                signal.cancelled().await;
                Err(McpTransportError::aborted())
            }
            None => Ok(FetchResponse::from_bytes(404, HeaderMap::new(), Vec::new())),
        }
    }
}

/// 先睡一会儿再应答（并发刷新测试用）。
struct DelayedFetch {
    inner: Arc<MockFetch>,
    delay: Duration,
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl McpFetch for DelayedFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        tokio::time::sleep(self.delay).await;
        self.inner.fetch(url, init).await
    }
}

/// 记录请求后一直挂起，直到测试放行（模拟“刷新已发出、调用方却被丢弃”）。
struct GatedFetch {
    requests: Arc<StdMutex<Vec<RecordedRequest>>>,
    gate: Arc<tokio::sync::Semaphore>,
    status: u16,
    body: String,
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl McpFetch for GatedFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let recorded = RecordedRequest {
            url: url.as_str().to_owned(),
            method: init.method.as_str().to_owned(),
            headers: init
                .headers
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            body: init
                .body
                .as_ref()
                .map(|body| String::from_utf8_lossy(&body.to_bytes()).into_owned())
                .unwrap_or_default(),
        };
        self.requests.lock().unwrap().push(recorded);
        let _permit = self.gate.acquire().await.expect("gate stays open");
        Ok(FetchResponse::from_bytes(
            self.status,
            HeaderMap::new(),
            self.body.clone().into_bytes(),
        ))
    }
}

// -----------------------------------------------------------------------
// provider 测试替身
// -----------------------------------------------------------------------

#[derive(Default)]
struct ProviderState {
    client: Option<OAuthClientInformationMixed>,
    tokens: Option<OAuthTokens>,
    verifier: Option<String>,
    discovery: Option<OAuthDiscoveryState>,
    authorization_url: Option<Url>,
    invalidations: Vec<CredentialKind>,
    saved_clients: Vec<OAuthClientInformationMixed>,
    saved_tokens: Vec<OAuthTokens>,
    saved_discovery: Vec<OAuthDiscoveryState>,
    saved_verifiers: Vec<String>,
    state: Option<String>,
    client_document: Option<OAuthClientMetadataDocument>,
    can_save_client: bool,
    fail_save_tokens: bool,
    /// `tokens()` 读取失败（模拟 store 的 load 错误）。
    fail_tokens_load: bool,
}

struct TestProvider {
    redirect_url: String,
    client_metadata: OAuthClientMetadata,
    data: StdMutex<ProviderState>,
}

impl TestProvider {
    fn new() -> TestProvider {
        TestProvider::with_redirect("http://127.0.0.1/callback")
    }

    fn with_redirect(redirect_url: &str) -> TestProvider {
        let client_metadata = OAuthClientMetadata::from_fields(
            match json!({
                "redirect_uris": [redirect_url],
                "client_name": "kiana-mcp-test",
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        );
        TestProvider {
            redirect_url: redirect_url.to_owned(),
            client_metadata,
            data: StdMutex::new(ProviderState::default()),
        }
    }

    fn update(&self, update: impl FnOnce(&mut ProviderState)) -> &Self {
        update(&mut self.data.lock().unwrap());
        self
    }

    fn set_client(&self, value: Value) -> &Self {
        let client = OAuthClientInformation::from_fields(match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        });
        self.update(|state| state.client = Some(client))
    }

    fn set_tokens(&self, value: Value) -> &Self {
        let tokens = parse_oauth_tokens(&value).expect("valid tokens");
        self.update(|state| state.tokens = Some(tokens))
    }

    /// 绕过 `parseOAuthTokens` 的严格校验，直接放一份原始令牌对象（手写 `mcp-auth.json`
    /// 或自定义 store 里可以是任意 JSON）。
    fn set_raw_tokens(&self, value: Value) -> &Self {
        let Value::Object(fields) = value else {
            panic!("raw tokens must be an object")
        };
        let tokens = OAuthTokens::from_fields(fields);
        self.update(|state| state.tokens = Some(tokens))
    }

    fn set_discovery(&self, value: OAuthDiscoveryState) -> &Self {
        self.update(|state| state.discovery = Some(value))
    }

    fn tokens(&self) -> Option<OAuthTokens> {
        self.data.lock().unwrap().tokens.clone()
    }

    fn authorization_url(&self) -> Option<Url> {
        self.data.lock().unwrap().authorization_url.clone()
    }

    fn invalidations(&self) -> Vec<CredentialKind> {
        self.data.lock().unwrap().invalidations.clone()
    }

    fn saved_discovery(&self) -> Vec<OAuthDiscoveryState> {
        self.data.lock().unwrap().saved_discovery.clone()
    }

    fn saved_verifiers(&self) -> Vec<String> {
        self.data.lock().unwrap().saved_verifiers.clone()
    }

    fn saved_tokens(&self) -> Vec<OAuthTokens> {
        self.data.lock().unwrap().saved_tokens.clone()
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl OAuthClientProvider for TestProvider {
    fn redirect_url(&self) -> &str {
        &self.redirect_url
    }

    fn client_metadata(&self) -> &OAuthClientMetadata {
        &self.client_metadata
    }

    fn client_metadata_document(
        &self,
        _metadata: Option<&AuthorizationServerMetadata>,
    ) -> Result<Option<OAuthClientMetadataDocument>, OAuthFailure> {
        Ok(self.data.lock().unwrap().client_document.clone())
    }

    async fn state(&self) -> Result<Option<String>, OAuthFailure> {
        Ok(self.data.lock().unwrap().state.clone())
    }

    async fn client_information(
        &self,
    ) -> Result<Option<OAuthClientInformationMixed>, OAuthFailure> {
        Ok(self.data.lock().unwrap().client.clone())
    }

    async fn save_client_information(
        &self,
        information: &OAuthClientInformationMixed,
    ) -> Result<(), OAuthFailure> {
        self.update(|state| {
            state.client = Some(information.clone());
            state.saved_clients.push(information.clone());
        });
        Ok(())
    }

    fn has_save_client_information(&self) -> bool {
        self.data.lock().unwrap().can_save_client
    }

    async fn tokens(&self) -> Result<Option<OAuthTokens>, OAuthFailure> {
        let state = self.data.lock().unwrap();
        if state.fail_tokens_load {
            return Err(OAuthFailure::error("Failed to load tokens"));
        }
        Ok(state.tokens.clone())
    }

    async fn save_tokens(&self, tokens: &OAuthTokens) -> Result<(), OAuthFailure> {
        let fail = self.data.lock().unwrap().fail_save_tokens;
        if fail {
            return Err(OAuthFailure::error("Failed to persist tokens"));
        }
        self.update(|state| {
            state.tokens = Some(tokens.clone());
            state.saved_tokens.push(tokens.clone());
        });
        Ok(())
    }

    async fn redirect_to_authorization(&self, url: &Url) -> Result<(), OAuthFailure> {
        self.update(|state| state.authorization_url = Some(url.clone()));
        Ok(())
    }

    async fn save_code_verifier(&self, verifier: &str) -> Result<(), OAuthFailure> {
        self.update(|state| {
            state.verifier = Some(verifier.to_owned());
            state.saved_verifiers.push(verifier.to_owned());
        });
        Ok(())
    }

    async fn code_verifier(&self) -> Result<String, OAuthFailure> {
        self.data
            .lock()
            .unwrap()
            .verifier
            .clone()
            .ok_or_else(|| OAuthFailure::error("No OAuth PKCE code verifier is stored"))
    }

    async fn invalidate_credentials(&self, kind: CredentialKind) -> Result<(), OAuthFailure> {
        self.update(|state| {
            state.invalidations.push(kind);
            if matches!(kind, CredentialKind::All | CredentialKind::Client) {
                state.client = None;
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Tokens) {
                state.tokens = None;
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Verifier) {
                state.verifier = None;
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Discovery) {
                state.discovery = None;
            }
        });
        Ok(())
    }

    async fn save_discovery_state(&self, state: &OAuthDiscoveryState) -> Result<(), OAuthFailure> {
        self.update(|own| {
            own.discovery = Some(state.clone());
            own.saved_discovery.push(state.clone());
        });
        Ok(())
    }

    async fn discovery_state(&self) -> Result<Option<OAuthDiscoveryState>, OAuthFailure> {
        Ok(self.data.lock().unwrap().discovery.clone())
    }
}

// -----------------------------------------------------------------------
// 测试辅助
// -----------------------------------------------------------------------

/// 手工构造的元数据（不经 `parse_*` 校验），用于 `??`/`includes`/`.length` 的 JS 语义。
fn raw_metadata(value: Value) -> AuthorizationServerMetadata {
    AuthorizationServerMetadata::from_fields(match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    })
}

fn metadata(origin: &str) -> AuthorizationServerMetadata {
    parse_authorization_server_metadata(&json!({
        "issuer": origin,
        "authorization_endpoint": format!("{origin}/authorize"),
        "token_endpoint": format!("{origin}/token"),
        "registration_endpoint": format!("{origin}/register"),
        "response_types_supported": ["code"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
    }))
    .expect("valid metadata")
}

fn cached_discovery(
    origin: &str,
    metadata: Option<AuthorizationServerMetadata>,
) -> OAuthDiscoveryState {
    OAuthDiscoveryState {
        authorization_server_url: origin.to_owned(),
        authorization_server_metadata: metadata,
        resource_metadata: None,
        resource_metadata_url: None,
    }
}

fn tokens(value: Value) -> OAuthTokens {
    parse_oauth_tokens(&value).expect("valid tokens")
}

fn header_map(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    headers
}

fn unauthorized_context(
    server_url: &str,
    fetch: Arc<dyn McpFetch>,
    token: Option<&str>,
    www_authenticate: &str,
) -> UnauthorizedContext {
    let headers = if www_authenticate.is_empty() {
        HeaderMap::new()
    } else {
        header_map(&[("www-authenticate", www_authenticate)])
    };
    UnauthorizedContext {
        status: 401,
        headers,
        body: Vec::new(),
        server_url: Url::parse(server_url).unwrap(),
        fetch,
        token: token.map(str::to_owned),
    }
}

// -----------------------------------------------------------------------
// 纯函数
// -----------------------------------------------------------------------

#[test]
fn loopback_matches_the_typescript_hostnames() {
    assert!(loopback("localhost"));
    assert!(loopback("127.0.0.1"));
    assert!(loopback("[::1]"));
    assert!(loopback("::1"));
    assert!(loopback("LOCALHOST."));
    assert!(loopback("127.12.34.56"));
    assert!(!loopback("0.0.0.0"));
    assert!(!loopback("example.com"));
    // WHATWG 的 `URL.hostname` 对 IPv6 带方括号，`url::Url::host_str()` 必须一致。
    assert_eq!(
        js_url::parse("http://[::1]/x").unwrap().host_str(),
        Some("[::1]")
    );
}

#[test]
fn application_type_derives_native_from_custom_schemes_and_loopback() {
    // 与 TS 测试 #10493 的向量一致（`http://localhost` 显式设置时由调用方覆盖）。
    assert_eq!(
        application_type(&["http://127.0.0.1:1234/callback"]),
        "native"
    );
    assert_eq!(application_type(&["http://[::1]/callback"]), "native");
    assert_eq!(application_type(&["com.example.app:/callback"]), "native");
    assert_eq!(application_type(&["https://app.example/callback"]), "web");
    assert_eq!(application_type(&["http://localhost/callback"]), "native");
    // 无法解析的 URI 被跳过。
    assert_eq!(application_type(&["not a url"]), "web");
    assert_eq!(
        application_type(&["not a url", "com.example.app:/x"]),
        "native"
    );
    assert_eq!(application_type(&[]), "web");
}

#[test]
fn secure_endpoint_allows_https_and_loopback_http() {
    assert_eq!(
        secure_endpoint("https://as.example/token")
            .unwrap()
            .as_str(),
        "https://as.example/token"
    );
    assert_eq!(
        secure_endpoint("http://127.0.0.1/token").unwrap().as_str(),
        "http://127.0.0.1/token"
    );
    assert_eq!(
        secure_endpoint("http://localhost:8080/t").unwrap().as_str(),
        "http://localhost:8080/t"
    );
    assert_eq!(
        secure_endpoint("http://[::1]/t").unwrap().as_str(),
        "http://[::1]/t"
    );
    let error = secure_endpoint("http://as.example/token").unwrap_err();
    assert_eq!(error.name(), "OAuthInsecureEndpointError");
    assert_eq!(
        error.message(),
        "Refusing to send OAuth credentials to non-HTTPS endpoint http://as.example/token"
    );
    // `new URL` 失败是 TypeError。
    assert_eq!(
        secure_endpoint("not a url").unwrap_err().name(),
        "TypeError"
    );
}

#[test]
fn select_client_auth_method_prefers_the_hint_then_the_supported_list() {
    let with_secret = OAuthClientInformation::from_fields(
        match json!({"client_id": "c", "client_secret": "s"}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    );
    let without_secret = OAuthClientInformation::from_fields(match json!({"client_id": "c"}) {
        Value::Object(map) => map,
        _ => unreachable!(),
    });
    let hinted = |method: &str| {
        OAuthClientInformation::from_fields(
            match json!({
                "client_id": "c",
                "client_secret": "s",
                "token_endpoint_auth_method": method,
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        )
    };

    assert_eq!(
        select_client_auth_method(&with_secret, &[]),
        ClientAuthMethod::ClientSecretBasic
    );
    assert_eq!(
        select_client_auth_method(&without_secret, &[]),
        ClientAuthMethod::None
    );
    assert_eq!(
        select_client_auth_method(&hinted("client_secret_post"), &[]),
        ClientAuthMethod::ClientSecretPost
    );
    // 提示值不在 `supported` 里 → 忽略提示，按常规规则（有 secret → basic）。
    assert_eq!(
        select_client_auth_method(&hinted("none"), &["client_secret_basic"]),
        ClientAuthMethod::ClientSecretBasic
    );
    // 不认识的提示值被忽略，走常规规则。
    assert_eq!(
        select_client_auth_method(&hinted("private_key_jwt"), &[]),
        ClientAuthMethod::ClientSecretBasic
    );
    assert_eq!(
        select_client_auth_method(&with_secret, &["client_secret_post"]),
        ClientAuthMethod::ClientSecretPost
    );
    assert_eq!(
        select_client_auth_method(&with_secret, &["private_key_jwt"]),
        ClientAuthMethod::ClientSecretPost,
        "兜底：有 secret 用 client_secret_post"
    );
    assert_eq!(
        select_client_auth_method(&without_secret, &["client_secret_basic"]),
        ClientAuthMethod::None,
        "兜底：没有 secret 用 none"
    );
    assert_eq!(
        select_client_auth_method(&with_secret, &["none"]),
        ClientAuthMethod::None
    );
}

#[test]
fn apply_client_authentication_writes_basic_headers_and_form_fields() {
    let information = OAuthClientInformation::from_fields(
        match json!({"client_id": "cid", "client_secret": "s/e:c"}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    );
    let mut headers = JsHeaders::new();
    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretBasic,
        &information,
        &mut headers,
        &mut params,
    )
    .unwrap();
    // `Buffer.from("cid:s/e:c").toString("base64")`
    assert_eq!(headers.get("authorization"), Some("Basic Y2lkOnMvZTpj"));
    assert!(params.is_empty());

    let missing = OAuthClientInformation::from_fields(match json!({"client_id": "cid"}) {
        Value::Object(map) => map,
        _ => unreachable!(),
    });
    let error = apply_client_authentication(
        ClientAuthMethod::ClientSecretBasic,
        &missing,
        &mut JsHeaders::new(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "client_secret_basic requires a client secret"
    );

    let empty_secret = OAuthClientInformation::from_fields(
        match json!({"client_id": "cid", "client_secret": ""}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    );
    assert!(
        apply_client_authentication(
            ClientAuthMethod::ClientSecretBasic,
            &empty_secret,
            &mut JsHeaders::new(),
            &mut Vec::new(),
        )
        .is_err()
    );

    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretPost,
        &information,
        &mut JsHeaders::new(),
        &mut params,
    )
    .unwrap();
    assert_eq!(
        params,
        vec![
            ("client_id".to_owned(), "cid".to_owned()),
            ("client_secret".to_owned(), "s/e:c".to_owned()),
        ]
    );

    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretPost,
        &empty_secret,
        &mut JsHeaders::new(),
        &mut params,
    )
    .unwrap();
    assert_eq!(params, vec![("client_id".to_owned(), "cid".to_owned())]);

    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::None,
        &information,
        &mut JsHeaders::new(),
        &mut params,
    )
    .unwrap();
    assert_eq!(params, vec![("client_id".to_owned(), "cid".to_owned())]);
}

#[test]
fn pkce_derives_the_challenge_from_the_verifier() {
    let first = pkce().unwrap();
    assert_eq!(first.verifier.len(), 43);
    assert!(
        first
            .verifier
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    );
    let digest = Sha256::digest(first.verifier.as_bytes());
    assert_eq!(first.challenge, BASE64URL.encode(digest));
    // 每次调用都不同。
    assert_ne!(pkce().unwrap().verifier, first.verifier);
}

#[test]
fn search_params_set_replaces_in_place_and_reencodes_the_query() {
    let mut url = Url::parse("https://x.example/a?a=%20&response_type=token&b=x&b=y").unwrap();
    search_params_set(&mut url, "response_type", "code");
    search_params_set(&mut url, "a", "1 2");
    search_params_set(&mut url, "c", "3");
    assert_eq!(url.query(), Some("a=1+2&response_type=code&b=x&b=y&c=3"));
}

#[test]
fn step_up_scope_matches_the_typescript_vectors() {
    assert_eq!(
        step_up_scope(Some("repo read:org"), Some("repo admin")).as_deref(),
        Some("repo read:org admin")
    );
    assert_eq!(step_up_scope(None, Some("a b")).as_deref(), Some("a b"));
    assert_eq!(step_up_scope(Some("a"), Some("")), None);
    assert_eq!(step_up_scope(None, None), None);
    assert_eq!(step_up_scope(Some(""), Some("b")).as_deref(), Some("b"));
    assert_eq!(
        step_up_scope(Some("a  b"), Some(" b c ")).as_deref(),
        Some("a b c")
    );
    assert_eq!(step_up_scope(Some("  "), Some("x")).as_deref(), Some("x"));
    // JS 的 `\s`：`U+0085` 不是空白（留在 token 里），`U+00A0` 是。
    assert_eq!(
        step_up_scope(Some("a\u{85}b"), Some("c")).as_deref(),
        Some("a\u{85}b c")
    );
    assert_eq!(
        step_up_scope(Some("a\u{a0}b"), Some("c\u{200b}c")).as_deref(),
        Some("a b c\u{200b}c")
    );
}

#[test]
fn with_scope_appends_only_a_missing_truthy_scope() {
    let base = tokens(json!({"access_token": "a", "token_type": "Bearer"}));
    let scoped = with_scope(base.clone(), Some("s"));
    assert_eq!(scoped.scope(), Some("s"));
    assert_eq!(
        scoped.fields().keys().cloned().collect::<Vec<_>>(),
        vec!["access_token", "token_type", "scope"],
        "`{{...tokens, scope}}` 追加在末尾"
    );
    assert_eq!(with_scope(base.clone(), None), base);
    assert_eq!(with_scope(base.clone(), Some("")), base);
    let already = tokens(json!({"access_token": "a", "token_type": "B", "scope": "old"}));
    assert_eq!(with_scope(already.clone(), Some("new")), already);
    // `tokens.scope === undefined` 只认缺席：`null` 与非字符串的 scope 也算已有值。
    let raw_scope = |scope: Value| {
        OAuthTokens::from_fields(
            match json!({
                "access_token": "a",
                "token_type": "B",
                "scope": scope,
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        )
    };
    let null_scope = raw_scope(Value::Null);
    assert_eq!(with_scope(null_scope.clone(), Some("s")), null_scope);
    let number_scope = raw_scope(json!(5));
    assert_eq!(with_scope(number_scope.clone(), Some("s")), number_scope);
}

// -----------------------------------------------------------------------
// startAuthorization
// -----------------------------------------------------------------------

#[test]
fn start_authorization_orders_parameters_like_url_search_params() {
    let server_metadata = parse_authorization_server_metadata(&json!({
        "issuer": "https://as.example",
        "authorization_endpoint": "https://as.example/authorize?foo=1&response_type=token&scope=old",
        "token_endpoint": "https://as.example/token",
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": ["S256"],
    }))
    .unwrap();
    let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
        start_authorization(
            "https://as.example/tenant",
            StartAuthorizationOptions {
                metadata: Some(server_metadata),
                client_information: OAuthClientInformation::from_fields(
                    match json!({"client_id": "client id/with+chars"}) {
                        Value::Object(map) => map,
                        _ => unreachable!(),
                    },
                ),
                redirect_url: "http://127.0.0.1:1234/callback?a=1".to_owned(),
                scope: Some("repo offline_access".to_owned()),
                state: Some("st ate".to_owned()),
                resource: Some("https://mcp.example/x?y=1".to_owned()),
            },
        )
        .await
        .unwrap()
    });
    let url = &result.authorization_url;
    assert_eq!(url.origin().ascii_serialization(), "https://as.example");
    assert_eq!(url.path(), "/authorize");
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    // 与 TS 实测一致：已存在的 `response_type`/`scope` 原位替换。
    assert_eq!(
        pairs
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        vec![
            "foo",
            "response_type",
            "scope",
            "client_id",
            "code_challenge",
            "code_challenge_method",
            "redirect_uri",
            "state",
            "prompt",
            "resource",
        ]
    );
    let get = |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .unwrap()
    };
    assert_eq!(get("foo"), "1");
    assert_eq!(get("response_type"), "code");
    assert_eq!(get("scope"), "repo offline_access");
    assert_eq!(get("client_id"), "client id/with+chars");
    assert_eq!(get("code_challenge_method"), "S256");
    assert_eq!(get("redirect_uri"), "http://127.0.0.1:1234/callback?a=1");
    assert_eq!(get("state"), "st ate");
    assert_eq!(get("prompt"), "consent");
    assert_eq!(get("resource"), "https://mcp.example/x?y=1");
    assert_eq!(result.code_verifier.len(), 43);
    assert_eq!(
        get("code_challenge"),
        BASE64URL.encode(Sha256::digest(result.code_verifier.as_bytes()))
    );
}

#[test]
fn start_authorization_defaults_to_the_authorize_path() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let result = runtime
        .block_on(start_authorization(
            "https://as.example/tenant/",
            StartAuthorizationOptions {
                client_information: OAuthClientInformation::from_fields(
                    match json!({"client_id": "c"}) {
                        Value::Object(map) => map,
                        _ => unreachable!(),
                    },
                ),
                redirect_url: "http://127.0.0.1/cb".to_owned(),
                ..StartAuthorizationOptions::default()
            },
        ))
        .unwrap();
    assert_eq!(result.authorization_url.path(), "/authorize");
    let pairs: Vec<(String, String)> = result
        .authorization_url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(
        pairs
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        vec![
            "response_type",
            "client_id",
            "code_challenge",
            "code_challenge_method",
            "redirect_uri",
        ]
    );
    assert!(pairs.iter().all(|(key, _)| key != "state"));
    assert!(pairs.iter().all(|(key, _)| key != "prompt"));
}

#[test]
fn start_authorization_rejects_unsupported_servers_and_non_http_endpoints() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = || {
        OAuthClientInformation::from_fields(match json!({"client_id": "c"}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        })
    };
    let run = |metadata: Option<AuthorizationServerMetadata>| {
        runtime.block_on(start_authorization(
            "https://a.example",
            StartAuthorizationOptions {
                metadata,
                client_information: client(),
                redirect_url: "http://127.0.0.1/cb".to_owned(),
                ..StartAuthorizationOptions::default()
            },
        ))
    };
    let error = run(Some(
        parse_authorization_server_metadata(&json!({
            "issuer": "https://a.example",
            "authorization_endpoint": "https://a.example/auth",
            "token_endpoint": "https://a.example/t",
            "response_types_supported": ["token"],
        }))
        .unwrap(),
    ))
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Ask the server administrator to enable the code response type")
    );

    let error = run(Some(
        parse_authorization_server_metadata(&json!({
            "issuer": "https://a.example",
            "authorization_endpoint": "https://a.example/auth",
            "token_endpoint": "https://a.example/t",
            "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["plain"],
        }))
        .unwrap(),
    ))
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Ask the server administrator to enable S256")
    );

    // 手工构造、缺 `response_types_supported` 的元数据在 TS 里是 TypeError。
    let error = run(Some(AuthorizationServerMetadata::from_fields(
        match json!({
            "issuer": "https://a.example",
            "authorization_endpoint": "https://a.example/auth",
            "token_endpoint": "https://a.example/t",
        }) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    )))
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(
        error
            .message()
            .contains("response_types_supported field is missing")
    );

    for endpoint in [
        "file://attacker.example/share/x.exe",
        "search-ms:query=x",
        "ms-msdt:/id",
    ] {
        let error = run(Some(AuthorizationServerMetadata::from_fields(
            match json!({
                "issuer": "https://a.example",
                "authorization_endpoint": endpoint,
                "token_endpoint": "https://a.example/t",
                "response_types_supported": ["code"],
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        )))
        .unwrap_err();
        assert!(error.message().contains("unsupported URL scheme"));
        assert!(error.message().contains("set authorization_endpoint"));
        assert!(!error.message().contains(endpoint));
    }
}

/// 回归测试（评审 finding #2，minor）：TS 只对 nullish 走 `??`，其余原始值交给
/// `String.prototype.includes` / `Array.prototype.includes` / `new URL(String(v))`。
#[tokio::test]
async fn start_authorization_follows_js_coercion_for_malformed_metadata() {
    let run = |metadata: AuthorizationServerMetadata| {
        start_authorization(
            "https://a.example",
            StartAuthorizationOptions {
                metadata: Some(metadata),
                client_information: client_information(json!({"client_id": 5})),
                redirect_url: "http://127.0.0.1/cb".to_owned(),
                ..StartAuthorizationOptions::default()
            },
        )
    };
    let error = run(raw_metadata(json!({
        "issuer": "https://a.example",
        "authorization_endpoint": "https://a.example/auth",
        "token_endpoint": "https://a.example/t",
        "response_types_supported": 5,
    })))
    .await
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(
        error
            .message()
            .contains("response_types_supported field has an unexpected type")
    );

    // 字符串也有 `includes`（子串语义）：`"codes"` 含 `"code"`，`"S256x"` 含 `"S256"`。
    // 非字符串真值的 `authorization_endpoint` 经 `String([...])` 变成合法 URL；
    // `client_id: 5` 经 `searchParams.set` 写成 `"5"`。
    let result = run(raw_metadata(json!({
        "issuer": "https://a.example",
        "authorization_endpoint": ["https://a.example/array-auth"],
        "token_endpoint": "https://a.example/t",
        "response_types_supported": "codes",
        "code_challenge_methods_supported": "S256x",
    })))
    .await
    .unwrap();
    assert_eq!(result.authorization_url.path(), "/array-auth");
    assert_eq!(
        query_value(&result.authorization_url, "client_id").as_deref(),
        Some("5")
    );

    let error = run(raw_metadata(json!({
        "issuer": "https://a.example",
        "authorization_endpoint": "https://a.example/auth",
        "token_endpoint": "https://a.example/t",
        "response_types_supported": "token",
    })))
    .await
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Ask the server administrator to enable the code response type")
    );

    let error = run(raw_metadata(json!({
        "issuer": "https://a.example",
        "authorization_endpoint": "https://a.example/auth",
        "token_endpoint": "https://a.example/t",
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": "plain",
    })))
    .await
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Ask the server administrator to enable S256")
    );

    let error = run(raw_metadata(json!({
        "issuer": "https://a.example",
        "authorization_endpoint": 5,
        "token_endpoint": "https://a.example/t",
        "response_types_supported": ["code"],
    })))
    .await
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(error.message().contains("authorization_endpoint"));
    assert!(error.message().contains("complete HTTPS URL"));
}

// -----------------------------------------------------------------------
// 令牌请求与刷新
// -----------------------------------------------------------------------

fn client_information(value: Value) -> OAuthClientInformation {
    OAuthClientInformation::from_fields(match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    })
}

fn ok_tokens() -> (u16, String) {
    (
        200,
        json!({"access_token": "a", "token_type": "Bearer"}).to_string(),
    )
}

#[tokio::test]
async fn token_request_sends_form_encoded_bodies_with_client_authentication() {
    let fetch = MockFetch::new(|_| ok_tokens());
    let server_metadata = AuthorizationServerMetadata::from_fields(
        match json!({
            "issuer": "https://as.example",
            "authorization_endpoint": "https://as.example/a",
            "token_endpoint": "https://as.example/token?x=1",
            "response_types_supported": ["code"],
            "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        }) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    );
    exchange_authorization_code(
        "https://as.example",
        ExchangeAuthorizationCodeOptions {
            token: TokenRequestOptions {
                metadata: Some(server_metadata.clone()),
                client_information: client_information(
                    json!({"client_id": "cid", "client_secret": "s/e:c"}),
                ),
                resource: Some("https://mcp.example/m?q=1".to_owned()),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            code: "the code".to_owned(),
            code_verifier: "ver!fier".to_owned(),
            redirect_url: "http://127.0.0.1/cb?x=1".to_owned(),
        },
    )
    .await
    .unwrap();
    let request = &fetch.requests()[0];
    assert_eq!(request.url, "https://as.example/token?x=1");
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.header("accept").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        request.header("content-type").as_deref(),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        request.header("authorization").as_deref(),
        Some("Basic Y2lkOnMvZTpj")
    );
    assert_eq!(
        request.body,
        "grant_type=authorization_code&code=the+code&code_verifier=ver%21fier&redirect_uri=http%3A%2F%2F127.0.0.1%2Fcb%3Fx%3D1&resource=https%3A%2F%2Fmcp.example%2Fm%3Fq%3D1"
    );

    // `none`：只追加 client_id。
    let mut no_auth = server_metadata.clone();
    no_auth.set("token_endpoint_auth_methods_supported", json!(["none"]));
    exchange_authorization_code(
        "https://as.example",
        ExchangeAuthorizationCodeOptions {
            token: TokenRequestOptions {
                metadata: Some(no_auth),
                client_information: client_information(
                    json!({"client_id": "cid", "client_secret": "sec"}),
                ),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            code: "c".to_owned(),
            code_verifier: "v".to_owned(),
            redirect_url: "http://127.0.0.1/cb".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        fetch.requests()[1].body,
        "grant_type=authorization_code&code=c&code_verifier=v&redirect_uri=http%3A%2F%2F127.0.0.1%2Fcb&client_id=cid"
    );

    // `client_secret_post`。
    let mut post = server_metadata.clone();
    post.set(
        "token_endpoint_auth_methods_supported",
        json!(["client_secret_post"]),
    );
    exchange_authorization_code(
        "https://as.example",
        ExchangeAuthorizationCodeOptions {
            token: TokenRequestOptions {
                metadata: Some(post),
                client_information: client_information(
                    json!({"client_id": "cid", "client_secret": "sec"}),
                ),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            code: "c".to_owned(),
            code_verifier: "v".to_owned(),
            redirect_url: "r".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        fetch.requests()[2].body,
        "grant_type=authorization_code&code=c&code_verifier=v&redirect_uri=r&client_id=cid&client_secret=sec"
    );

    // 元数据缺少 `token_endpoint` → `new URL("/token", authorizationServerUrl)`。
    exchange_authorization_code(
        "https://as.example/base/",
        ExchangeAuthorizationCodeOptions {
            token: TokenRequestOptions {
                metadata: Some(AuthorizationServerMetadata::from_fields(
                    match json!({
                        "issuer": "https://as.example",
                        "authorization_endpoint": "https://as.example/a",
                        "response_types_supported": ["code"],
                    }) {
                        Value::Object(map) => map,
                        _ => unreachable!(),
                    },
                )),
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            code: "c".to_owned(),
            code_verifier: "v".to_owned(),
            redirect_url: "r".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(fetch.requests()[3].url, "https://as.example/token");
}

#[tokio::test]
async fn token_request_prefers_the_body_error_over_the_status() {
    let error_fetch = MockFetch::new(|_| {
        (
            400,
            json!({
                "error": "invalid_grant",
                "error_description": "bad code",
                "error_uri": "https://e.example/x",
            })
            .to_string(),
        )
    });
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(error_fetch.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "OAuthError");
    let oauth = error.as_oauth().unwrap();
    assert_eq!(oauth.code, "invalid_grant");
    assert_eq!(oauth.message, "bad code");
    assert_eq!(oauth.error_uri.as_deref(), Some("https://e.example/x"));

    // 空 `error_description` → `super(message || code)` 回退到 code。
    let empty_description = MockFetch::new(|_| {
        (
            400,
            json!({"error": "invalid_scope", "error_description": ""}).to_string(),
        )
    });
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(empty_description.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.as_oauth().unwrap().code, "invalid_scope");
    assert_eq!(error.message(), "invalid_scope");

    // 非 JSON 的非 ok → server_error 带状态与 body。
    let plain = MockFetch::new(|_| (500, "boom".to_owned()));
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(plain.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.as_oauth().unwrap().code, "server_error");
    assert_eq!(error.message(), "HTTP 500: boom");

    // ok 但 body 不是合法 JSON → `parseOAuthTokens(undefined)`。
    let invalid = MockFetch::new(|_| (200, "not json".to_owned()));
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(invalid.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "Error");
    assert_eq!(error.message(), "Invalid OAuth token response");

    // ok 但缺少 `token_type`。
    let incomplete = MockFetch::new(|_| (200, json!({"access_token": "a"}).to_string()));
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(incomplete.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.message(), "Invalid token_type");
}

#[tokio::test]
async fn token_request_rejects_insecure_endpoints_and_missing_basic_secrets() {
    let fetch = MockFetch::new(|_| ok_tokens());
    let error = refresh_authorization(
        "http://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "OAuthInsecureEndpointError");
    assert_eq!(
        error.message(),
        "Refusing to send OAuth credentials to non-HTTPS endpoint http://as.example/token"
    );
    assert!(fetch.requests().is_empty(), "不安全的端点不会被请求");

    // 提示值是 `client_secret_basic` 但没有 secret。
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({
                    "client_id": "c",
                    "token_endpoint_auth_method": "client_secret_basic",
                })),
                fetch: Some(fetch.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.message(),
        "client_secret_basic requires a client secret"
    );
}

/// 回归测试（评审 finding #2，minor）：令牌端点与
/// `token_endpoint_auth_methods_supported` 的原始值语义（`new URL(String(v))`、
/// `String.prototype.includes`、V8 的 `includes is not a function`）。
#[tokio::test]
async fn token_request_follows_js_coercion_for_malformed_metadata() {
    let fetch = MockFetch::new(|_| ok_tokens());
    let token = |metadata: Value, information: Value| TokenRequestOptions {
        metadata: Some(raw_metadata(metadata)),
        client_information: client_information(information),
        fetch: Some(fetch.shared()),
        ..TokenRequestOptions::default()
    };

    // `token_endpoint: 5` → `new URL(5)` 是 TypeError，不再回退到 `/token`。
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: token(json!({"token_endpoint": 5}), json!({"client_id": "c"})),
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(error.message().contains("token_endpoint"));
    assert!(error.message().contains("complete HTTPS URL"));

    // `""` 不是 nullish，同样走 `new URL("")`。
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: token(json!({"token_endpoint": ""}), json!({"client_id": "c"})),
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert!(error.message().contains("token_endpoint"));
    assert!(error.message().contains("complete HTTPS URL"));
    assert!(fetch.requests().is_empty(), "端点解析失败前不发请求");

    // 字符串有 `length`/`includes`：非空串按子串匹配，等于声明了该方法。
    refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: token(
                json!({
                    "token_endpoint": "https://as.example/token",
                    "token_endpoint_auth_methods_supported": "client_secret_basic",
                }),
                json!({"client_id": "cid", "client_secret": "sec"}),
            ),
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        fetch.requests()[0].header("authorization").as_deref(),
        Some("Basic Y2lkOnNlYw==")
    );

    // 非字符串/数组的值没有 `.includes`：V8 的 `supported.includes is not a function`。
    let error = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: token(
                json!({
                    "token_endpoint": "https://as.example/token",
                    "token_endpoint_auth_methods_supported": 5,
                }),
                json!({"client_id": "cid", "client_secret": "sec"}),
            ),
            refresh_token: "r".to_owned(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(
        error
            .message()
            .contains("token_endpoint_auth_methods_supported")
    );
    assert!(error.message().contains("array of strings"));
}

/// 回归测试（评审 finding #5，minor）：`client_id`/`client_secret` 走 `String()` 与
/// JS 真值判定，而不是“非字符串即缺席”。
#[test]
fn apply_client_authentication_coerces_non_string_credentials_like_js() {
    let information = client_information(json!({"client_id": 5, "client_secret": 7}));
    let mut headers = JsHeaders::new();
    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretBasic,
        &information,
        &mut headers,
        &mut params,
    )
    .unwrap();
    assert_eq!(
        headers.get("authorization"),
        Some("Basic NTo3"),
        "base64(String(5):String(7))"
    );
    assert!(params.is_empty());

    let mut headers = JsHeaders::new();
    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretPost,
        &information,
        &mut headers,
        &mut params,
    )
    .unwrap();
    assert_eq!(
        params,
        vec![
            ("client_id".to_owned(), "5".to_owned()),
            ("client_secret".to_owned(), "7".to_owned()),
        ]
    );

    // `client_secret: 0` 是假值：basic 报缺 secret，post 不带 secret。
    let zero_secret = client_information(json!({"client_id": "c", "client_secret": 0}));
    let error = apply_client_authentication(
        ClientAuthMethod::ClientSecretBasic,
        &zero_secret,
        &mut JsHeaders::new(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "client_secret_basic requires a client secret"
    );
    let mut params = Vec::new();
    apply_client_authentication(
        ClientAuthMethod::ClientSecretPost,
        &zero_secret,
        &mut JsHeaders::new(),
        &mut params,
    )
    .unwrap();
    assert_eq!(params, vec![("client_id".to_owned(), "c".to_owned())]);
}

#[tokio::test]
async fn refresh_authorization_lets_the_server_rotate_the_refresh_token() {
    let rotated = MockFetch::new(|_| {
        (
            200,
            json!({
                "access_token": "a",
                "token_type": "Bearer",
                "refresh_token": "new",
                "expires_in": 3600,
            })
            .to_string(),
        )
    });
    let result = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(rotated.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "old".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        result.refresh_token(),
        Some("new"),
        "服务端的 rotate 结果胜出"
    );
    assert_eq!(
        result.fields().keys().cloned().collect::<Vec<_>>(),
        vec!["refresh_token", "access_token", "token_type", "expires_in"],
        "`{{refresh_token: old, ...tokens}}` 的键序"
    );

    let plain = MockFetch::new(|_| {
        (
            200,
            json!({"access_token": "a2", "token_type": "Bearer"}).to_string(),
        )
    });
    let result = refresh_authorization(
        "https://as.example",
        RefreshAuthorizationOptions {
            token: TokenRequestOptions {
                client_information: client_information(json!({"client_id": "c"})),
                fetch: Some(plain.shared()),
                ..TokenRequestOptions::default()
            },
            refresh_token: "old".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        result.refresh_token(),
        Some("old"),
        "服务端没返回时回退到传入值"
    );
    assert_eq!(
        result.fields().keys().cloned().collect::<Vec<_>>(),
        vec!["refresh_token", "access_token", "token_type"]
    );
}

// -----------------------------------------------------------------------
// 动态客户端注册
// -----------------------------------------------------------------------

fn client_metadata(value: Value) -> OAuthClientMetadata {
    OAuthClientMetadata::from_fields(match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    })
}

#[tokio::test]
async fn register_client_builds_the_dynamic_registration_body() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "id"}).to_string()));
    let registration_metadata = |endpoint: &str| {
        AuthorizationServerMetadata::from_fields(
            match json!({
                "issuer": "https://as.example",
                "authorization_endpoint": "https://as.example/a",
                "token_endpoint": "https://as.example/t",
                "response_types_supported": ["code"],
                "registration_endpoint": endpoint,
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        )
    };
    let register = |client_metadata: OAuthClientMetadata, scope: Option<&str>| {
        register_client(
            "https://as.example",
            RegisterClientOptions {
                metadata: Some(registration_metadata("https://as.example/register")),
                client_metadata,
                scope: scope.map(str::to_owned),
                fetch: Some(fetch.shared()),
                signal: None,
            },
        )
    };
    register(
        client_metadata(json!({
            "redirect_uris": ["http://127.0.0.1:1234/cb"],
            "client_name": "n",
            "scope": "x",
            "application_type": "web",
        })),
        Some("s1"),
    )
    .await
    .unwrap();
    register(
        client_metadata(json!({
            "redirect_uris": ["https://app.example/cb"],
            "client_name": "n",
        })),
        None,
    )
    .await
    .unwrap();
    register(
        client_metadata(json!({
            "redirect_uris": ["com.example.app:/cb"],
            "application_type": null,
        })),
        Some(""),
    )
    .await
    .unwrap();
    let requests = fetch.requests();
    assert_eq!(requests[0].url, "https://as.example/register");
    assert_eq!(
        requests[0].body,
        r#"{"redirect_uris":["http://127.0.0.1:1234/cb"],"client_name":"n","scope":"s1","application_type":"web"}"#
    );
    assert_eq!(
        requests[1].body,
        r#"{"redirect_uris":["https://app.example/cb"],"client_name":"n","application_type":"web"}"#
    );
    assert_eq!(
        requests[2].body,
        r#"{"redirect_uris":["com.example.app:/cb"],"application_type":"native"}"#
    );
    for request in &requests {
        assert_eq!(
            request.header("content-type").as_deref(),
            Some("application/json")
        );
        assert_eq!(
            request.header("accept").as_deref(),
            Some("application/json")
        );
        assert_eq!(request.method, "POST");
    }
}

#[tokio::test]
async fn register_client_derives_application_type_from_the_redirect_uris() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    let mut bodies = Vec::new();
    for redirect_uris in [
        vec!["http://127.0.0.1:1234/callback"],
        vec!["http://[::1]/callback"],
        vec!["com.example.app:/callback"],
        vec!["https://app.example/callback"],
        vec!["http://localhost/callback"],
    ] {
        register_client(
            "https://as.example",
            RegisterClientOptions {
                metadata: None,
                client_metadata: client_metadata(json!({"redirect_uris": redirect_uris})),
                scope: None,
                fetch: Some(fetch.shared()),
                signal: None,
            },
        )
        .await
        .unwrap();
        bodies.push(fetch.requests().last().unwrap().body_json());
    }
    let kinds: Vec<&str> = bodies
        .iter()
        .map(|body| body["application_type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["native", "native", "native", "web", "native"]);
}

#[tokio::test]
async fn register_client_reports_registration_failures() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    // 元数据存在但没有 registration_endpoint。
    let error = register_client(
        "https://config-user:secret-pass@as.example/path?token=hidden-token#private-fragment",
        RegisterClientOptions {
            metadata: Some(
                parse_authorization_server_metadata(&json!({
                    "issuer": "https://as.example",
                    "authorization_endpoint": "https://as.example/a",
                    "token_endpoint": "https://as.example/t",
                    "response_types_supported": ["code"],
                }))
                .unwrap(),
            ),
            client_metadata: client_metadata(json!({"redirect_uris": []})),
            scope: None,
            fetch: Some(fetch.shared()),
            signal: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "Error");
    let message = error.message();
    assert!(message.contains("server at https://as.example"));
    assert!(message.contains("does not advertise automatic OAuth client registration"));
    assert!(message.contains("set client_id and, if required, client_secret"));
    for private in [
        "config-user",
        "secret-pass",
        "/path",
        "hidden-token",
        "private-fragment",
    ] {
        assert!(!message.contains(private));
    }

    let failing = MockFetch::new(|_| (503, "nope".to_owned()));
    let error = register_client(
        "https://as.example",
        RegisterClientOptions {
            metadata: None,
            client_metadata: client_metadata(json!({"redirect_uris": []})),
            scope: None,
            fetch: Some(failing.shared()),
            signal: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "OAuthRegistrationError");
    let registration = error.as_registration().unwrap();
    assert_eq!(registration.status, 503);
    assert_eq!(registration.body, "nope");
    assert_eq!(
        error.message(),
        "OAuth dynamic client registration failed with status 503: nope"
    );

    // 没有元数据时回退到 `new URL("/register", authorizationServerUrl)`。
    let fallback = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    register_client(
        "https://as.example/base/",
        RegisterClientOptions {
            metadata: None,
            client_metadata: client_metadata(json!({"redirect_uris": []})),
            scope: None,
            fetch: Some(fallback.shared()),
            signal: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(fallback.requests()[0].url, "https://as.example/register");

    // 缺少 `redirect_uris` 且没有 `application_type`：TS 的 `undefined.some(...)` TypeError。
    let error = register_client(
        "https://as.example",
        RegisterClientOptions {
            metadata: None,
            client_metadata: OAuthClientMetadata::default(),
            scope: None,
            fetch: Some(fetch.shared()),
            signal: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(
        error
            .message()
            .contains("Set redirect_uris to the callback URLs")
    );
}

/// 回归测试（评审 finding #1，minor）：DCR 请求体必须走 `JSON.stringify` 语义——
/// 整数样式键前置、`1.0` 写成 `1`、`-0` 写成 `0`。
#[tokio::test]
async fn register_client_serializes_the_body_like_json_stringify() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    let mut fields = Map::new();
    fields.insert("a".to_owned(), json!(2));
    fields.insert("10".to_owned(), json!(1));
    fields.insert("v".to_owned(), json!(1.0));
    fields.insert("-0".to_owned(), json!(-0.0));
    fields.insert("redirect_uris".to_owned(), json!(["http://127.0.0.1/cb"]));
    register_client(
        "https://as.example",
        RegisterClientOptions {
            metadata: None,
            client_metadata: OAuthClientMetadata::from_fields(fields),
            scope: Some("s".to_owned()),
            fetch: Some(fetch.shared()),
            signal: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        fetch.requests()[0].body,
        r#"{"10":1,"a":2,"v":1,"-0":0,"redirect_uris":["http://127.0.0.1/cb"],"application_type":"native","scope":"s"}"#
    );
}

/// 回归测试（评审 finding #2，minor）：`registration_endpoint` 的真值与
/// `new URL(String(v))` 语义。
#[tokio::test]
async fn register_client_follows_js_coercion_for_the_endpoint() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    let register = |metadata: AuthorizationServerMetadata| {
        register_client(
            "https://as.example",
            RegisterClientOptions {
                metadata: Some(metadata),
                client_metadata: client_metadata(json!({"redirect_uris": []})),
                scope: None,
                fetch: Some(fetch.shared()),
                signal: None,
            },
        )
    };

    // `""` 是假值 → “不支持 DCR”（而不是 `new URL("")` 的 TypeError）。
    let error = register(raw_metadata(json!({"registration_endpoint": ""})))
        .await
        .unwrap_err();
    assert!(
        error
            .message()
            .contains("set client_id and, if required, client_secret")
    );

    // 非字符串真值 → `new URL(String(5))` 的 TypeError。
    let error = register(raw_metadata(json!({"registration_endpoint": 5})))
        .await
        .unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(error.message().contains("registration_endpoint"));
    assert!(error.message().contains("complete HTTPS URL"));

    // `String(["https://…"])` 是合法 URL。
    register(raw_metadata(
        json!({"registration_endpoint": ["https://as.example/dcr"]}),
    ))
    .await
    .unwrap();
    assert_eq!(fetch.requests()[0].url, "https://as.example/dcr");
}

/// `redirect_uris` 的 `.some` 语义：非数组是 V8 的 TypeError
/// （`undefined`/`null` 的读取消息不同）。
#[tokio::test]
async fn register_client_reports_non_array_redirect_uris_like_js() {
    let fetch = MockFetch::new(|_| (201, json!({"client_id": "c"}).to_string()));
    let register = |client_metadata: OAuthClientMetadata| {
        register_client(
            "https://as.example",
            RegisterClientOptions {
                metadata: None,
                client_metadata,
                scope: None,
                fetch: Some(fetch.shared()),
                signal: None,
            },
        )
    };
    let error = register(OAuthClientMetadata::from_fields(
        match json!({"redirect_uris": null}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    ))
    .await
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Set redirect_uris to the callback URLs")
    );
    let error = register(OAuthClientMetadata::from_fields(
        match json!({"redirect_uris": "https://app.example/cb"}) {
            Value::Object(map) => map,
            _ => unreachable!(),
        },
    ))
    .await
    .unwrap_err();
    assert!(
        error
            .message()
            .contains("Set redirect_uris to the callback URLs")
    );
}

// -----------------------------------------------------------------------
// runFlow
// -----------------------------------------------------------------------

use crate::oauth::types::parse_protected_resource_metadata;

fn resource_metadata(resource: &str, scopes: Option<Value>) -> OAuthProtectedResourceMetadata {
    let mut value = json!({"resource": resource});
    if let (Value::Object(map), Some(scopes)) = (&mut value, scopes) {
        map.insert("scopes_supported".to_owned(), scopes);
    }
    parse_protected_resource_metadata(&value).unwrap()
}

impl TestProvider {
    fn with_client_metadata(mut self, metadata: OAuthClientMetadata) -> Self {
        self.client_metadata = metadata;
        self
    }
}

/// 完整 OAuth 服务器的路由（受保护资源 + 授权服务器元数据 + DCR + token）。
fn oauth_routes(
    origin: &str,
    server: &str,
) -> impl Fn(&RecordedRequest) -> (u16, String) + Send + Sync + 'static {
    let origin = origin.to_owned();
    let server = server.to_owned();
    move |request| match request.path().as_str() {
        "/.well-known/oauth-protected-resource/mcp" => (
            200,
            json!({
                "resource": server,
                "authorization_servers": [origin.clone()],
                "scopes_supported": ["org:read"],
            })
            .to_string(),
        ),
        "/.well-known/oauth-authorization-server" => (
            200,
            json!({
                "issuer": origin,
                "authorization_endpoint": format!("{origin}/authorize"),
                "token_endpoint": format!("{origin}/token"),
                "registration_endpoint": format!("{origin}/register"),
                "response_types_supported": ["code"],
                "token_endpoint_auth_methods_supported": ["none"],
                "code_challenge_methods_supported": ["S256"],
            })
            .to_string(),
        ),
        "/register" => {
            let mut body = request.body_json();
            if let Value::Object(map) = &mut body {
                map.insert(
                    "client_id".to_owned(),
                    Value::String("test-client".to_owned()),
                );
            }
            (201, body.to_string())
        }
        "/token" => (
            200,
            json!({"access_token": "at", "token_type": "Bearer", "refresh_token": "rt"})
                .to_string(),
        ),
        _ => (404, String::new()),
    }
}

fn query_value(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

#[tokio::test]
async fn run_flow_discovers_registers_and_redirects() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(oauth_routes(origin, server));
    let provider = TestProvider::new();
    provider.update(|state| {
        state.can_save_client = true;
        state.state = Some("expected-state".to_owned());
    });
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };
    let result = run_flow(&provider, &options).await.unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    assert_eq!(
        fetch.urls(),
        vec![
            "https://mcp.example/.well-known/oauth-protected-resource/mcp".to_owned(),
            "https://as.example/.well-known/oauth-authorization-server".to_owned(),
            "https://as.example/register".to_owned(),
        ]
    );
    let register = &fetch.requests()[2];
    let body = register.body_json();
    assert_eq!(body["scope"], "org:read");
    assert_eq!(body["application_type"], "native");
    assert_eq!(body["redirect_uris"], json!(["http://127.0.0.1/callback"]));

    let url = provider.authorization_url().expect("redirected");
    assert_eq!(url.origin().ascii_serialization(), "https://as.example");
    assert_eq!(url.path(), "/authorize");
    assert_eq!(
        query_value(&url, "client_id").as_deref(),
        Some("test-client")
    );
    assert_eq!(query_value(&url, "scope").as_deref(), Some("org:read"));
    assert_eq!(query_value(&url, "resource").as_deref(), Some(server));
    assert_eq!(
        query_value(&url, "state").as_deref(),
        Some("expected-state")
    );
    assert_eq!(
        query_value(&url, "redirect_uri").as_deref(),
        Some("http://127.0.0.1/callback")
    );
    assert_eq!(
        query_value(&url, "code_challenge_method").as_deref(),
        Some("S256")
    );
    let verifiers = provider.saved_verifiers();
    assert_eq!(verifiers.len(), 1);
    assert_eq!(
        query_value(&url, "code_challenge"),
        Some(BASE64URL.encode(Sha256::digest(verifiers[0].as_bytes())))
    );

    let saved = provider.saved_discovery();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].authorization_server_url, "https://as.example");
    assert_eq!(
        saved[0]
            .authorization_server_metadata
            .as_ref()
            .and_then(AuthorizationServerMetadata::issuer),
        Some("https://as.example")
    );
    assert_eq!(
        saved[0]
            .resource_metadata
            .as_ref()
            .and_then(|metadata| metadata.resource()),
        Some(server)
    );
    assert_eq!(saved[0].resource_metadata_url, None);
    // 客户端信息已持久化。
    assert!(
        provider
            .data
            .lock()
            .unwrap()
            .saved_clients
            .iter()
            .any(|client| client.client_id() == Some("test-client"))
    );
}

#[tokio::test]
async fn oauth_flow_accepts_private_endpoints_when_the_configured_source_allows_them() {
    struct PrivateEndpointFetch(Arc<MockFetch>);

    #[async_trait]
    impl McpFetch for PrivateEndpointFetch {
        async fn fetch(
            &self,
            url: &Url,
            init: FetchInit,
        ) -> Result<FetchResponse, McpTransportError> {
            self.0.fetch(url, init).await
        }

        async fn validate_target(
            &self,
            source: &Url,
            target: &Url,
        ) -> Result<(), McpTransportError> {
            assert_eq!(source.host_str(), Some("mcp.internal.example"));
            assert!(matches!(
                target.host_str(),
                Some("mcp.internal.example" | "10.0.0.2")
            ));
            Ok(())
        }
    }

    let server = "https://mcp.internal.example/mcp";
    let origin = "https://10.0.0.2";
    let fetch = MockFetch::new(oauth_routes(origin, server));
    let provider = TestProvider::new();
    provider.update(|state| state.can_save_client = true);
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(Arc::new(PrivateEndpointFetch(fetch.clone()))),
        ..OAuthFlowOptions::default()
    };
    assert_eq!(
        run_flow(&provider, &options).await.unwrap(),
        OAuthFlowResult::Redirect
    );
    assert_eq!(
        provider.authorization_url().unwrap().host_str(),
        Some("10.0.0.2")
    );
    assert_eq!(fetch.requests().len(), 3);
}

#[tokio::test]
async fn run_flow_uses_a_configured_metadata_document_without_caching_discovery() {
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(|request| match request.path().as_str() {
        "/.well-known/oauth-protected-resource/mcp" => (
            200,
            json!({
                "resource": "https://mcp.example/mcp",
                "authorization_servers": ["https://mcp.example"],
            })
            .to_string(),
        ),
        "/idp/metadata.json" => (
            200,
            json!({
                "issuer": "https://idp.example",
                "authorization_endpoint": "https://as.example/idp/authorize",
                "token_endpoint": "https://as.example/idp/token",
                "response_types_supported": ["code"],
            })
            .to_string(),
        ),
        _ => (404, String::new()),
    });
    let provider = TestProvider::new();
    provider.set_client(json!({"client_id": "client"}));
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        authorization_server_metadata_url: Some(
            Url::parse("https://as.example/idp/metadata.json").unwrap(),
        ),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };
    let result = run_flow(&provider, &options).await.unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    let url = provider.authorization_url().unwrap();
    assert_eq!(
        format!("{}{}", url.origin().ascii_serialization(), url.path()),
        "https://as.example/idp/authorize"
    );
    assert_eq!(
        query_value(&url, "resource").as_deref(),
        Some("https://mcp.example/mcp")
    );
    // 配置的文档不缓存发现结果。
    assert!(provider.saved_discovery().is_empty());
    assert_eq!(
        fetch.urls(),
        vec![
            "https://mcp.example/.well-known/oauth-protected-resource/mcp".to_owned(),
            "https://as.example/idp/metadata.json".to_owned(),
        ],
        "不请求 well-known 授权服务器元数据"
    );

    // 非 https（且非 loopback）的配置文档在发现之前就被拒。
    let insecure_fetch = MockFetch::new(|_| (500, String::new()));
    let error = authorize_mcp(
        &provider,
        &OAuthFlowOptions {
            server_url: server.to_owned(),
            authorization_server_metadata_url: Some(
                Url::parse("http://idp.example/metadata.json").unwrap(),
            ),
            fetch: Some(insecure_fetch.shared()),
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "OAuthInsecureEndpointError");
    assert!(insecure_fetch.requests().is_empty());
}

#[tokio::test]
async fn run_flow_falls_through_scope_sources_like_the_or_operator() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(|_| (404, String::new()));

    let run = |client_metadata: OAuthClientMetadata, scopes: Option<Value>, scope: Option<&str>| {
        let provider = TestProvider::new().with_client_metadata(client_metadata);
        provider.set_client(json!({"client_id": "client"}));
        let mut discovery = cached_discovery(origin, Some(metadata(origin)));
        discovery.resource_metadata = Some(resource_metadata(server, scopes));
        provider.set_discovery(discovery);
        let options = OAuthFlowOptions {
            server_url: server.to_owned(),
            scope: scope.map(str::to_owned),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        };
        let provider = Arc::new(provider);
        let provider_for_run = Arc::clone(&provider);
        async move {
            run_flow(provider_for_run.as_ref(), &options).await.unwrap();
            provider.authorization_url()
        }
    };

    // `scopes_supported` 有值时覆盖客户端元数据的 scope。
    let url = run(
        OAuthClientMetadata::default(),
        Some(json!(["a", "b"])),
        Some(""),
    )
    .await
    .unwrap();
    assert_eq!(query_value(&url, "scope").as_deref(), Some("a b"));

    // `scopes_supported: []` 拼出空串 → 落到 `clientMetadata.scope`。
    let url = run(
        client_metadata(json!({"scope": "fallback-scope"})),
        Some(json!([])),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        query_value(&url, "scope").as_deref(),
        Some("fallback-scope")
    );

    // 显式 options.scope 最优先。
    let url = run(
        client_metadata(json!({"scope": "fallback-scope"})),
        Some(json!(["a"])),
        Some("explicit"),
    )
    .await
    .unwrap();
    assert_eq!(query_value(&url, "scope").as_deref(), Some("explicit"));
}

#[tokio::test]
async fn run_flow_exchanges_a_code_only_when_iss_matches() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(|request| {
        if request.path() == "/token" {
            (
                200,
                json!({"access_token": "token", "token_type": "Bearer"}).to_string(),
            )
        } else {
            (404, String::new())
        }
    });

    async fn exchange(
        fetch: &Arc<MockFetch>,
        code: &str,
        iss: Option<&str>,
        iss_parameter_supported: bool,
        with_metadata: bool,
    ) -> (Result<OAuthFlowResult, OAuthFailure>, Arc<TestProvider>) {
        let origin = "https://as.example";
        let provider = Arc::new(TestProvider::new());
        provider.set_client(json!({"client_id": "client"}));
        provider.update(|state| state.verifier = Some("verifier".to_owned()));
        let mut server_metadata = None;
        if with_metadata {
            let mut value = metadata(origin);
            value.set(
                "authorization_response_iss_parameter_supported",
                json!(iss_parameter_supported),
            );
            server_metadata = Some(value);
        }
        provider.set_discovery(cached_discovery(origin, server_metadata));
        let options = OAuthFlowOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            authorization_code: Some(code.to_owned()),
            iss: iss.map(str::to_owned),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        };
        let result = run_flow(provider.as_ref(), &options).await;
        (result, provider)
    }

    let (result, _) = exchange(
        &fetch,
        "other",
        Some("https://attacker.example"),
        false,
        true,
    )
    .await;
    assert_eq!(result.unwrap_err().name(), "OAuthIssuerMismatchError");
    let (result, _) = exchange(&fetch, "missing", None, true, true).await;
    assert_eq!(result.unwrap_err().name(), "OAuthIssuerMismatchError");
    let (result, provider) = exchange(&fetch, "matching", Some(origin), true, true).await;
    assert_eq!(result.unwrap(), OAuthFlowResult::Authorized);
    assert_eq!(
        provider
            .tokens()
            .and_then(|tokens| tokens.access_token().map(str::to_owned)),
        Some("token".to_owned())
    );
    let (result, _) = exchange(&fetch, "omitted", None, false, true).await;
    assert_eq!(result.unwrap(), OAuthFlowResult::Authorized);
    let (result, _) = exchange(
        &fetch,
        "unverifiable",
        Some("https://attacker.example"),
        false,
        false,
    )
    .await;
    assert_eq!(result.unwrap_err().name(), "OAuthIssuerMismatchError");
    let (result, _) = exchange(&fetch, "no-metadata", None, false, false).await;
    assert_eq!(result.unwrap(), OAuthFlowResult::Authorized);

    let codes: Vec<String> = fetch
        .requests()
        .into_iter()
        .filter(|request| request.path() == "/token")
        .filter_map(|request| request.param("code"))
        .collect();
    assert_eq!(codes, ["matching", "omitted", "no-metadata"]);
    let _ = server;
}

/// 回归测试（评审 finding #2，minor）：`authorization_response_iss_parameter_supported`
/// 是真值判定（`typeof === "boolean"` 的校验只发生在解析器里）。
#[tokio::test]
async fn run_flow_treats_a_non_boolean_iss_flag_as_truthy() {
    let fetch = MockFetch::new(|request| {
        if request.path() == "/token" {
            (
                200,
                json!({"access_token": "token", "token_type": "Bearer"}).to_string(),
            )
        } else {
            (404, String::new())
        }
    });
    let mut server_metadata = metadata("https://as.example");
    server_metadata.set(
        "authorization_response_iss_parameter_supported",
        json!("false"),
    );
    let provider = TestProvider::new();
    provider.set_client(json!({"client_id": "client"}));
    provider.update(|state| state.verifier = Some("verifier".to_owned()));
    provider.set_discovery(cached_discovery(
        "https://as.example",
        Some(server_metadata),
    ));
    let error = run_flow(
        &provider,
        &OAuthFlowOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            authorization_code: Some("code".to_owned()),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "OAuthIssuerMismatchError");
    assert!(fetch.requests().is_empty(), "iss 不匹配时不发令牌请求");
}

/// 回归测试（评审 finding #5，minor）：`existing?.refresh_token` 与
/// `withScope(tokens, existing.scope)` 使用原始值（真值与 `String()`），
/// 非字符串的 refresh token 仍然发起刷新，非字符串的已授予 scope 原样保存。
#[tokio::test]
async fn run_flow_refreshes_with_a_truthy_non_string_refresh_token() {
    let origin = "https://as.example";
    let fetch = MockFetch::new(|_| {
        (
            200,
            json!({"access_token": "a2", "token_type": "Bearer"}).to_string(),
        )
    });
    let provider = TestProvider::new();
    provider.set_client(json!({"client_id": "client"}));
    // 手工构造的令牌（`parseOAuthTokens` 会拒绝非字符串 scope）。
    provider.update(|state| {
        state.tokens = Some(OAuthTokens::from_fields(
            match json!({
                "access_token": "a1",
                "refresh_token": 5,
                "token_type": "Bearer",
                "scope": 5,
            }) {
                Value::Object(map) => map,
                _ => unreachable!(),
            },
        ));
    });
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let result = run_flow(
        &provider,
        &OAuthFlowOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(result, OAuthFlowResult::Authorized);
    // `URLSearchParams({refresh_token: 5})` → `"5"`。
    assert_eq!(
        fetch.requests()[0].param("refresh_token").as_deref(),
        Some("5")
    );
    let saved = provider.tokens().expect("saved tokens");
    assert_eq!(saved.access_token(), Some("a2"));
    // TS 的 `{refresh_token: 5, ...tokens}` 会保留原始 5；Rust 的
    // `RefreshAuthorizationOptions.refresh_token: String` 只能携带 `String()` 结果。
    assert_eq!(saved.get("refresh_token"), Some(&json!("5")));
    // `withScope(tokens, 5)` 原样补上非字符串的已授予 scope。
    assert_eq!(saved.get("scope"), Some(&json!(5)));
}

#[tokio::test]
async fn run_flow_refreshes_and_falls_back_per_the_error_rules() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let provider = || {
        let provider = TestProvider::new();
        provider.set_client(json!({"client_id": "client"}));
        provider.set_tokens(json!({
            "access_token": "a1",
            "refresh_token": "r1",
            "token_type": "Bearer",
            "scope": "old-scope",
        }));
        provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
        provider
    };
    let options = |fetch: Arc<dyn McpFetch>| OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(fetch),
        ..OAuthFlowOptions::default()
    };

    // 成功：服务端没返回 scope → 保留旧 scope；rotate 的 refresh_token 胜出。
    let fetch = MockFetch::new(|request| {
        if request.path() == "/token" {
            (
                200,
                json!({"access_token": "a2", "refresh_token": "r2", "token_type": "Bearer"})
                    .to_string(),
            )
        } else {
            (404, String::new())
        }
    });
    let test_provider = provider();
    let result = run_flow(&test_provider, &options(fetch.shared()))
        .await
        .unwrap();
    assert_eq!(result, OAuthFlowResult::Authorized);
    let saved = test_provider.tokens().unwrap();
    assert_eq!(saved.access_token(), Some("a2"));
    assert_eq!(saved.refresh_token(), Some("r2"));
    assert_eq!(saved.scope(), Some("old-scope"));
    let refresh_request = fetch
        .requests()
        .into_iter()
        .find(|request| request.path() == "/token")
        .unwrap();
    assert_eq!(
        refresh_request.param("grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        refresh_request.param("refresh_token").as_deref(),
        Some("r1")
    );

    // `server_error` → 回落到新的授权。
    let fetch = MockFetch::new(|_| (500, "boom".to_owned()));
    let test_provider = provider();
    let result = run_flow(&test_provider, &options(fetch.shared()))
        .await
        .unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    assert!(test_provider.authorization_url().is_some());
    assert_eq!(test_provider.tokens().unwrap().access_token(), Some("a1"));

    // 非 `server_error` 的 OAuthError → 重新抛出，不回落。
    let fetch = MockFetch::new(|_| (400, json!({"error": "invalid_grant"}).to_string()));
    let test_provider = provider();
    let error = run_flow(&test_provider, &options(fetch.shared()))
        .await
        .unwrap_err();
    assert_eq!(error.as_oauth().unwrap().code, "invalid_grant");
    assert!(test_provider.authorization_url().is_none());

    // 不安全的令牌端点 → 重新抛出。
    let mut insecure_metadata = metadata(origin);
    insecure_metadata.set("token_endpoint", json!("http://as.example/token"));
    let fetch = MockFetch::new(|_| (200, String::new()));
    let test_provider = provider();
    test_provider.set_discovery(cached_discovery(origin, Some(insecure_metadata)));
    let error = run_flow(&test_provider, &options(fetch.shared()))
        .await
        .unwrap_err();
    assert_eq!(error.name(), "OAuthInsecureEndpointError");
    assert!(test_provider.authorization_url().is_none());

    // 信号已 abort → 重新抛出（即使只是 `server_error` 也不回落）。
    let stalling = StallingFetch::new();
    let signal = CancellationToken::new();
    signal.cancel();
    let test_provider = provider();
    let error = run_flow(
        &test_provider,
        &OAuthFlowOptions {
            signal: Some(signal),
            ..options(stalling.shared())
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.name(), "AbortError");
    assert!(test_provider.authorization_url().is_none());
    assert_eq!(stalling.urls(), vec!["https://as.example/token".to_owned()]);
}

#[tokio::test]
async fn run_flow_falls_back_when_saving_refreshed_tokens_fails() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let test_provider = TestProvider::new();
    test_provider.set_client(json!({"client_id": "client"}));
    test_provider.set_tokens(json!({
        "access_token": "a1",
        "refresh_token": "r1",
        "token_type": "Bearer",
    }));
    test_provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    // TS 的 try 块同时包住 `refreshAuthorization` 与 `provider.saveTokens`：保存失败也按
    // 同一套规则回落（普通 Error 且未 abort → 回落到新的授权流程）。
    test_provider.update(|state| state.fail_save_tokens = true);
    let fetch = MockFetch::new(|request| {
        if request.path() == "/token" {
            (
                200,
                json!({"access_token": "a2", "refresh_token": "r2", "token_type": "Bearer"})
                    .to_string(),
            )
        } else {
            (404, String::new())
        }
    });
    let result = run_flow(
        &test_provider,
        &OAuthFlowOptions {
            server_url: server.to_owned(),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    assert!(test_provider.authorization_url().is_some());
    // 保存失败：旧令牌保持原样。
    let tokens = test_provider.tokens().unwrap();
    assert_eq!(tokens.access_token(), Some("a1"));
    assert_eq!(tokens.refresh_token(), Some("r1"));
}

#[tokio::test]
async fn run_flow_reports_missing_or_unpersistable_client_information() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(|_| (404, String::new()));
    let options = |authorization_code: Option<&str>| OAuthFlowOptions {
        server_url: server.to_owned(),
        authorization_code: authorization_code.map(str::to_owned),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };

    // code exchange 但没有客户端信息。
    let provider = TestProvider::new();
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let error = run_flow(&provider, &options(Some("code")))
        .await
        .unwrap_err();
    assert_eq!(
        error.message(),
        "OAuth client information is missing during code exchange"
    );

    // 无授权码、又不能持久化注册结果。
    let provider = TestProvider::new();
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let error = run_flow(&provider, &options(None)).await.unwrap_err();
    assert!(
        error
            .message()
            .contains("use a provider that can save registered client information")
    );
}

#[tokio::test]
async fn run_flow_uses_a_client_metadata_document_as_the_client_id() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";
    let fetch = MockFetch::new(|_| (404, String::new()));
    let provider = TestProvider::new();
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    provider.update(|state| {
        state.client_document = Some(OAuthClientMetadataDocument {
            url: "https://client.example/client.json".to_owned(),
            redirect_url: "https://client.example/callback".to_owned(),
        })
    });
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };
    let result = run_flow(&provider, &options).await.unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    let url = provider.authorization_url().unwrap();
    assert_eq!(
        query_value(&url, "client_id").as_deref(),
        Some("https://client.example/client.json")
    );
    assert_eq!(
        query_value(&url, "redirect_uri").as_deref(),
        Some("https://client.example/callback")
    );
    // 文档不作为客户端信息存储。
    assert!(provider.data.lock().unwrap().saved_clients.is_empty());

    for invalid in ["https://client.example/", "http://client.example/x.json"] {
        let provider = TestProvider::new();
        provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
        provider.update(|state| {
            state.client_document = Some(OAuthClientMetadataDocument {
                url: invalid.to_owned(),
                redirect_url: "https://client.example/cb".to_owned(),
            })
        });
        let error = run_flow(&provider, &options).await.unwrap_err();
        assert_eq!(error.message(), "Invalid OAuth client metadata URL");
    }
}

// -----------------------------------------------------------------------
// authorizeMcp 的重试规则
// -----------------------------------------------------------------------

#[tokio::test]
async fn authorize_mcp_retries_once_after_invalidating_credentials() {
    let origin = "https://as.example";
    let server = "https://mcp.example/mcp";

    // `invalid_client` → `invalidateCredentials("all")` 后重新注册。
    let routes = oauth_routes(origin, server);
    let fetch = MockFetch::new(move |request| match request.path().as_str() {
        "/token" => (400, json!({"error": "invalid_client"}).to_string()),
        _ => routes(request),
    });
    let provider = TestProvider::new();
    provider.update(|state| state.can_save_client = true);
    provider.set_client(json!({"client_id": "old-client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };
    let result = authorize_mcp(&provider, &options).await.unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    assert_eq!(provider.invalidations(), vec![CredentialKind::All]);
    let token_requests = fetch
        .requests()
        .into_iter()
        .filter(|request| request.path() == "/token")
        .count();
    assert_eq!(token_requests, 1, "只重试一次");
    assert_eq!(
        query_value(&provider.authorization_url().unwrap(), "client_id").as_deref(),
        Some("test-client")
    );

    // `invalid_grant` → `invalidateCredentials("tokens")`，保留客户端信息。
    let routes = oauth_routes(origin, server);
    let fetch = MockFetch::new(move |request| match request.path().as_str() {
        "/token" => (400, json!({"error": "invalid_grant"}).to_string()),
        _ => routes(request),
    });
    let provider = TestProvider::new();
    provider.update(|state| state.can_save_client = true);
    provider.set_client(json!({"client_id": "client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let options = OAuthFlowOptions {
        server_url: server.to_owned(),
        fetch: Some(fetch.shared()),
        ..OAuthFlowOptions::default()
    };
    let result = authorize_mcp(&provider, &options).await.unwrap();
    assert_eq!(result, OAuthFlowResult::Redirect);
    assert_eq!(provider.invalidations(), vec![CredentialKind::Tokens]);
    assert_eq!(
        fetch
            .requests()
            .into_iter()
            .filter(|request| request.path() == "/token")
            .count(),
        1
    );
    assert_eq!(
        fetch
            .requests()
            .into_iter()
            .filter(|request| request.path() == "/register")
            .count(),
        0,
        "客户端信息保留，不需要重新注册"
    );
    assert_eq!(
        query_value(&provider.authorization_url().unwrap(), "client_id").as_deref(),
        Some("client")
    );

    // 其他 OAuthError 不重试。
    let fetch = MockFetch::new(|request| match request.path().as_str() {
        "/token" => (400, json!({"error": "invalid_scope"}).to_string()),
        _ => (404, String::new()),
    });
    let provider = TestProvider::new();
    provider.set_client(json!({"client_id": "client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let error = authorize_mcp(
        &provider,
        &OAuthFlowOptions {
            server_url: server.to_owned(),
            fetch: Some(fetch.shared()),
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.as_oauth().unwrap().code, "invalid_scope");
    assert!(provider.invalidations().is_empty());
}

// -----------------------------------------------------------------------
// adaptOAuthProvider
// -----------------------------------------------------------------------

#[tokio::test]
async fn adapt_oauth_provider_returns_the_access_token() {
    let provider = Arc::new(TestProvider::new());
    provider.set_tokens(json!({"access_token": "a1", "token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    assert_eq!(auth.token().await.as_deref(), Some("a1"));
    provider.update(|state| state.tokens = None);
    assert_eq!(auth.token().await, None);
}

/// 评审 finding（minor）：`tokens()` 读取失败在冻结的 `AuthProvider::token` 签名
/// （`Option<String>`，§12）里没有错误出口，按「没有令牌」处理。TS 会把 store 的 rejection
/// 原样抛给请求方；该偏差登记在模块文档的「已知偏差」一节，这里钉住 Rust 侧的行为。
#[tokio::test]
async fn adapt_oauth_provider_treats_a_failing_token_store_as_no_token() {
    let provider = Arc::new(TestProvider::new());
    provider.set_tokens(json!({"access_token": "a1", "token_type": "Bearer"}));
    provider.update(|state| state.fail_tokens_load = true);
    let auth = adapt_oauth_provider(provider);
    assert_eq!(auth.token().await, None);
}

#[tokio::test]
async fn adapt_oauth_provider_shares_one_refresh_between_concurrent_401s() {
    let origin = "https://as.example";
    let fetch = MockFetch::new(|request| {
        if request.path() == "/token" {
            (
                200,
                json!({
                    "access_token": "a2",
                    "refresh_token": "r2",
                    "token_type": "Bearer",
                    "expires_in": 3600,
                })
                .to_string(),
            )
        } else {
            (404, String::new())
        }
    });
    let delayed: Arc<dyn McpFetch> = Arc::new(DelayedFetch {
        inner: Arc::clone(&fetch),
        delay: Duration::from_millis(20),
    });
    let provider = Arc::new(TestProvider::new());
    provider.set_client(json!({"client_id": "client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let auth = adapt_oauth_provider(provider.clone());

    let context = |token: &str| {
        unauthorized_context(
            "https://mcp.example/mcp",
            Arc::clone(&delayed),
            Some(token),
            "Bearer",
        )
    };
    let (first, second) = tokio::join!(
        auth.on_unauthorized(context("a1")),
        auth.on_unauthorized(context("a1"))
    );
    first.unwrap();
    second.unwrap();
    // 迟到的旧 token 401：当前令牌已经变了，不再刷新。
    auth.on_unauthorized(context("a1")).await.unwrap();

    let token_requests: Vec<RecordedRequest> = fetch
        .requests()
        .into_iter()
        .filter(|request| request.path() == "/token")
        .collect();
    assert_eq!(token_requests.len(), 1, "并发 401 共享一次刷新");
    assert_eq!(
        token_requests[0].param("refresh_token").as_deref(),
        Some("r1")
    );
    assert_eq!(auth.token().await.as_deref(), Some("a2"));
    assert_eq!(
        provider
            .tokens()
            .and_then(|tokens| tokens.refresh_token().map(str::to_owned)),
        Some("r2".to_owned())
    );
}

/// 回归测试（评审 finding #3，minor）：TS 的 `inFlight` 是**已启动**的 promise，
/// 发起它的请求被 abort（future 被丢弃）时刷新仍会跑完并保存 rotate 后的令牌。
#[tokio::test]
async fn adapt_oauth_provider_completes_a_refresh_after_the_caller_is_dropped() {
    let origin = "https://as.example";
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let fetch = Arc::new(GatedFetch {
        requests: Arc::new(StdMutex::new(Vec::new())),
        gate: Arc::clone(&gate),
        status: 200,
        body: json!({
            "access_token": "a2",
            "refresh_token": "r2",
            "token_type": "Bearer",
            "expires_in": 3600,
        })
        .to_string(),
    });
    let provider = Arc::new(TestProvider::new());
    provider.set_client(json!({"client_id": "client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let auth = adapt_oauth_provider(provider.clone());

    let task_auth = Arc::clone(&auth);
    let task_fetch: Arc<dyn McpFetch> = Arc::clone(&fetch) as Arc<dyn McpFetch>;
    let handle = tokio::spawn(async move {
        task_auth
            .on_unauthorized(unauthorized_context(
                "https://mcp.example/mcp",
                task_fetch,
                Some("a1"),
                "Bearer",
            ))
            .await
    });
    let mut spins = 0;
    while fetch.requests.lock().unwrap().is_empty() {
        spins += 1;
        assert!(spins < 100_000, "refresh never started");
        tokio::task::yield_now().await;
    }
    // 传输层在请求被 abort 时会丢弃 `onUnauthorized` 的 future。
    handle.abort();
    let _ = handle.await;
    gate.add_permits(1);
    spins = 0;
    while provider.saved_tokens().is_empty() {
        spins += 1;
        assert!(spins < 100_000, "background refresh never saved tokens");
        tokio::task::yield_now().await;
    }
    let saved = provider.saved_tokens();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].access_token(), Some("a2"));
    assert_eq!(saved[0].refresh_token(), Some("r2"));
}

#[tokio::test]
async fn adapt_oauth_provider_asks_for_a_step_up_when_the_server_needs_more_scope() {
    let origin = "https://as.example";
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_client(json!({"client_id": "client"}));
    provider.set_tokens(json!({
        "access_token": "a1",
        "refresh_token": "r1",
        "token_type": "Bearer",
        "scope": "repo read:org",
    }));
    provider.set_discovery(cached_discovery(origin, Some(metadata(origin))));
    let auth = adapt_oauth_provider(provider.clone());
    let mut context = unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("a1"),
        r#"Bearer error="insufficient_scope", scope="repo admin""#,
    );
    context.status = 403;
    let error = auth.on_unauthorized(context).await.unwrap_err();
    assert_eq!(error.name(), "McpOAuthAuthorizationRequiredError");
    assert!(error.is_oauth_authorization_required());
    let url = provider.authorization_url().expect("redirected");
    assert_eq!(
        query_value(&url, "scope").as_deref(),
        Some("repo read:org admin")
    );
    // 工作授权保留到用户批准新 scope 为止。
    assert_eq!(provider.tokens().unwrap().access_token(), Some("a1"));
    assert!(fetch.requests().is_empty(), "skipRefresh 不请求令牌端点");
}

#[tokio::test]
async fn adapt_oauth_provider_does_nothing_when_another_request_already_refreshed() {
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider
        .set_tokens(json!({"access_token": "a2", "refresh_token": "r2", "token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    auth.on_unauthorized(unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("a1"),
        "Bearer",
    ))
    .await
    .unwrap();
    assert!(fetch.requests().is_empty());
    assert_eq!(auth.token().await.as_deref(), Some("a2"));
}

/// 评审 finding 5（minor）：`current !== undefined` 判的是**属性存在**，不是"非空字符串"。
/// 手写 `mcp-auth.json` 里 `access_token` 为数字/`null` 时 TS 仍然认为"有当前值"，
/// `current !== context.token` → 直接重试、**不**刷新。修复前 Rust 用 `access_token()`
/// 读成 `None`，于是错误地启动一次刷新。
#[tokio::test]
async fn adapt_oauth_provider_treats_defined_non_string_tokens_as_current() {
    // 数字：TS `43 !== "42"` → 另一个请求已经换过令牌 → 直接重试。
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_raw_tokens(json!({"access_token": 43, "token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    auth.on_unauthorized(unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("42"),
        "Bearer",
    ))
    .await
    .unwrap();
    assert!(fetch.requests().is_empty(), "no refresh must start");
    assert_eq!(auth.token().await.as_deref(), Some("43"));

    // `null` 也是"已定义"（`null !== undefined`）且与字符串 context.token 不同。
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_raw_tokens(json!({"access_token": null, "token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    auth.on_unauthorized(unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("a1"),
        "Bearer",
    ))
    .await
    .unwrap();
    assert!(fetch.requests().is_empty(), "no refresh must start");
    assert_eq!(auth.token().await, None);

    // 反例：`access_token` 键缺失 → `current === undefined` → 走刷新（开始发现请求）。
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_raw_tokens(json!({"token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    let _ = auth
        .on_unauthorized(unauthorized_context(
            "https://mcp.example/mcp",
            fetch.shared(),
            Some("a1"),
            "Bearer",
        ))
        .await;
    assert!(
        !fetch.requests().is_empty(),
        "a missing access_token must start the refresh flow"
    );

    // 存储里仍是同一个非字符串值（`43 === 43`）→ `current === context.token` → 刷新。
    // Rust 的 `context.token` 已被归一化成 `"43"`，同一套归一化后仍然相等。
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_raw_tokens(json!({"access_token": 43, "token_type": "Bearer"}));
    let auth = adapt_oauth_provider(provider.clone());
    let _ = auth
        .on_unauthorized(unauthorized_context(
            "https://mcp.example/mcp",
            fetch.shared(),
            Some("43"),
            "Bearer",
        ))
        .await;
    assert!(
        !fetch.requests().is_empty(),
        "an unchanged non-string token must refresh"
    );
}

/// 评审 finding 5（minor，续）：step-up 把 `granted.scope` **原样**交给
/// `scope?.split(/\s+/)`；非字符串（`null`/缺失除外）抛
/// `TypeError: scope?.split is not a function`，且在 `authorizeMcp` 之前发生。
/// 没有 challenged scope 时 TS 在**读取 granted 之前**就返回 `undefined`（`if (!challenged)`），
/// 因此非字符串 scope 不会报错。
#[tokio::test]
async fn adapt_oauth_provider_step_up_rejects_a_non_string_scope() {
    let fetch = MockFetch::new(|_| (500, String::new()));
    let provider = Arc::new(TestProvider::new());
    provider.set_raw_tokens(json!({
        "access_token": "a1",
        "token_type": "Bearer",
        "scope": 5,
    }));
    let auth = adapt_oauth_provider(provider.clone());
    let mut context = unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("a1"),
        r#"Bearer error="insufficient_scope", scope="repo""#,
    );
    context.status = 403;
    let error = auth.on_unauthorized(context).await.unwrap_err();
    assert_eq!(error.name(), "TypeError");
    assert!(error.to_string().contains("saved OAuth scope is invalid"));
    assert!(error.to_string().contains("Sign in again"));
    assert!(
        fetch.requests().is_empty(),
        "the TypeError precedes authorizeMcp"
    );

    // 没有 challenged scope：不碰 `granted.scope`，走正常的 step-up 授权。
    let mut no_scope = unauthorized_context(
        "https://mcp.example/mcp",
        fetch.shared(),
        Some("a1"),
        r#"Bearer error="insufficient_scope""#,
    );
    no_scope.status = 403;
    let error = auth.on_unauthorized(no_scope).await.unwrap_err();
    assert!(
        !error.is_type_error(),
        "step-up must not read a non-string scope without a challenge scope: {error:?}"
    );
}

// -----------------------------------------------------------------------
// AbortSignal
// -----------------------------------------------------------------------

#[tokio::test]
async fn run_flow_stops_when_the_signal_aborts_without_redirecting() {
    // 发现阶段被 abort：不回落，也不保存 verifier/重定向。
    let stalling = StallingFetch::new();
    let provider = Arc::new(TestProvider::new());
    let signal = CancellationToken::new();
    let options = OAuthFlowOptions {
        server_url: "https://mcp.example/mcp".to_owned(),
        fetch: Some(stalling.shared()),
        signal: Some(signal.clone()),
        ..OAuthFlowOptions::default()
    };
    let task_provider = Arc::clone(&provider);
    let task_options = options.clone();
    let handle =
        tokio::spawn(async move { authorize_mcp(task_provider.as_ref(), &task_options).await });
    let mut spins = 0;
    while stalling.urls().is_empty() {
        spins += 1;
        assert!(spins < 100_000, "flow never started");
        tokio::task::yield_now().await;
    }
    signal.cancel();
    let error = handle.await.unwrap().unwrap_err();
    assert_eq!(error.name(), "AbortError");
    assert!(provider.authorization_url().is_none());
    assert!(provider.saved_verifiers().is_empty());
    assert_eq!(
        stalling.urls()[0],
        "https://mcp.example/.well-known/oauth-protected-resource/mcp"
    );

    // 刷新阶段被 abort：即使只是网络错误也不回落到新授权。
    let stalling = StallingFetch::new();
    let provider = Arc::new(TestProvider::new());
    provider.set_client(json!({"client_id": "client"}));
    provider
        .set_tokens(json!({"access_token": "a1", "refresh_token": "r1", "token_type": "Bearer"}));
    provider.set_discovery(cached_discovery(
        "https://as.example",
        Some(metadata("https://as.example")),
    ));
    let signal = CancellationToken::new();
    let options = OAuthFlowOptions {
        server_url: "https://mcp.example/mcp".to_owned(),
        fetch: Some(stalling.shared()),
        signal: Some(signal.clone()),
        ..OAuthFlowOptions::default()
    };
    let task_provider = Arc::clone(&provider);
    let task_options = options.clone();
    let handle =
        tokio::spawn(async move { authorize_mcp(task_provider.as_ref(), &task_options).await });
    let mut spins = 0;
    while stalling.urls().is_empty() {
        spins += 1;
        assert!(spins < 100_000, "flow never started");
        tokio::task::yield_now().await;
    }
    signal.cancel();
    let error = handle.await.unwrap().unwrap_err();
    assert_eq!(error.name(), "AbortError");
    assert!(provider.authorization_url().is_none());
    assert_eq!(stalling.urls()[0], "https://as.example/token");
}
