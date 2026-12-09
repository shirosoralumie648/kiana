//! Options and result types for `authorize_mcp` and `run_flow`.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::McpFetch;
#[cfg(doc)]
use crate::auth_provider::ReqwestFetch;

/// `OAuthFlowOptions`：`authorizeMcp` 的输入。
///
/// TS: `oauth/flow.ts#OAuthFlowOptions`。
#[derive(Clone, Default)]
pub struct OAuthFlowOptions {
    /// `serverUrl`：MCP 服务器 URL。
    pub server_url: String,
    /// `authorizationCode`：授权响应里的 code（有值时走 code exchange 而不是刷新/重定向）。
    pub authorization_code: Option<String>,
    /// `iss`：授权响应的 `iss` 参数（RFC 9207）。
    pub iss: Option<String>,
    /// `scope`：请求的 scope（空串按缺省处理）。
    pub scope: Option<String>,
    /// `resourceMetadataUrl`：显式给定的受保护资源元数据 URL。
    pub resource_metadata_url: Option<Url>,
    /// 配置授权服务器元数据文档，跳过 well-known 发现与发现缓存。
    pub authorization_server_metadata_url: Option<Url>,
    /// `fetch`：HTTP 栈；`None` → [`ReqwestFetch`]。
    pub fetch: Option<Arc<dyn McpFetch>>,
    /// `signal`：中止整个流程的每个请求。
    pub signal: Option<CancellationToken>,
    /// `skipIssuerValidation`：跳过授权服务器元数据的 issuer 校验。
    pub skip_issuer_validation: bool,
    /// `skipRefresh`：不尝试刷新存储的令牌（例如服务器要求更大的 scope）。
    pub skip_refresh: bool,
    /// Accept a matching issuer from servers that did not advertise RFC 9207
    /// support. In this mode a single trailing slash may differ.
    pub accept_unadvertised_iss: bool,
}

impl std::fmt::Debug for OAuthFlowOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthFlowOptions")
            .field("server_url", &self.server_url)
            .field("authorization_code", &"[REDACTED]")
            .field("iss", &self.iss)
            .field("scope", &self.scope)
            .field("resource_metadata_url", &self.resource_metadata_url)
            .field(
                "authorization_server_metadata_url",
                &self.authorization_server_metadata_url,
            )
            .field("fetch", &self.fetch.is_some())
            .field("signal", &self.signal.is_some())
            .field("skip_issuer_validation", &self.skip_issuer_validation)
            .field("skip_refresh", &self.skip_refresh)
            .field("accept_unadvertised_iss", &self.accept_unadvertised_iss)
            .finish()
    }
}

/// `OAuthFlowResult`：`"AUTHORIZED" | "REDIRECT"`。
///
/// TS: `oauth/flow.ts#OAuthFlowResult`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthFlowResult {
    /// `"AUTHORIZED"`：拿到了令牌。
    Authorized,
    /// `"REDIRECT"`：已把用户导向授权页（PKCE verifier 已保存）。
    Redirect,
}

impl OAuthFlowResult {
    /// TS 的字面量值。
    pub fn as_str(self) -> &'static str {
        match self {
            OAuthFlowResult::Authorized => "AUTHORIZED",
            OAuthFlowResult::Redirect => "REDIRECT",
        }
    }
}
