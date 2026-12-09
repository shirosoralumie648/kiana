use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value};
use url::Url;

use crate::oauth::discovery::{invalid_url, js_url};
use crate::oauth::errors::OAuthFailure;
use crate::oauth::flow::{CredentialKind, OAuthClientMetadataDocument, OAuthClientProvider};
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthClientMetadata,
    OAuthDiscoveryState, OAuthTokens,
};

use super::{
    ClientMetadataDocumentFn, McpOAuthProvider, McpOAuthProviderOptions, McpOAuthStateStore,
    MemoryOAuthStateStore, OnRedirectFn,
};

impl McpOAuthProviderOptions {
    /// 必填的四个参数；其余字段用结构体字面量或 `with_*` 补。
    pub fn new(
        server_url: impl Into<String>,
        redirect_url: impl Into<String>,
        client_metadata: OAuthClientMetadata,
        on_redirect: OnRedirectFn,
    ) -> Self {
        McpOAuthProviderOptions {
            server_url: server_url.into(),
            redirect_url: redirect_url.into(),
            client_metadata,
            client_metadata_document: None,
            client_id: None,
            client_secret: None,
            store: None,
            on_redirect,
        }
    }

    /// 设置 `clientMetadataDocument`。
    pub fn with_client_metadata_document(mut self, document: ClientMetadataDocumentFn) -> Self {
        self.client_metadata_document = Some(document);
        self
    }

    /// 设置 `clientId`/`clientSecret`。
    ///
    /// 空串的 `clientId` 等于没配置（JS 假值，`new` 里会过滤掉）；空串的 `clientSecret`
    /// 同样被丢弃，于是默认认证方式是 `none` 而不是 `client_secret_post`。
    pub fn with_client(
        mut self,
        client_id: impl Into<String>,
        client_secret: Option<String>,
    ) -> Self {
        self.client_id = Some(client_id.into());
        self.client_secret = client_secret;
        self
    }

    /// 设置状态存储。
    pub fn with_store(mut self, store: Arc<dyn McpOAuthStateStore>) -> Self {
        self.store = Some(store);
        self
    }
}

impl McpOAuthProvider {
    /// `new McpOAuthProvider(options)`。
    ///
    /// 构造过程不碰 store，只做三件纯计算：规范化 `serverUrl`、补齐 `clientMetadata` 的默认值、
    /// 按 `clientId`/`clientSecret` 生成 `configured_client`（空串按 JS 假值丢弃）。
    /// MCP 服务 URL 无法解析时返回 TypeError，并指出需要修复的配置。
    pub fn new(options: McpOAuthProviderOptions) -> Result<Self, OAuthFailure> {
        // `String(new URL(options.serverUrl))`：规范化 href。
        let server_url = js_url::parse(&options.server_url)
            .map_err(|()| invalid_url("MCP server URL"))?
            .to_string();
        // `String(options.redirectUrl)`：字符串原样。
        let redirect_url = options.redirect_url;
        let client_secret = options.client_secret.filter(|secret| !secret.is_empty());
        let client_metadata = normalize_client_metadata(
            &options.client_metadata,
            &redirect_url,
            client_secret.is_some(),
        );
        // `options.clientId ? { client_id, ...(clientSecret ? { client_secret } : {}) } : undefined`
        // —— 空串是 JS 假值，等同于没有配置客户端。
        let configured_client = options
            .client_id
            .filter(|client_id| !client_id.is_empty())
            .map(|client_id| {
                let mut fields = Map::new();
                fields.insert("client_id".to_owned(), Value::String(client_id));
                if let Some(client_secret) = client_secret {
                    fields.insert("client_secret".to_owned(), Value::String(client_secret));
                }
                OAuthClientInformationMixed::from(fields)
            });
        Ok(McpOAuthProvider {
            redirect_url,
            client_metadata,
            client_metadata_document: options.client_metadata_document,
            server_url,
            configured_client,
            store: options
                .store
                .unwrap_or_else(|| Arc::new(MemoryOAuthStateStore::new())),
            on_redirect: options.on_redirect,
            writes: tokio::sync::Mutex::new(()),
        })
    }

    /// 本 provider 绑定的服务器 URL（规范化 href）。
    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    /// `readonly redirectUrl`。
    pub fn redirect_url(&self) -> &str {
        &self.redirect_url
    }

    /// `readonly clientMetadata`（默认值已补齐）。
    pub fn client_metadata(&self) -> &OAuthClientMetadata {
        &self.client_metadata
    }

    /// `clientInformation()`：配置的客户端优先，不读存储。
    ///
    /// 配置了客户端时返回它的克隆：不取写锁、也不受写链毒化影响；未配置时才走 `load()`
    /// （因此受 URL 绑定与毒化约束）。
    pub async fn client_information(
        &self,
    ) -> Result<Option<OAuthClientInformationMixed>, OAuthFailure> {
        if let Some(client) = &self.configured_client {
            return Ok(Some(client.clone()));
        }
        Ok(self.load().await?.client_information)
    }

