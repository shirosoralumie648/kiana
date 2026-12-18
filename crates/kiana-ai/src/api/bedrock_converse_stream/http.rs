//! 把 Bedrock 请求送入 HTTP 层。合并自定义头时保留传输和签名所依赖的字段。

use super::client_config::{BedrockClientConfig, BedrockUserAgent, bedrock_user_agent_version};
use super::credentials::resolve_bedrock_credentials;
use super::failure::BedrockFailure;
use super::options::BedrockOptions;
use super::profile::profile_region;
use super::signature::{AWS_URI_ENCODE_SET, SigV4Request, amz_date_now, sign_sigv4};
use crate::http::{ByteStream, HttpClient, HttpError, HttpRequest};
use crate::types::{Model, StreamOptions};
use crate::utils::headers::provider_headers_to_record;
use indexmap::IndexMap;
use serde_json::Value;
use std::sync::Arc;

/// 用注入的 [`HttpClient`] 执行一个非流式 AWS 请求，返回 `(status, body_text)`。
///
/// 读取 body 走 `read_body_text`（UTF-8，非法字节替换）；传输/取消错误转成
/// [`BedrockFailure`]。超时由调用方填在 [`HttpRequest::timeout_ms`] 里。
pub(super) async fn execute_aws_request(
    request: HttpRequest,
    options: &BedrockOptions,
) -> Result<(u16, String), BedrockFailure> {
    let client = resolve_client(&options.base)?;
    let response = client
        .execute(request, options.base.signal.as_ref())
        .await
        .map_err(|error| http_failure(error, options.base.signal.as_ref()))?;
    let status = response.response.status;
    let body =
        crate::api::kiana_messages::read_body_text(response.body, options.base.signal.as_ref())
            .await
            .map_err(|error| BedrockFailure::named("Error", error.message))?;
    Ok((status, body))
}

/// 组装 ConverseStream 的 HTTP 请求（含自定义头与鉴权）。
///
/// 步骤：
///
/// 1. 解析 region（`config.region` → profile 共享配置；都没有则报 `"Region is missing"`）；
///    `config.endpoint` 有值时用它，否则拼标准
///    `https://bedrock-runtime.<region>.amazonaws.com`。
/// 2. URL 用命令输入里的 `modelId`（`on_payload` 可能改过）拼
///    `/model/<百分号编码>/converse-stream`。
/// 3. 头：content-type/accept/host + 调用方自定义头（跳过保留头）+ user-agent。
/// 4. body：把 `modelId` 从命令输入里删掉后序列化（它是 httpLabel，只出现在 URL）。
/// 5. 鉴权：有 bearer token 就发 `Authorization: Bearer ...`；否则解析凭据链并用
///    SigV4 签名。签名覆盖最终的 URL path、头和 body。
///
/// 每次重试都会重新调用本函数，因此 `x-amz-date` 与签名都是新的。
pub(super) async fn build_http_request(
    model: &Model,
    config: &BedrockClientConfig,
    command_input: &Value,
    options: &BedrockOptions,
    _observed: &mut bool,
) -> Result<HttpRequest, BedrockFailure> {
    // region 是 URL 与签名 scope 的必需项；config 没给时从 profile 共享配置补。
    let region = config
        .region
        .clone()
        .or_else(|| profile_region(config.profile.as_deref(), options.base.env.as_ref()))
        .ok_or_else(|| BedrockFailure::named("Error", "Region is missing"))?;
    let base = config
        .endpoint
        .clone()
        .unwrap_or_else(|| format!("https://bedrock-runtime.{region}.amazonaws.com"));
    // SDK 用命令输入里的 `modelId` 拼 URL（`onPayload` 可以改写它）。
    let request_model_id = command_input
        .get("modelId")
        .and_then(Value::as_str)
        .unwrap_or(&model.id);
    let encoded_model =
        percent_encoding::utf8_percent_encode(request_model_id, AWS_URI_ENCODE_SET).to_string();
    let url = format!(
        "{}/model/{encoded_model}/converse-stream",
        base.trim_end_matches('/')
    );
    let boundary =
        url::Url::parse(&url).map_err(|error| BedrockFailure::named("Error", error.to_string()))?;
    let path = boundary.path().to_string();
    let host = match (boundary.host_str(), boundary.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => String::new(),
    };

    let mut headers: Vec<(String, String)> = vec![
        ("content-type".into(), "application/json".into()),
        ("accept".into(), "application/vnd.amazon.eventstream".into()),
        ("host".into(), host.clone()),
    ];
    // 基础头 + 调用方自定义头（保留头在 merge_custom_headers 里过滤）+ UA。
    if let Some(custom_headers) = provider_headers_to_record(&[options.base.headers.as_ref()]) {
        merge_custom_headers(&mut headers, &custom_headers);
    }
    // User-Agent（SDK 的 customUserAgent 会附加到自己的 UA 上；Rust 侧直接使用它）。
    match &config.custom_user_agent {
        BedrockUserAgent::Custom(custom) => {
            headers.push(("user-agent".into(), custom.clone()));
        }
        BedrockUserAgent::Short => headers.push(("user-agent".into(), "kiana".into())),
        BedrockUserAgent::Detailed => {
            let version = bedrock_user_agent_version(options.base.identity.as_ref());
            headers.push(("user-agent".into(), format!("kiana/{version}")));
        }
    }

    // `modelId` 是 httpLabel：SDK 只把它编进 URL，不写进 JSON body。
    let mut body_input = command_input.clone();
    if let Some(object) = body_input.as_object_mut() {
        object.shift_remove("modelId");
    }
    let body = kiana_json::js_object::stringify(&body_input).into_bytes();

    // bearer 模式不签名；否则解析凭据链并用 SigV4 覆盖最终请求。
    if let Some(token) = &config.token {
        headers.push(("authorization".into(), format!("Bearer {token}")));
    } else {
        let credentials = resolve_bedrock_credentials(config, options).await?;
        let service = "bedrock";
        let amz_date = amz_date_now();
        let signature_input = SigV4Request {
            method: "POST",
            path: &path,
            query: "",
            headers: &headers,
            body: &body,
            region: &region,
            service,
            access_key_id: &credentials.access_key_id,
            secret_access_key: &credentials.secret_access_key,
            session_token: credentials.session_token.as_deref(),
            amz_date: &amz_date,
        };
        let (authorization, signed_headers) = sign_sigv4(&signature_input);
        headers = signed_headers;
        headers.push(("authorization".into(), authorization));
    }

    Ok(HttpRequest {
        method: "POST".into(),
        url,
        headers,
        body: Some(body),
        timeout_ms: None,
    })
}

