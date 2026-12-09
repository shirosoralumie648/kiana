//! 构造授权码交换与刷新令牌请求，解析令牌端点响应。
//! 处理刷新令牌轮换，以及已授权和新请求权限范围的合并。

use std::sync::Arc;

use http::Method;
use kiana_json::js_string::is_truthy;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

#[cfg(doc)]
use crate::auth_provider::ReqwestFetch;
use crate::auth_provider::{
    FetchBody, FetchInit, JsHeaders, MAX_HTTP_ERROR_BODY_BYTES, MAX_OAUTH_RESPONSE_BODY_BYTES,
    McpFetch, header_joined,
};
use crate::jsonrpc::is_object;
use crate::oauth::discovery::parse_www_authenticate;
#[cfg(doc)]
use crate::oauth::errors::OAuthInsecureEndpointError;
use crate::oauth::errors::{OAuthError, OAuthFailure};
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthTokens, parse_oauth_tokens,
};

use super::client_auth::{apply_client_authentication, select_client_auth_method_js};
use super::protocol_compat::{
    default_fetch, js_nullish, new_url, new_url_from_js, new_url_relative, params_set,
    secure_endpoint, split_js_whitespace,
};
use super::provider_contract::AddClientAuthentication;

/// `TokenRequestOptions`：令牌请求的公共选项。
///
/// TS: `oauth/flow.ts#TokenRequestOptions`。
#[derive(Clone, Default)]
pub struct TokenRequestOptions {
    /// `metadata`：授权服务器元数据（决定端点与支持的认证方式）。
    pub metadata: Option<AuthorizationServerMetadata>,
    /// `clientInformation`：客户端凭据。
    pub client_information: OAuthClientInformationMixed,
    /// `resource`：RFC 8707 的资源指示器（空串按缺省处理）。
    pub resource: Option<String>,
    /// `addClientAuthentication`：自定义客户端认证。
    pub add_client_authentication: Option<Arc<dyn AddClientAuthentication>>,
    /// `fetch`：HTTP 栈；`None` → [`ReqwestFetch`]。
    pub fetch: Option<Arc<dyn McpFetch>>,
    /// `signal`：取消信号。
    pub signal: Option<CancellationToken>,
}

impl std::fmt::Debug for TokenRequestOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenRequestOptions")
            .field("metadata", &self.metadata)
            .field("client_information", &self.client_information)
            .field("resource", &self.resource)
            .field(
                "add_client_authentication",
                &self.add_client_authentication.is_some(),
            )
            .field("fetch", &self.fetch.is_some())
            .field("signal", &self.signal.is_some())
            .finish()
    }
}

/// [`exchange_authorization_code`] 的选项（`TokenRequestOptions & {code, codeVerifier, redirectUrl}`）。
#[derive(Clone, Default)]
pub struct ExchangeAuthorizationCodeOptions {
    /// 令牌请求的公共选项。
    pub token: TokenRequestOptions,
    /// `code`：授权码。
    pub code: String,
    /// `codeVerifier`：PKCE verifier。
    pub code_verifier: String,
    /// `redirectUrl`：与授权请求相同的重定向 URI。
    pub redirect_url: String,
}

impl std::fmt::Debug for ExchangeAuthorizationCodeOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExchangeAuthorizationCodeOptions")
            .field("token", &self.token)
            .field("code", &"[REDACTED]")
            .field("code_verifier", &"[REDACTED]")
            .field("redirect_url", &self.redirect_url)
            .finish()
    }
}

/// [`refresh_authorization`] 的选项（`TokenRequestOptions & {refreshToken}`）。
#[derive(Clone, Default)]
pub struct RefreshAuthorizationOptions {
    /// 令牌请求的公共选项。
    pub token: TokenRequestOptions,
    /// `refreshToken`：用于刷新的令牌。
    pub refresh_token: String,
}

impl std::fmt::Debug for RefreshAuthorizationOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshAuthorizationOptions")
            .field("token", &self.token)
            .field("refresh_token", &"[REDACTED]")
            .finish()
    }
}

