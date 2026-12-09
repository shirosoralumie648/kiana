//! 发起 OAuth 动态客户端注册并解析返回的凭据。
//! 构造注册请求和元数据，保留协议约定的字段顺序。

use std::sync::Arc;

use http::Method;
use kiana_json::js_string::is_truthy;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::auth_provider::{
    FetchBody, FetchInit, JsHeaders, MAX_HTTP_ERROR_BODY_BYTES, MAX_OAUTH_RESPONSE_BODY_BYTES,
    McpFetch,
};
use crate::oauth::discovery::js_url;
use crate::oauth::errors::{OAuthFailure, OAuthRegistrationError};
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationFull, OAuthClientMetadata,
    parse_client_information,
};

use super::protocol_compat::{
    application_type, default_fetch, new_url, new_url_from_js, new_url_relative, secure_endpoint,
};

/// [`register_client`] 的选项（TS 的第二个参数）。
#[derive(Clone, Default)]
pub struct RegisterClientOptions {
    /// `metadata`：授权服务器元数据（决定注册端点与“是否支持 DCR”）。
    pub metadata: Option<AuthorizationServerMetadata>,
    /// `clientMetadata`：提交的客户端元数据。
    pub client_metadata: OAuthClientMetadata,
    /// `scope`：额外的 `scope` 字段（空串省略）。
    pub scope: Option<String>,
    /// `fetch`：HTTP 栈。
    pub fetch: Option<Arc<dyn McpFetch>>,
    /// `signal`：取消信号。
    pub signal: Option<CancellationToken>,
}

impl std::fmt::Debug for RegisterClientOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterClientOptions")
            .field("metadata", &self.metadata)
            .field("client_metadata", &self.client_metadata)
            .field("scope", &self.scope)
            .field("fetch", &self.fetch.is_some())
            .field("signal", &self.signal.is_some())
            .finish()
    }
}

/// `registerClient(authorizationServerUrl, options)`：动态客户端注册（RFC 7591）。
///
/// 请求体 = `{...clientMetadata, application_type: application_type ??
/// applicationType(redirect_uris), ...(scope ? {scope} : {})}`（JS 键位语义见模块文档）。
/// 非 ok → [`OAuthRegistrationError`]；ok → `parseClientInformation(await response.json())`。
///
/// TS: `oauth/flow.ts#registerClient`。
pub async fn register_client(
    authorization_server_url: impl AsRef<str>,
    options: RegisterClientOptions,
) -> Result<OAuthClientInformationFull, OAuthFailure> {
    // `const endpoint = options.metadata?.registration_endpoint; if (options.metadata && !endpoint)`
    // —— 空串/0/false 都算“不支持 DCR”；非字符串的真值交给 `new URL(String(value))`。
    let endpoint = options
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("registration_endpoint"));
    if options.metadata.is_some() && !is_truthy(endpoint) {
        let origin = js_url::parse(authorization_server_url.as_ref())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .map(|url| format!(" at {}", url.origin().ascii_serialization()))
            .unwrap_or_default();
        return Err(OAuthFailure::error(format!(
            "The authorization server{origin} does not advertise automatic OAuth client registration. Kiana needs an OAuth client to sign in to this MCP server. Register an OAuth application with the provider using the configured callback URI, then set client_id and, if required, client_secret in the MCP OAuth configuration."
        )));
    }
    let source = new_url(
        authorization_server_url.as_ref(),
        "authorization server URL",
    )?;
    let url = match endpoint {
        Some(endpoint) => new_url_from_js(endpoint, "registration_endpoint")?,
        None => new_url_relative(&source, "/register")?,
    };
    let url = secure_endpoint(url.as_str())?;
    crate::auth_provider::validate_remote_target(&source, &url)
        .map_err(OAuthFailure::type_error)?;
    let mut body = options.client_metadata.fields().clone();
    // `application_type ?? applicationType(redirect_uris)`：`??` 只跳过 null/undefined。
    let application_type = match body.get("application_type") {
        Some(value) if !value.is_null() => value.clone(),
        _ => match options.client_metadata.get("redirect_uris") {
            Some(Value::Array(items)) => {
                let redirect_uris: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                Value::String(application_type(&redirect_uris).to_owned())
            }
            _ => {
                return Err(OAuthFailure::type_error(
                    "Kiana could not determine the OAuth client application type. Dynamic registration requires redirect_uris to be an array of callback URLs when application_type is absent. Set redirect_uris to the callback URLs for this MCP client or specify application_type explicitly.",
                ));
            }
        },
    };
    body.insert("application_type".to_owned(), application_type);
    if let Some(scope) = options.scope.as_deref().filter(|scope| !scope.is_empty()) {
        body.insert("scope".to_owned(), Value::String(scope.to_owned()));
    }
    // `JSON.stringify({...clientMetadata, application_type: …, ...(scope ? {scope} : {})})`：
    // 键序（整数样式键前置）与数字格式都必须走 JS 语义，不能直接 serde_json 序列化。
    let json = kiana_json::js_object::stringify(&Value::Object(body));
    let headers = JsHeaders::from_pairs([
        ("Accept", "application/json"),
        ("content-type", "application/json"),
    ])?;
    let fetch = options.fetch.clone().unwrap_or_else(default_fetch);
    let init = FetchInit::with_method(Method::POST)
        .with_headers(headers)
        .with_body(FetchBody::Text(json))
        .with_signal(options.signal.clone());
    let mut response = fetch.fetch_with_source(&source, &url, init).await?;
    if !response.ok() {
        let status = response.status();
        let text = response
            .read_truncated_text(MAX_HTTP_ERROR_BODY_BYTES)
            .await?;
        return Err(OAuthFailure::from(OAuthRegistrationError::new(
            status, text,
        )));
    }
    let value = response
        .read_bounded_json(MAX_OAUTH_RESPONSE_BODY_BYTES)
        .await?;
    parse_client_information(&value)
}
