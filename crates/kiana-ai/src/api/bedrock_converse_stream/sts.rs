//! 通过 STS 换取角色临时凭据，区分现有凭据签名与 Web 身份令牌两条路径。

use super::client_config::BedrockCredentials;
use super::credentials::ResolvedCredentials;
use super::failure::{BedrockErrorMetadata, BedrockFailure, now_unix_ms};
use super::http::execute_aws_request;
use super::options::BedrockOptions;
use super::signature::{AWS_URI_ENCODE_SET, SigV4Request, amz_date_now, sign_sigv4};
use crate::http::HttpRequest;
use crate::utils::provider_env::get_provider_env_value;

/// `AssumeRole`（STS query 协议 + SigV4）。
///
/// 用源凭据给表单请求签名；`RoleSessionName` 缺省是 `aws-sdk-js-<毫秒时间戳>`，
/// `DurationSeconds` 缺省 3600（无法解析时也用默认值）。成功/失败都交给
/// `parse_sts_credentials` 解释 XML 响应。
#[allow(clippy::too_many_arguments)]
pub(super) async fn assume_role(
    role_arn: &str,
    role_session_name: Option<&str>,
    external_id: Option<&str>,
    duration_seconds: Option<&str>,
    region: &str,
    source: &BedrockCredentials,
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let session_name = match role_session_name.filter(|value| !value.is_empty()) {
        Some(name) => name.to_string(),
        None => format!("aws-sdk-js-{}", now_unix_ms()),
    };
    // `parseInt(profile.duration_seconds || "3600", 10)`。
    let duration = duration_seconds
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(3600);
    let mut pairs: Vec<(&str, String)> = vec![
        ("Action", "AssumeRole".to_string()),
        ("Version", "2011-06-15".to_string()),
        ("RoleArn", role_arn.to_string()),
        ("RoleSessionName", session_name),
    ];
    if let Some(external_id) = external_id.filter(|value| !value.is_empty()) {
        pairs.push(("ExternalId", external_id.to_string()));
    }
    pairs.push(("DurationSeconds", duration.to_string()));
    let form = aws_query_encode(&pairs);
    let url = sts_endpoint(region, options);
    let host = url_host(&url);
    let headers = vec![
        (
            "content-type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        ),
        ("host".to_string(), host),
    ];
    let amz_date = amz_date_now();
    let (authorization, signed_headers) = sign_sigv4(&SigV4Request {
        method: "POST",
        path: "/",
        query: "",
        headers: &headers,
        body: form.as_bytes(),
        region,
        service: "sts",
        access_key_id: &source.access_key_id,
        secret_access_key: &source.secret_access_key,
        session_token: source.session_token.as_deref(),
        amz_date: &amz_date,
    });
    let mut headers = signed_headers;
    headers.push(("authorization".to_string(), authorization));
    let (status, body) = execute_aws_request(
        HttpRequest {
            method: "POST".into(),
            url,
            headers,
            body: Some(form.into_bytes()),
            timeout_ms: None,
        },
        options,
    )
    .await?;
    parse_sts_credentials(status, &body)
}

/// `AssumeRoleWithWebIdentity`（不签名）。
///
/// 该 STS 操作靠 `WebIdentityToken` 本身鉴权，因此请求不带 SigV4；响应同样交给
/// `parse_sts_credentials`。
pub(super) async fn assume_role_with_web_identity(
    role_arn: &str,
    role_session_name: Option<&str>,
    token: &str,
    region: &str,
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let session_name = match role_session_name.filter(|value| !value.is_empty()) {
        Some(name) => name.to_string(),
        None => format!("aws-sdk-js-{}", now_unix_ms()),
    };
    let pairs: Vec<(&str, String)> = vec![
        ("Action", "AssumeRoleWithWebIdentity".to_string()),
        ("Version", "2011-06-15".to_string()),
        ("RoleArn", role_arn.to_string()),
        ("RoleSessionName", session_name),
        ("WebIdentityToken", token.to_string()),
    ];
    let form = aws_query_encode(&pairs);
    let (status, body) = execute_aws_request(
        HttpRequest {
            method: "POST".into(),
            url: sts_endpoint(region, options),
            headers: vec![(
                "content-type".to_string(),
                "application/x-www-form-urlencoded".to_string(),
            )],
            body: Some(form.into_bytes()),
            timeout_ms: None,
        },
        options,
    )
    .await?;
    parse_sts_credentials(status, &body)
}

/// 解析 STS 的 XML 响应。
///
/// 非 2xx：用 `<Code>`/`<Message>` 构造 [`BedrockFailure::Named`] 并附 status 与原始
/// body；2xx 时读 `<AccessKeyId>`/`<SecretAccessKey>`/`<SessionToken>`，缺 AK/SK 报错。
fn parse_sts_credentials(status: u16, body: &str) -> Result<ResolvedCredentials, BedrockFailure> {
    if !(200..300).contains(&status) {
        let name = xml_tag(body, "Code").unwrap_or_else(|| "Error".to_string());
        let message = xml_tag(body, "Message").unwrap_or_else(|| body.to_string());
        return Err(BedrockFailure::Named {
            name,
            message,
            metadata: Some(BedrockErrorMetadata {
                http_status_code: Some(status as f64),
                request_id: None,
            }),
            body: Some(body.to_string()),
        });
    }
    let access_key_id = xml_tag(body, "AccessKeyId").unwrap_or_default();
    let secret_access_key = xml_tag(body, "SecretAccessKey").unwrap_or_default();
    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return Err(BedrockFailure::named(
            "Error",
            "STS response did not contain credentials",
        ));
    }
    Ok(ResolvedCredentials::new(
        BedrockCredentials {
            access_key_id,
            secret_access_key,
            session_token: xml_tag(body, "SessionToken").filter(|token| !token.is_empty()),
        },
        xml_tag(body, "Expiration").as_deref(),
    ))
}

/// 取 XML 里第一个 `<tag>...</tag>` 的文本。
///
/// 只用于 STS 的固定形状响应，不处理命名空间、CDATA 或实体转义；标签不存在返回
/// `None`。
fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// STS 端点：`AWS_ENDPOINT_URL_STS` 优先；`AWS_STS_REGIONAL_ENDPOINTS=legacy` 用全局
/// 端点；否则按 region 拼 `https://sts.<region>.amazonaws.com/`。
fn sts_endpoint(region: &str, options: &BedrockOptions) -> String {
    if let Some(endpoint) =
        get_provider_env_value("AWS_ENDPOINT_URL_STS", options.base.env.as_ref())
    {
        return endpoint;
    }
    if get_provider_env_value("AWS_STS_REGIONAL_ENDPOINTS", options.base.env.as_ref())
        .is_some_and(|value| value == "legacy")
    {
        return "https://sts.amazonaws.com/".to_string();
    }
    format!("https://sts.{region}.amazonaws.com/")
}

/// 从 URL 取 `host[:port]`，用于 STS 请求的 `host` 头；解析失败返回空串。
fn url_host(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return String::new();
    };
    match (parsed.host_str(), parsed.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => String::new(),
    }
}

/// 按 AWS query 协议编码表单：键和值都用 `AWS_URI_ENCODE_SET`，用 `&` 连接。
/// 空格编码为 `%20`（不是 `+`）。
fn aws_query_encode(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                percent_encoding::utf8_percent_encode(key, AWS_URI_ENCODE_SET),
                percent_encoding::utf8_percent_encode(value, AWS_URI_ENCODE_SET)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}