/// `tokenRequest(authorizationServerUrl, options, params)`：POST 令牌端点。
///
/// body 里的 `error` 字符串**先于** HTTP 状态判定；否则非 ok →
/// `OAuthError("server_error", "HTTP {status}: {text}")`；成功 → `parseOAuthTokens`。
///
/// # 错误
///
/// 端点解析失败是 `TypeError`，非 https 且非 loopback 是
/// [`OAuthInsecureEndpointError`]（两者都在发请求前）。`fetch` 的传输/取消错误以
/// [`OAuthFailure::Transport`] 原样返回。响应体不是 JSON、不是对象或 `error` 不是字符串时
/// 忽略 body 错误、按 HTTP 状态判定；2xx 但 body 没有合法令牌时由 [`parse_oauth_tokens`]
/// 报 `Invalid OAuth token response` / `Invalid token_type` 等普通 `Error`。
///
/// TS: `oauth/flow.ts#tokenRequest`（模块内）。
pub async fn token_request(
    authorization_server_url: impl AsRef<str>,
    options: TokenRequestOptions,
    params: Vec<(String, String)>,
) -> Result<OAuthTokens, OAuthFailure> {
    let metadata = options.metadata.as_ref();
    // `secureEndpoint(metadata?.token_endpoint ?? new URL("/token", authorizationServerUrl))`：
    // 原始属性值经 `String()` 交给 `new URL`，只有 nullish 才走回退路径。
    let source = new_url(
        authorization_server_url.as_ref(),
        "authorization server URL",
    )?;
    let url = match metadata.and_then(|metadata| js_nullish(metadata.get("token_endpoint"))) {
        Some(endpoint) => secure_endpoint(new_url_from_js(endpoint, "token_endpoint")?.as_str())?,
        None => secure_endpoint(new_url_relative(&source, "/token")?.as_str())?,
    };
    crate::auth_provider::validate_remote_target(&source, &url)
        .map_err(OAuthFailure::type_error)?;
    let mut headers = JsHeaders::from_pairs([
        ("Accept", "application/json"),
        ("content-type", "application/x-www-form-urlencoded"),
    ])?;
    let mut params = params;
    let is_refresh = params
        .iter()
        .any(|(name, value)| name == "grant_type" && value == "refresh_token");
    if let Some(resource) = options
        .resource
        .as_deref()
        .filter(|resource| !resource.is_empty())
    {
        params_set(&mut params, "resource", resource);
    }
    match &options.add_client_authentication {
        Some(add) => {
            add.add_client_authentication(&mut headers, &mut params, &url, metadata)
                .await?;
        }
        None => {
            // `metadata?.token_endpoint_auth_methods_supported ?? []`：只有 nullish 变成空列表，
            // 其余原始值交给 JS 的 `.length`/`.includes` 语义（见 select_client_auth_method_js）。
            let supported = metadata.and_then(|metadata| {
                js_nullish(metadata.get("token_endpoint_auth_methods_supported"))
            });
            apply_client_authentication(
                select_client_auth_method_js(&options.client_information, supported)?,
                &options.client_information,
                &mut headers,
                &mut params,
            )?;
        }
    }
    let fetch = options.fetch.clone().unwrap_or_else(default_fetch);
    let init = FetchInit::with_method(Method::POST)
        .with_headers(headers)
        .with_body(FetchBody::Form(params))
        .with_signal(options.signal.clone());
    let mut response = fetch.fetch_with_source(&source, &url, init).await?;
    let status = response.status();
    let ok = response.ok();
    let challenge = if status == 401 {
        parse_www_authenticate(header_joined(response.headers(), "www-authenticate").as_deref())
            .error
    } else {
        None
    };
    let text = if ok {
        response
            .read_bounded_text(MAX_OAUTH_RESPONSE_BODY_BYTES)
            .await?
    } else {
        response
            .read_truncated_text(MAX_HTTP_ERROR_BODY_BYTES)
            .await?
    };
    // `JSON.parse(text)` 的失败被吞掉（value 保持 undefined）。
    let parsed = kiana_json::js_parse::parse(&text).ok();
    if let Some(error) = parse_token_error(
        status,
        ok,
        is_refresh,
        &text,
        parsed.as_ref(),
        challenge.as_deref(),
    ) {
        return Err(error);
    }
    parse_oauth_tokens(parsed.as_ref().unwrap_or(&Value::Null))
}

fn parse_token_error(
    status: u16,
    ok: bool,
    is_refresh: bool,
    text: &str,
    parsed: Option<&Value>,
    challenge: Option<&str>,
) -> Option<OAuthFailure> {
    if let Some(value) = parsed
        && is_object(value)
        && let Some(error) = value.get("error").and_then(Value::as_str)
    {
        let description = value
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(error);
        let error_uri = value
            .get("error_uri")
            .and_then(Value::as_str)
            .map(str::to_owned);
        return Some(token_response_error(
            error,
            description,
            error_uri,
            (ok || matches!(status, 400 | 401)) && is_refresh,
        ));
    }
    if matches!(status, 400 | 401) {
        // Some providers return a form, a bare code, or only a challenge.
        // Recover only from exact, recognized codes to avoid guessing from proxy HTML.
        let form = url::form_urlencoded::parse(text.as_bytes())
            .find(|(name, _)| name == "error")
            .map(|(_, value)| value);
        let nested = parsed.and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("code"))
                .or_else(|| value.get("code"))
                .and_then(Value::as_str)
        });
        for code in [nested, form.as_deref(), Some(text.trim()), challenge]
            .into_iter()
            .flatten()
        {
            if matches!(
                code,
                "invalid_client" | "unauthorized_client" | "invalid_grant"
            ) || is_refresh && is_refresh_error_alias(code)
            {
                return Some(token_response_error(code, code, None, is_refresh));
            }
        }
    }
    if !ok {
        return Some(OAuthFailure::from(OAuthError::new(
            "server_error",
            format!("HTTP {status}: {text}"),
            None,
        )));
    }
    None
}

fn is_refresh_error_alias(code: &str) -> bool {
    matches!(
        code,
        "invalid_refresh_token" | "expired_refresh_token" | "token_expired" | "invalid_token"
    )
}