    /// `saveClientInformation(information)`：配置了客户端时 no-op。
    ///
    /// no-op 分支直接返回 `Ok(())`，不取锁也不碰存储，所以写链毒化后仍然成功；未配置时走
    /// `update`，失败会毒化写链。
    pub async fn save_client_information(
        &self,
        information: &OAuthClientInformationMixed,
    ) -> Result<(), OAuthFailure> {
        if self.configured_client.is_some() {
            return Ok(());
        }
        let information = information.clone();
        self.update(move |mut value| {
            value.client_information = Some(information);
            value.clear_explicit_null("clientInformation");
            value
        })
        .await
    }

    /// `redirectToAuthorization(url)`：交给 `onRedirect`。
    ///
    /// 回调在写锁之外 await，允许它执行任意异步工作（打开浏览器、记录 URL）；它的错误原样
    /// 返回，不改变持久化状态，也不会毒化写链。
    pub async fn redirect_to_authorization(&self, url: &Url) -> Result<(), OAuthFailure> {
        (self.on_redirect)(url.clone()).await
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl OAuthClientProvider for McpOAuthProvider {
    fn redirect_url(&self) -> &str {
        &self.redirect_url
    }

    fn client_metadata(&self) -> &OAuthClientMetadata {
        &self.client_metadata
    }

    fn client_metadata_document(
        &self,
        metadata: Option<&AuthorizationServerMetadata>,
    ) -> Result<Option<OAuthClientMetadataDocument>, OAuthFailure> {
        match &self.client_metadata_document {
            Some(document) => document(metadata),
            None => Ok(None),
        }
    }

    async fn state(&self) -> Result<Option<String>, OAuthFailure> {
        McpOAuthProvider::state(self).await.map(Some)
    }

    async fn client_information(
        &self,
    ) -> Result<Option<OAuthClientInformationMixed>, OAuthFailure> {
        McpOAuthProvider::client_information(self).await
    }

    async fn save_client_information(
        &self,
        information: &OAuthClientInformationMixed,
    ) -> Result<(), OAuthFailure> {
        McpOAuthProvider::save_client_information(self, information).await
    }

    fn has_save_client_information(&self) -> bool {
        true
    }

    async fn tokens(&self) -> Result<Option<OAuthTokens>, OAuthFailure> {
        McpOAuthProvider::tokens(self).await
    }

    async fn save_tokens(&self, tokens: &OAuthTokens) -> Result<(), OAuthFailure> {
        McpOAuthProvider::save_tokens(self, tokens).await
    }

    async fn redirect_to_authorization(&self, url: &Url) -> Result<(), OAuthFailure> {
        McpOAuthProvider::redirect_to_authorization(self, url).await
    }

    async fn save_code_verifier(&self, verifier: &str) -> Result<(), OAuthFailure> {
        McpOAuthProvider::save_code_verifier(self, verifier).await
    }

    async fn code_verifier(&self) -> Result<String, OAuthFailure> {
        McpOAuthProvider::code_verifier(self).await
    }

    async fn invalidate_credentials(&self, kind: CredentialKind) -> Result<(), OAuthFailure> {
        McpOAuthProvider::invalidate_credentials(self, kind).await
    }

    async fn save_discovery_state(&self, state: &OAuthDiscoveryState) -> Result<(), OAuthFailure> {
        McpOAuthProvider::save_discovery_state(self, state).await
    }

    async fn discovery_state(&self) -> Result<Option<OAuthDiscoveryState>, OAuthFailure> {
        McpOAuthProvider::discovery_state(self).await
    }
}

impl std::fmt::Debug for McpOAuthProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthProvider")
            .field("server_url", &self.server_url)
            .field("redirect_url", &self.redirect_url)
            .field("client_metadata", &self.client_metadata)
            .finish_non_exhaustive()
    }
}

/// `clientMetadata = {...options.clientMetadata, <默认值>}`：已存在的键保持原位，缺失的键追加。
fn normalize_client_metadata(
    metadata: &OAuthClientMetadata,
    redirect_url: &str,
    has_client_secret: bool,
) -> OAuthClientMetadata {
    let mut fields = metadata.fields().clone();
    apply_default(&mut fields, "redirect_uris", || {
        Value::Array(vec![Value::String(redirect_url.to_owned())])
    });
    apply_default(&mut fields, "grant_types", || {
        Value::Array(vec![
            Value::String("authorization_code".to_owned()),
            Value::String("refresh_token".to_owned()),
        ])
    });
    apply_default(&mut fields, "response_types", || {
        Value::Array(vec![Value::String("code".to_owned())])
    });
    // `?? (options.clientSecret ? "client_secret_post" : "none")`
    apply_default(&mut fields, "token_endpoint_auth_method", || {
        Value::String(
            if has_client_secret {
                "client_secret_post"
            } else {
                "none"
            }
            .to_owned(),
        )
    });
    OAuthClientMetadata::from_fields(fields)
}

/// `key in value && value[key] !== undefined && value[key] !== null` 时保留，否则写入默认值。
fn apply_default(fields: &mut Map<String, Value>, key: &str, make: impl FnOnce() -> Value) {
    match fields.get(key) {
        Some(value) if !value.is_null() => {}
        _ => {
            fields.insert(key.to_owned(), make());
        }
    }
}
