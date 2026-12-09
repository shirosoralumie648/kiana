//! 定义 OAuth 流程和凭据存储之间的异步接口。
//! 描述客户端标识文档、扩展认证接口和凭据失效类别。

use std::sync::Arc;

use async_trait::async_trait;
use url::Url;

use crate::auth_provider::JsHeaders;
#[cfg(doc)]
use crate::oauth::errors::OAuthError;
use crate::oauth::errors::OAuthFailure;
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthClientMetadata,
    OAuthDiscoveryState, OAuthTokens,
};

#[cfg(doc)]
use super::{adapt_oauth_provider, run_flow};

// ---------------------------------------------------------------------------
// provider 契约（TS 的 `OAuthClientProvider`）
// ---------------------------------------------------------------------------

/// A Client ID Metadata Document: an https URL used as `client_id`, and a redirect URI it lists.
///
/// 字段本身不校验：[`run_flow`] 只在没有已存储的客户端信息时使用它。它先用 `new_url` 解析
/// `url`：解析失败得到 [`OAuthFailure::TypeError`]（`"Invalid URL"`）；解析成功但 scheme 不是
/// `https` 或 path 是 `/`（`https://client.example/` 会被拒）时报普通
/// `Error("Invalid OAuth client metadata URL")`。
///
/// TS: `oauth/flow.ts#OAuthClientMetadataDocument`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClientMetadataDocument {
    /// `url`：作为 `client_id` 的 https URL。
    pub url: String,
    /// `redirectUrl`：文档里列出的重定向 URI（可能与 provider 自己的不同）。
    pub redirect_url: String,
}

/// `invalidateCredentials(kind)` 的参数（TS 的字面量联合）。
///
/// TS: `oauth/flow.ts#OAuthClientProvider.invalidateCredentials`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialKind {
    /// `"all"`：客户端信息、令牌、code verifier、发现结果、`oauthState` 全部清除。
    All,
    /// `"client"`：只清客户端信息。
    Client,
    /// `"tokens"`：清令牌（含 `tokensExpireAt`）。
    Tokens,
    /// `"verifier"`：只清 PKCE verifier。
    Verifier,
    /// `"discovery"`：只清发现结果。
    Discovery,
}

impl CredentialKind {
    /// TS 的字面量值。
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialKind::All => "all",
            CredentialKind::Client => "client",
            CredentialKind::Tokens => "tokens",
            CredentialKind::Verifier => "verifier",
            CredentialKind::Discovery => "discovery",
        }
    }
}

/// `AddClientAuthentication`：替换默认的客户端认证方式。
///
/// TS 是函数类型 `(headers, params, url, metadata?) => void | Promise<void>`，并且**不带接收者**
/// 调用（§30.19）。Rust 侧是对象安全的异步 trait；`params` 用 `(name, value)` 列表表示
/// `URLSearchParams`（`set` 语义由实现者自行复刻：同名原位替换、否则追加）。
///
/// TS: `oauth/flow.ts#AddClientAuthentication`。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait AddClientAuthentication: Send + Sync {
    /// 改写请求头与表单参数。
    async fn add_client_authentication(
        &self,
        headers: &mut JsHeaders,
        params: &mut Vec<(String, String)>,
        url: &Url,
        metadata: Option<&AuthorizationServerMetadata>,
    ) -> Result<(), OAuthFailure>;
}