fn token_response_error(
    code: &str,
    description: &str,
    error_uri: Option<String>,
    is_refresh: bool,
) -> OAuthFailure {
    if is_refresh && is_refresh_error_alias(code) {
        let description = if description.is_empty() || description == code {
            format!("The OAuth provider rejected the refresh token ({code})")
        } else {
            format!("{description} (OAuth provider code: {code})")
        };
        return OAuthError::new("invalid_grant", description, error_uri).into();
    }
    OAuthError::new(code, description, error_uri).into()
}

/// `exchangeAuthorizationCode(authorizationServerUrl, options & {code, codeVerifier,
/// redirectUrl})`：params 依次为 `grant_type=authorization_code`、`code`、`code_verifier`、
/// `redirect_uri`（`resource` 与客户端认证参数随后追加）。
///
/// TS: `oauth/flow.ts#exchangeAuthorizationCode`。
pub async fn exchange_authorization_code(
    authorization_server_url: impl AsRef<str>,
    options: ExchangeAuthorizationCodeOptions,
) -> Result<OAuthTokens, OAuthFailure> {
    let params = vec![
        ("grant_type".to_owned(), "authorization_code".to_owned()),
        ("code".to_owned(), options.code),
        ("code_verifier".to_owned(), options.code_verifier),
        ("redirect_uri".to_owned(), options.redirect_url),
    ];
    token_request(authorization_server_url, options.token, params).await
}

/// `refreshAuthorization(authorizationServerUrl, options & {refreshToken})`。
///
/// 结果是 `{refresh_token: options.refreshToken, ...serverTokens}`：服务端返回了 rotate 后的
/// `refresh_token` 时**服务端的值胜出**（键仍在第一位）；只在服务端未返回时才回退到传入值。
///
/// TS: `oauth/flow.ts#refreshAuthorization`。
pub async fn refresh_authorization(
    authorization_server_url: impl AsRef<str>,
    options: RefreshAuthorizationOptions,
) -> Result<OAuthTokens, OAuthFailure> {
    let params = vec![
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("refresh_token".to_owned(), options.refresh_token.clone()),
    ];
    let tokens = token_request(authorization_server_url, options.token, params).await?;
    // `{ refresh_token: old, ...tokens }`：JS 的属性定义顺序与覆盖语义。
    let mut fields = Map::new();
    fields.insert(
        "refresh_token".to_owned(),
        Value::String(options.refresh_token),
    );
    for (key, value) in tokens.fields() {
        fields.insert(key.clone(), value.clone());
    }
    Ok(OAuthTokens::from_fields(fields))
}

/// `withScope(tokens, scope)` 的 JS 值版本：`scope` 是 `tokens.scope` 属性访问的原始值。
///
/// `tokens.scope === undefined && scope`：`null`/`""`/`0`/`false` 是假值；键存在（哪怕是
/// `null`）就不追加，因为 `=== undefined` 只认缺席。
pub(super) fn with_scope_value(tokens: OAuthTokens, scope: Option<&Value>) -> OAuthTokens {
    if !is_truthy(scope) {
        return tokens;
    }
    if tokens.fields().contains_key("scope") {
        return tokens;
    }
    let mut fields = tokens.fields().clone();
    // `is_truthy` 为真保证 `Option` 是 `Some`。
    fields.insert(
        "scope".to_owned(),
        scope.expect("truthy scope is present").clone(),
    );
    OAuthTokens::from_fields(fields)
}

/// `withScope(tokens, scope)`：`tokens.scope === undefined && scope` 时补上 `scope`
/// （追加在最后一个键之后，与 `{...tokens, scope}` 一致）。
///
/// TS: `oauth/flow.ts#withScope`（模块内）。
pub fn with_scope(tokens: OAuthTokens, scope: Option<&str>) -> OAuthTokens {
    let scope = scope.map(|scope| Value::String(scope.to_owned()));
    with_scope_value(tokens, scope.as_ref())
}

/// `stepUpScope(granted, challenged)`：challenged 的 scope 加上已授予的 scope（SEP-2350）。
///
/// 没有 challenged（`undefined` 或空串）→ `None`（让流程选默认值）。两者按 `/\s+/` 切分、
/// 丢弃空串、`Set` 去重（**先 granted 后 challenged**，保留首次出现顺序）、以单个空格连接。
///
/// TS: `oauth/flow.ts#stepUpScope`。
///
/// ```
/// use kiana_mcp::oauth::flow::step_up_scope;
/// assert_eq!(
///     step_up_scope(Some("repo read:org"), Some("repo admin")).as_deref(),
///     Some("repo read:org admin")
/// );
/// assert_eq!(step_up_scope(Some("a"), None), None);
/// ```
pub fn step_up_scope(granted: Option<&str>, challenged: Option<&str>) -> Option<String> {
    let challenged = challenged.filter(|scope| !scope.is_empty())?;
    let mut scopes: Vec<&str> = Vec::new();
    for scope in [granted, Some(challenged)].into_iter().flatten() {
        for item in split_js_whitespace(scope) {
            if !scopes.contains(&item) {
                scopes.push(item);
            }
        }
    }
    Some(scopes.join(" "))
}
