//! 解析容器和实例角色提供的临时凭据，供本地配置未提供完整凭据时使用。

use super::client_config::{BedrockClientConfig, BedrockCredentials};
use super::credentials::ResolvedCredentials;
use super::failure::BedrockFailure;
use super::http::execute_aws_request;
use super::options::BedrockOptions;
use crate::http::HttpRequest;
use crate::utils::provider_env::get_provider_env_value;
use serde_json::Value;

/// 容器（ECS/`AWS_CONTAINER_CREDENTIALS_*`）与 EC2 IMDS。
///
/// 设了任一个容器凭据 URI 就走 ECS；`AWS_EC2_METADATA_DISABLED` 只要不是字面量
/// `"false"` 就完全跳过 IMDS（返回 `Ok(None)`，而不是错误）；否则尝试 IMDS。
pub(super) async fn remote_provider_credentials(
    _config: &BedrockClientConfig,
    options: &BedrockOptions,
) -> Result<Option<ResolvedCredentials>, BedrockFailure> {
    let env = options.base.env.as_ref();
    let relative = get_provider_env_value("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", env);
    let full = get_provider_env_value("AWS_CONTAINER_CREDENTIALS_FULL_URI", env);
    if relative.is_some() || full.is_some() {
        return Ok(Some(ecs_container_credentials(options).await?));
    }
    if get_provider_env_value("AWS_EC2_METADATA_DISABLED", env)
        .is_some_and(|value| value != "false")
    {
        return Ok(None);
    }
    Ok(Some(imds_credentials(options).await?))
}

/// `fromContainerMetadata`：relative URI 固定指向 `169.254.170.2`，full URI 只允许 loopback。
///
/// full URI 的主机被限制为 `localhost`/`127.0.0.1`、协议限制为 http/https，不满足
/// 直接报错；relative URI 则固定拼到 `169.254.170.2`。认证 token 支持直接值或 token
/// 文件（二选一，直接值优先）。请求超时固定 1000ms。
pub(super) async fn ecs_container_credentials(
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let env = options.base.env.as_ref();
    let url = if let Some(relative) =
        get_provider_env_value("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", env)
    {
        format!("http://169.254.170.2{relative}")
    } else if let Some(full) = get_provider_env_value("AWS_CONTAINER_CREDENTIALS_FULL_URI", env) {
        let parsed = url::Url::parse(&full).map_err(|_| {
            BedrockFailure::named(
                "Error",
                format!("{full} is not a valid container metadata service URL"),
            )
        })?;
        let host = parsed.host_str().unwrap_or_default();
        if host != "localhost" && host != "127.0.0.1" {
            return Err(BedrockFailure::named(
                "Error",
                format!("{host} is not a valid container metadata service hostname"),
            ));
        }
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return Err(BedrockFailure::named(
                "Error",
                format!(
                    "{} is not a valid container metadata service protocol",
                    parsed.scheme()
                ),
            ));
        }
        full
    } else {
        return Err(BedrockFailure::named(
            "Error",
            "The container metadata credential provider cannot be used unless the AWS_CONTAINER_CREDENTIALS_RELATIVE_URI or AWS_CONTAINER_CREDENTIALS_FULL_URI environment variable is set",
        ));
    };
    let mut headers = Vec::new();
    if let Some(token) = get_provider_env_value("AWS_CONTAINER_AUTHORIZATION_TOKEN", env) {
        headers.push(("authorization".to_string(), token));
    } else if let Some(path) = get_provider_env_value("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE", env)
    {
        let token = std::fs::read_to_string(&path).map_err(|error| {
            BedrockFailure::named(
                "Error",
                format!("Unable to read the container authorization token file {path}: {error}"),
            )
        })?;
        headers.push(("authorization".to_string(), token.trim().to_string()));
    }
    let (status, body) = execute_aws_request(
        HttpRequest {
            method: "GET".into(),
            url,
            headers,
            body: None,
            timeout_ms: Some(1000),
        },
        options,
    )
    .await?;
    parse_imds_credentials(status, &body)
}

/// `fromInstanceMetadata`（IMDSv2 token，失败时退回 IMDSv1）。
///
/// 步骤：PUT `/latest/api/token` 取 token（失败或非 2xx 就退回 v1，不报错）；GET
/// 角色名列表，取第一行；再 GET 该角色的凭据 JSON，交给
/// `parse_imds_credentials`。所有请求超时 1000ms，端点可用
/// `AWS_EC2_METADATA_SERVICE_ENDPOINT` 覆盖。
pub(super) async fn imds_credentials(
    options: &BedrockOptions,
) -> Result<ResolvedCredentials, BedrockFailure> {
    let env = options.base.env.as_ref();
    let endpoint = get_provider_env_value("AWS_EC2_METADATA_SERVICE_ENDPOINT", env)
        .unwrap_or_else(|| "http://169.254.169.254".to_string());
    let base = endpoint.trim_end_matches('/').to_string();
    // IMDSv2：先取 token；任何失败都退回 IMDSv1（不阻断）。
    let token = match execute_aws_request(
        HttpRequest {
            method: "PUT".into(),
            url: format!("{base}/latest/api/token"),
            headers: vec![(
                "x-aws-ec2-metadata-token-ttl-seconds".to_string(),
                "21600".to_string(),
            )],
            body: None,
            timeout_ms: Some(1000),
        },
        options,
    )
    .await
    {
        Ok((status, body)) if (200..300).contains(&status) => Some(body.trim().to_string()),
        _ => None,
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        headers.push(("x-aws-ec2-metadata-token".to_string(), token));
    }
    let (status, body) = execute_aws_request(
        HttpRequest {
            method: "GET".into(),
            url: format!("{base}/latest/meta-data/iam/security-credentials/"),
            headers: headers.clone(),
            body: None,
            timeout_ms: Some(1000),
        },
        options,
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(BedrockFailure::named(
            "Error",
            "Error response received from instance metadata service",
        ));
    }
    let role = body.trim().lines().next().unwrap_or("").trim().to_string();
    let (status, body) = execute_aws_request(
        HttpRequest {
            method: "GET".into(),
            url: format!("{base}/latest/meta-data/iam/security-credentials/{role}"),
            headers,
            body: None,
            timeout_ms: Some(1000),
        },
        options,
    )
    .await?;
    parse_imds_credentials(status, &body)
}

/// 解析 IMDS/ECS 凭据 JSON。
///
/// 非 2xx → 固定错误文案。JSON 解析失败或 AK/SK 任一为空 → 错误；`Token` 作为
/// session token（空串视为缺失）。
fn parse_imds_credentials(status: u16, body: &str) -> Result<ResolvedCredentials, BedrockFailure> {
    if !(200..300).contains(&status) {
        return Err(BedrockFailure::named(
            "Error",
            "Error response received from instance metadata service",
        ));
    }
    let parsed: Value = serde_json::from_str(body).map_err(|error| {
        BedrockFailure::named(
            "Error",
            format!("Invalid response received from instance metadata service. {error}"),
        )
    })?;
    let access_key_id = parsed
        .get("AccessKeyId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let secret_access_key = parsed
        .get("SecretAccessKey")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return Err(BedrockFailure::named(
            "Error",
            "Invalid response received from instance metadata service.",
        ));
    }
    Ok(ResolvedCredentials::new(
        BedrockCredentials {
            access_key_id: access_key_id.to_string(),
            secret_access_key: secret_access_key.to_string(),
            session_token: parsed
                .get("Token")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty())
                .map(str::to_string),
        },
        parsed.get("Expiration").and_then(Value::as_str),
    ))
}
