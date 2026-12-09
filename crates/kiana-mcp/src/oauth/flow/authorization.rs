//! 生成 PKCE verifier 和 challenge，并构造授权跳转 URL。
//! 校验授权服务器能力，按协议约定填入查询参数。

use base64::Engine as _;
use kiana_json::js_string::{is_truthy, js_string};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::oauth::errors::OAuthFailure;
use crate::oauth::types::{AuthorizationServerMetadata, OAuthClientInformationMixed, is_http_url};

use super::protocol_compat::{
    js_includes, js_nullish, new_url, new_url_from_js, new_url_relative, search_params_set,
    secure_endpoint, split_js_whitespace,
};

/// base64url（无 padding）：`Buffer.from(...).toString("base64url")`。
pub(super) const BASE64URL: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// [`start_authorization`] 的选项（TS 的第二个参数）。
#[derive(Debug, Clone, Default)]
pub struct StartAuthorizationOptions {
    /// `metadata`：授权服务器元数据。
    pub metadata: Option<AuthorizationServerMetadata>,
    /// `clientInformation`：客户端凭据（只用 `client_id`）。
    pub client_information: OAuthClientInformationMixed,
    /// `redirectUrl`：`String(options.redirectUrl)`。
    pub redirect_url: String,
    /// `scope`：请求的 scope（空串按缺省处理）。
    pub scope: Option<String>,
    /// `state`：CSRF state（空串按缺省处理）。
    pub state: Option<String>,
    /// `resource`：资源指示器（空串按缺省处理）。
    pub resource: Option<String>,
}

/// [`start_authorization`] 的结果：`{authorizationUrl, codeVerifier}`。
#[derive(Clone, PartialEq, Eq)]
pub struct StartAuthorizationResult {
    /// `authorizationUrl`：要打开的授权 URL（http(s)）。
    pub authorization_url: Url,
    /// `codeVerifier`：本次 PKCE 的 verifier（须保存到 code exchange）。
    pub code_verifier: String,
}

impl std::fmt::Debug for StartAuthorizationResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartAuthorizationResult")
            .finish_non_exhaustive()
    }
}

/// [`pkce`] 的结果：`{verifier, challenge}`。
#[derive(Clone, PartialEq, Eq)]
pub struct Pkce {
    /// `verifier`：32 随机字节的 base64url（43 字符）。
    pub verifier: String,
    /// `challenge`：`base64url(SHA-256(UTF-8(verifier)))`（无 padding）。
    pub challenge: String,
}

impl std::fmt::Debug for Pkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pkce").finish_non_exhaustive()
    }
}

/// `pkce()`：`crypto.getRandomValues(new Uint8Array(32))` + `crypto.subtle.digest("SHA-256")`。
///
/// TS: `oauth/flow.ts#pkce`（模块内）。
pub fn pkce() -> Result<Pkce, OAuthFailure> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        OAuthFailure::error(format!("Failed to generate random bytes: {error}"))
    })?;
    let verifier = BASE64URL.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    Ok(Pkce {
        verifier,
        challenge: BASE64URL.encode(digest),
    })
}

/// `startAuthorization(authorizationServerUrl, options)`：构造 PKCE 授权 URL。
///
/// 校验顺序：`response_types_supported` 必须含 `code`；`code_challenge_methods_supported`
/// 为**真值**时必须含 `S256`（`""`/`0`/缺失都跳过这一项）；端点必须 http(s)。参数顺序与
/// `set` 语义见模块文档。
///
/// TS: `oauth/flow.ts#startAuthorization`。
pub async fn start_authorization(
    authorization_server_url: impl AsRef<str>,
    options: StartAuthorizationOptions,
) -> Result<StartAuthorizationResult, OAuthFailure> {
    let metadata = options.metadata.as_ref();
    if let Some(metadata) = metadata {
        let response_types = metadata.get("response_types_supported");
        if !js_includes(response_types, "code", "response_types_supported")? {
            return Err(OAuthFailure::error(
                "The authorization server does not advertise support for authorization codes. MCP sign-in requires the OAuth authorization code flow. Ask the server administrator to enable the code response type.",
            ));
        }
    }
    // `metadata?.code_challenge_methods_supported && !…includes("S256")`：只有真值才检查。
    let methods = metadata.and_then(|metadata| metadata.get("code_challenge_methods_supported"));
    if is_truthy(methods) && !js_includes(methods, "S256", "code_challenge_methods_supported")? {
        return Err(OAuthFailure::error(
            "The authorization server does not advertise PKCE S256 support. Kiana requires S256 to protect the OAuth authorization code. Ask the server administrator to enable S256.",
        ));
    }
    // `new URL(metadata?.authorization_endpoint ?? new URL("/authorize", authorizationServerUrl))`
    let url = match metadata.and_then(|metadata| js_nullish(metadata.get("authorization_endpoint")))
    {
        Some(endpoint) => new_url_from_js(endpoint, "authorization_endpoint")?,
        None => {
            let server = new_url(
                authorization_server_url.as_ref(),
                "authorization server URL",
            )?;
            new_url_relative(&server, "/authorize")?
        }
    };
    // 调用方用平台 URL 处理器打开它，`file:`/自定义协议会启动本地程序。
    if !is_http_url(&url) {
        return Err(OAuthFailure::error(
            "The OAuth authorization endpoint uses an unsupported URL scheme. Kiana opens this endpoint in the browser for sign-in. Ask the server administrator to set authorization_endpoint to an HTTPS URL or an HTTP loopback URL.",
        ));
    }
    let mut url = secure_endpoint(url.as_str())?;
    crate::auth_provider::validate_remote_target(
        &new_url(
            authorization_server_url.as_ref(),
            "authorization server URL",
        )?,
        &url,
    )
    .map_err(OAuthFailure::type_error)?;
    let pkce = pkce()?;
    // `url.searchParams.set("client_id", options.clientInformation.client_id)`：`String()` 语义。
    let client_id = js_string(options.client_information.get("client_id"));
    search_params_set(&mut url, "response_type", "code");
    search_params_set(&mut url, "client_id", &client_id);
    search_params_set(&mut url, "code_challenge", &pkce.challenge);
    search_params_set(&mut url, "code_challenge_method", "S256");
    search_params_set(&mut url, "redirect_uri", &options.redirect_url);
    if let Some(state) = options.state.as_deref().filter(|state| !state.is_empty()) {
        search_params_set(&mut url, "state", state);
    }
    if let Some(scope) = options.scope.as_deref().filter(|scope| !scope.is_empty()) {
        search_params_set(&mut url, "scope", scope);
        if split_js_whitespace(scope).contains(&"offline_access") {
            search_params_set(&mut url, "prompt", "consent");
        }
    }
    if let Some(resource) = options
        .resource
        .as_deref()
        .filter(|resource| !resource.is_empty())
    {
        search_params_set(&mut url, "resource", resource);
    }
    Ok(StartAuthorizationResult {
        authorization_url: url,
        code_verifier: pkce.verifier,
    })
}