/// `OAuthClientProvider`：`runFlow` 需要的凭据读写面（`oauth-provider` 实现它）。
///
/// TS 的方法大多同步或异步均可；Rust 侧一律异步，返回值失败即 TS 的抛异常
/// （`authorizeMcp` 只对 [`OAuthError`] 的三种 code 做重试，其余原样传播）。
///
/// 实现必须是 `Send + Sync` 且方法只拿 `&self`：[`adapt_oauth_provider`] 之后 provider 由
/// 传输层多个请求共享，`tokens()`/`save_tokens()` 可能被并发调用；共享状态需要实现者自行
/// 同步（`crate::oauth::provider` 的 `McpOAuthProvider` 用互斥量串行化持久化）。[`run_flow`]
/// 自身按顺序调用这些方法。
///
/// TS: `oauth/flow.ts#OAuthClientProvider`。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait OAuthClientProvider: Send + Sync {
    /// `readonly redirectUrl`：回环回调服务器的重定向 URI（已规范化的字符串）。
    fn redirect_url(&self) -> &str;

    /// `readonly clientMetadata`：注册时提交的客户端元数据。
    fn client_metadata(&self) -> &OAuthClientMetadata;

    /// `clientMetadataDocument?(metadata)`：没有存储的客户端信息时，用一个 CIMD URL 充当
    /// `client_id` 而不是动态注册。`metadata` 是发现到的授权服务器元数据（可能没有）。
    ///
    /// TS 里这个方法**同步**返回（不是 Promise），这里同样保持同步。
    /// 缺省返回 `None`（TS 里没有这个方法）。
    fn client_metadata_document(
        &self,
        _metadata: Option<&AuthorizationServerMetadata>,
    ) -> Result<Option<OAuthClientMetadataDocument>, OAuthFailure> {
        Ok(None)
    }

    /// `state?()`：授权请求的 `state`；缺省 `None`（不带 `state` 参数）。
    async fn state(&self) -> Result<Option<String>, OAuthFailure> {
        Ok(None)
    }

    /// `clientInformation()`：已存储/配置的客户端信息。
    async fn client_information(&self)
    -> Result<Option<OAuthClientInformationMixed>, OAuthFailure>;

    /// `saveClientInformation?(information)`：持久化动态注册的结果。
    ///
    /// 实现了本方法的类型必须让 [`Self::has_save_client_information`] 返回 `true`。
    async fn save_client_information(
        &self,
        _information: &OAuthClientInformationMixed,
    ) -> Result<(), OAuthFailure> {
        Ok(())
    }

    /// 是否实现了 [`Self::save_client_information`]（TS 的 `saveClientInformation !== undefined`）。
    ///
    /// `runFlow` 在需要注册但该方法缺失时报 `OAuth client information cannot be persisted`。
    fn has_save_client_information(&self) -> bool {
        false
    }

    /// `tokens()`：已存储的令牌。
    async fn tokens(&self) -> Result<Option<OAuthTokens>, OAuthFailure>;

    /// `saveTokens(tokens)`。
    async fn save_tokens(&self, _tokens: &OAuthTokens) -> Result<(), OAuthFailure>;

    /// `redirectToAuthorization(url)`：打开/记录授权 URL。
    async fn redirect_to_authorization(&self, _url: &Url) -> Result<(), OAuthFailure>;

    /// `saveCodeVerifier(verifier)`。
    async fn save_code_verifier(&self, _verifier: &str) -> Result<(), OAuthFailure>;

    /// `codeVerifier()`：取回 PKCE verifier；缺失时按 TS 抛
    /// `Error("No OAuth PKCE code verifier is stored")`。
    async fn code_verifier(&self) -> Result<String, OAuthFailure>;

    /// `addClientAuthentication?`：替换默认的客户端认证。
    fn add_client_authentication(&self) -> Option<Arc<dyn AddClientAuthentication>> {
        None
    }

    /// `invalidateCredentials?(kind)`：缺省 no-op（TS 里方法缺失等价于不做任何事）。
    async fn invalidate_credentials(&self, _kind: CredentialKind) -> Result<(), OAuthFailure> {
        Ok(())
    }

    /// `saveDiscoveryState?(state)`：缓存发现结果；缺省 no-op。
    async fn save_discovery_state(&self, _state: &OAuthDiscoveryState) -> Result<(), OAuthFailure> {
        Ok(())
    }

    /// `discoveryState?()`：读取缓存的发现结果；缺省 `None`。
    async fn discovery_state(&self) -> Result<Option<OAuthDiscoveryState>, OAuthFailure> {
        Ok(None)
    }
}