/// 把调用方头写进请求（大小写不敏感地覆盖同名头；跳过 SigV4 保留头）。
///
/// 对应 TS 的 `kiana-ai-custom-headers` build-step 中间件。
pub fn merge_custom_headers(
    headers: &mut Vec<(String, String)>,
    custom_headers: &IndexMap<String, String>,
) {
    for (name, value) in custom_headers {
        if is_reserved_header(name) {
            continue;
        }
        headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        headers.push((name.clone(), value.clone()));
    }
}

/// `isReservedHeader(key)`。
pub fn is_reserved_header(key: &str) -> bool {
    let lower = key.to_lowercase();
    lower.starts_with("x-amz-") || lower == "authorization" || lower == "host"
}

/// 把 HTTP 传输错误转成失败形态：取消令牌已触发时是 Aborted，否则是 Named
/// `"Error"`。
///
/// 注意 `"Error"` 本身不在 `is_retryable_failure` 的 TRANSIENT 名单里；发送阶段的
/// 传输失败是由 `send_with_retry` 的发送分支单独判断是否重试的，读流阶段失败不会重试。
pub(super) fn http_failure(
    error: HttpError,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> BedrockFailure {
    if signal.is_some_and(tokio_util::sync::CancellationToken::is_cancelled) {
        BedrockFailure::Aborted(error.message)
    } else {
        BedrockFailure::named("Error", error.message)
    }
}

/// `options.fetch` 或默认 reqwest 实现。
///
/// 默认实现构造失败时转成 [`BedrockFailure::Named`]，而不是 panic。
pub(super) fn resolve_client(
    options: &StreamOptions,
) -> Result<Arc<dyn HttpClient>, BedrockFailure> {
    if let Some(fetch) = &options.fetch {
        return Ok(fetch.clone());
    }
    let client = crate::http::reqwest_client::try_default_reqwest_client()
        .map_err(|error| BedrockFailure::named("Error", error.message))?;
    Ok(client)
}

/// 读取下一个字节块（取消令牌触发时返回中止错误）。
pub(super) async fn next_chunk(
    body: &mut ByteStream,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> Result<Option<Vec<u8>>, HttpError> {
    crate::api::kiana_messages::next_chunk(body, signal).await
}
