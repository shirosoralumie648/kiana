//! 为 OpenAI Responses 选择流式请求路由，并按客户端需要处理 API 密钥。

use super::{build_url, default_http_client};
use crate::error::{AiError, AiErrorKind};
use crate::http::SharedHttpClient;
use crate::types::StreamOptions;

pub(crate) fn openai_client_api_key(
    provider: &str,
    options: &StreamOptions,
) -> Result<String, AiError> {
    if options.upstream_gateway.is_some() {
        return Ok(String::new());
    }
    if let Some(api_key) = options.api_key.as_deref().filter(|key| !key.is_empty()) {
        return Ok(api_key.to_string());
    }
    let has_auth_header = options.headers.as_ref().is_some_and(|headers| {
        headers.iter().any(|(name, value)| {
            (name.eq_ignore_ascii_case("authorization")
                || name.eq_ignore_ascii_case("cf-aig-authorization"))
                && value
                    .as_deref()
                    .is_some_and(|value| !kiana_json::js_string::js_trim(value).is_empty())
        })
    });
    if has_auth_header {
        return Ok("unused".to_string());
    }
    Err(AiError::new(
        AiErrorKind::Auth,
        format!("No API key for provider: {provider}"),
    ))
}

pub(crate) fn openai_stream_route(
    base_url: &str,
    path: &str,
    options: &StreamOptions,
) -> Result<(String, SharedHttpClient), AiError> {
    if let Some(gateway) = &options.upstream_gateway {
        return Ok((String::new(), gateway.client(format!("/v1{path}"), None)));
    }
    Ok((
        build_url(base_url, path, &[])?,
        default_http_client(options),
    ))
}
