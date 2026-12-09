//! Request construction, quota normalization, and deterministic failover for upstream gateways.

use std::fmt;

use kiana_json::{js_num::parse_js_number, js_object::stringify, js_parse::parse, js_trim};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

mod dispatch;
pub(crate) use dispatch::provider_retry_limit;
pub use dispatch::{UpstreamGateway, UpstreamGatewayMetrics};

pub(crate) fn adapter_support(api: &str) -> Option<bool> {
    match api {
        "openai-completions"
        | "openai-responses"
        | "anthropic-messages"
        | "google-generative-ai" => Some(true),
        "google-vertex"
        | "bedrock-converse-stream"
        | "azure-openai-responses"
        | "openai-codex-responses"
        | "mistral-conversations"
        | "kiana-messages" => Some(false),
        _ => None,
    }
}

pub(crate) fn unsupported_adapter_error(api: &str) -> crate::error::AiError {
    crate::error::AiError::new(
        crate::error::AiErrorKind::Unsupported,
        format!("The {api} adapter does not support upstream gateways"),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamGatewayKind {
    NewApi,
    #[serde(rename = "sub2api")]
    Sub2Api,
    OpenAiCompatible,
}

impl UpstreamGatewayKind {
    pub const fn quota_path(self) -> Option<&'static str> {
        match self {
            Self::NewApi => Some("/api/usage/token/"),
            Self::Sub2Api => Some("/v1/usage"),
            Self::OpenAiCompatible => None,
        }
    }

    pub const fn chat_completions_path(self) -> &'static str {
        "/v1/chat/completions"
    }

    pub const fn models_path(self) -> &'static str {
        "/v1/models"
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UpstreamGatewayEndpoint {
    pub kind: UpstreamGatewayKind,
    pub base_url: String,
    /// Optional group the caller uses to resolve this endpoint's credential.
    pub channel_group: Option<String>,
    pub timeout_ms: u64,
    /// Lower values take precedence, with ties broken by configuration order.
    pub priority: u16,
}

impl UpstreamGatewayEndpoint {
    /// Accepts HTTPS and the three explicit HTTP development hosts, with optional ports.
    pub fn validate_url(&self) -> Result<Url, UpstreamGatewayError> {
        let invalid = UpstreamGatewayError::InvalidBaseUrl;
        let base = self.base_url.as_str();
        let (scheme, rest) = base.split_once("://").ok_or(invalid)?;
        let authority = rest.split('/').next().unwrap_or_default();
        if !matches!(scheme, "https" | "http")
            || authority.is_empty()
            || authority.contains(['@', '%'])
            || base.contains(['?', '#', '\\'])
            || base.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(invalid);
        }
        if scheme == "http"
            && !["localhost", "127.0.0.1", "[::1]"].into_iter().any(|host| {
                authority
                    .strip_prefix(host)
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(':'))
            })
        {
            return Err(invalid);
        }
        Url::parse(base).map_err(|_| invalid)
    }
}

impl fmt::Debug for UpstreamGatewayEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UpstreamGatewayEndpoint(<redacted>)")
    }
}

/// A validated RFC 6750 Bearer token.
pub struct UpstreamGatewaySecret(String);

impl UpstreamGatewaySecret {
    pub fn new(token: &str) -> Result<Self, UpstreamGatewayError> {
        let unpadded = token.trim_end_matches('=');
        if unpadded.is_empty()
            || !unpadded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
        {
            return Err(UpstreamGatewayError::InvalidApiKey);
        }
        Ok(Self(token.to_owned()))
    }
}

impl fmt::Debug for UpstreamGatewaySecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for UpstreamGatewaySecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

pub struct UpstreamGatewayHeaders(String);

impl UpstreamGatewayHeaders {
    pub fn new(secret: &UpstreamGatewaySecret) -> Self {
        Self(format!("Bearer {}", secret.0))
    }

    /// The Authorization value contains the credential and is intended for the transport.
    pub fn as_pairs(&self) -> [(&'static str, &str); 2] {
        [
            ("authorization", &self.0),
            ("content-type", "application/json"),
        ]
    }
}

impl fmt::Debug for UpstreamGatewayHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for UpstreamGatewayHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamFailoverDecision {
    RetryNextEndpoint,
    AbortAuthError,
    AbortClientError,
    Succeed,
}

pub const fn classify_upstream_status(status: u16) -> UpstreamFailoverDecision {
    use UpstreamFailoverDecision::*;
    match status {
        200..=299 => Succeed,
        402 | 429 | 500..=599 => RetryNextEndpoint,
        401 | 403 => AbortAuthError,
        _ => AbortClientError,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UpstreamGatewayError {
    #[error(
        "Invalid upstream base URL. The gateway requires HTTPS for remote endpoints and accepts HTTP for localhost, 127.0.0.1, and [::1]. Check `baseUrl` and use the gateway's HTTPS address for a remote server."
    )]
    InvalidBaseUrl,
    #[error("invalid upstream Bearer API key")]
    InvalidApiKey,
    #[error("upstream gateway requires at least one endpoint")]
    EmptyPool,
    #[error("upstream gateway requires one credential per endpoint")]
    CredentialCountMismatch,
    #[error("failed to initialize the upstream gateway HTTP client")]
    TransportUnavailable,
    #[error("upstream timeout and cooldown must be positive")]
    ZeroDuration,
    #[error("unknown upstream endpoint index {0}")]
    UnknownEndpoint(usize),
    #[error("upstream query payload must be a JSON object")]
    ExpectedQueryObject,
    #[error("the upstream gateway kind does not provide quota data")]
    UnsupportedQuota,
    #[error("the upstream gateway returned invalid quota data")]
    InvalidQuotaData,
}

/// Prepared POST request. The transport should reject redirects to keep credentials scoped to its URL.
pub struct UpstreamChatRequest {
    pub endpoint_index: usize,
    pub url: Url,
    pub timeout_ms: u64,
    pub headers: UpstreamGatewayHeaders,
    pub body: String,
}

impl fmt::Debug for UpstreamChatRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UpstreamChatRequest(<redacted>)")
    }
}

struct PoolEndpoint {
    config: UpstreamGatewayEndpoint,
    base_url: Url,
    last_failure_ms: Option<u64>,
}

pub struct UpstreamGatewayPool {
    endpoints: Vec<PoolEndpoint>,
    priority_order: Vec<usize>,
    cooldown_ms: u64,
}

impl UpstreamGatewayPool {
    pub fn new(
        endpoints: Vec<UpstreamGatewayEndpoint>,
        cooldown_ms: u64,
    ) -> Result<Self, UpstreamGatewayError> {
        if endpoints.is_empty() {
            return Err(UpstreamGatewayError::EmptyPool);
        }
        if cooldown_ms == 0 || endpoints.iter().any(|endpoint| endpoint.timeout_ms == 0) {
            return Err(UpstreamGatewayError::ZeroDuration);
        }
        let mut priority_order: Vec<_> = (0..endpoints.len()).collect();
        priority_order.sort_unstable_by_key(|&index| (endpoints[index].priority, index));
        let endpoints = endpoints
            .into_iter()
            .map(|config| {
                Ok(PoolEndpoint {
                    base_url: config.validate_url()?,
                    config,
                    last_failure_ms: None,
                })
            })
            .collect::<Result<_, UpstreamGatewayError>>()?;
        Ok(Self {
            endpoints,
            priority_order,
            cooldown_ms,
        })
    }

    /// Returns the highest-priority ready endpoint and its original configuration index.
    pub fn select_endpoint(&self, now_ms: u64) -> Option<(usize, &UpstreamGatewayEndpoint)> {
        self.select_untried(now_ms, &[])
            .map(|(index, endpoint)| (index, &endpoint.config))
    }

    fn select_untried(&self, now_ms: u64, tried: &[usize]) -> Option<(usize, &PoolEndpoint)> {
        self.priority_order.iter().find_map(|&index| {
            let endpoint = &self.endpoints[index];
            let ready = endpoint.last_failure_ms.is_none_or(|failed_at| {
                now_ms
                    .checked_sub(failed_at)
                    .is_some_and(|elapsed| elapsed >= self.cooldown_ms)
            });
            (ready && !tried.contains(&index)).then_some((index, endpoint))
        })
    }

    /// Opens the cooldown only for a retryable failure. Authentication errors stop the request.
    pub fn record_failure(
        &mut self,
        endpoint_index: usize,
        now_ms: u64,
        status: u16,
    ) -> Result<UpstreamFailoverDecision, UpstreamGatewayError> {
        let missing = UpstreamGatewayError::UnknownEndpoint(endpoint_index);
        let endpoint = self.endpoints.get_mut(endpoint_index).ok_or(missing)?;
        let decision = classify_upstream_status(status);
        if decision == UpstreamFailoverDecision::RetryNextEndpoint {
            endpoint.open_cooldown(now_ms);
        }
        Ok(decision)
    }

    pub fn record_success(&mut self, endpoint_index: usize) -> Result<(), UpstreamGatewayError> {
        let missing = UpstreamGatewayError::UnknownEndpoint(endpoint_index);
        let endpoint = self.endpoints.get_mut(endpoint_index).ok_or(missing)?;
        endpoint.last_failure_ms = None;
        Ok(())
    }

    /// Builds a POST using the selected endpoint's key and the caller's JSON object.
    pub fn build_chat_request(
        &self,
        endpoint_index: usize,
        secret: &UpstreamGatewaySecret,
        payload: &Value,
    ) -> Result<UpstreamChatRequest, UpstreamGatewayError> {
        let missing = UpstreamGatewayError::UnknownEndpoint(endpoint_index);
        let endpoint = self.endpoints.get(endpoint_index).ok_or(missing)?;
        if !payload.is_object() {
            return Err(UpstreamGatewayError::ExpectedQueryObject);
        }
        Ok(UpstreamChatRequest {
            endpoint_index,
            url: endpoint.request_url(endpoint.config.kind.chat_completions_path()),
            timeout_ms: endpoint.config.timeout_ms,
            headers: UpstreamGatewayHeaders::new(secret),
            body: stringify(payload),
        })
    }
}

impl PoolEndpoint {
    fn open_cooldown(&mut self, now_ms: u64) {
        self.last_failure_ms = Some(self.last_failure_ms.unwrap_or(now_ms).max(now_ms));
    }

    fn request_url(&self, route: &str) -> Url {
        let mut url = self.base_url.clone();
        let (path, query) = route
            .split_once('?')
            .map_or((route, None), |(path, query)| (path, Some(query)));
        let base_path = url.path().trim_end_matches('/');
        let mut prefix = base_path.strip_suffix("/v1").unwrap_or(base_path);
        if path.starts_with("/v1beta/") {
            prefix = prefix.strip_suffix("/v1beta").unwrap_or(prefix);
        }
        url.set_path(&format!("{prefix}{path}"));
        url.set_query(query);
        url
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamQuotaSnapshot {
    pub remaining_quota: Option<f64>,
    pub used_quota: Option<f64>,
    pub currency_unit: String,
    pub rate_limit_rpm: Option<u32>,
    pub checked_at_ms: u64,
    pub unlimited: bool,
}

pub fn parse_quota_snapshot(
    kind: UpstreamGatewayKind,
    body_str: &str,
    checked_at_ms: u64,
) -> Result<UpstreamQuotaSnapshot, UpstreamGatewayError> {
    use UpstreamGatewayKind::*;
    let default_unit = match kind {
        NewApi => "quota",
        Sub2Api => "USD",
        OpenAiCompatible => return Err(UpstreamGatewayError::UnsupportedQuota),
    };
    let invalid = UpstreamGatewayError::InvalidQuotaData;
    let root = parse(body_str).map_err(|_| invalid)?;
    let data = root.get("data").filter(|data| data.is_object());
    let data = data.unwrap_or(&root);
    if !data.is_object()
        || [root.get("success"), root.get("code"), data.get("isValid")]
            .contains(&Some(&Value::Bool(false)))
    {
        return Err(invalid);
    }
    let used_quota = quota_number(data, &["total_used", "used_quota", "used", "usedUsd"]);
    let balances = ["total_available", "remaining_quota", "remain_quota"];
    let available = quota_number(data, &balances)
        .or_else(|| quota_number(data, &["remaining", "balance"]))
        .or_else(|| {
            let granted = quota_number(data, &["total_granted", "total_quota", "limit"])?;
            let computed = granted - used_quota?;
            computed.is_finite().then_some(computed)
        });
    let (remaining_quota, unlimited) = remaining(kind, data, available);
    if remaining_quota.is_none() && !unlimited {
        return Err(invalid);
    }
    let currency_unit = ["currency_unit", "unit", "currency"]
        .into_iter()
        .find_map(|field| data.get(field).filter(|value| !value.is_null()))
        .and_then(Value::as_str)
        .filter(|unit| valid_currency_unit(unit))
        .unwrap_or(default_unit)
        .to_owned();
    let rate_limit_rpm = quota_number(data, &["rate_limit_rpm", "rateLimitRpm"])
        .filter(|rpm| rpm.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(rpm))
        .map(|rpm| rpm as u32);
    Ok(UpstreamQuotaSnapshot {
        remaining_quota,
        used_quota,
        currency_unit,
        rate_limit_rpm,
        checked_at_ms,
        unlimited,
    })
}

fn remaining(kind: UpstreamGatewayKind, data: &Value, balance: Option<f64>) -> (Option<f64>, bool) {
    let unlimited = if kind == UpstreamGatewayKind::NewApi {
        let unlimited = data.get("unlimited_quota").and_then(Value::as_bool) == Some(true);
        if let Some(owner_remaining) = data
            .get("user_quota")
            .and_then(|owner| quota_number(owner, &["total_available"]))
        {
            let remaining = balance
                .filter(|_| !unlimited)
                .map_or(owner_remaining, |value| value.min(owner_remaining));
            return (Some(remaining), false);
        }
        unlimited
    } else {
        let limits = ["daily_limit_usd", "weekly_limit_usd", "monthly_limit_usd"];
        balance == Some(-1.0)
            && data.get("subscription").is_some_and(|subscription| {
                subscription.is_object() && quota_number(subscription, &limits).is_none()
            })
    };
    (balance.filter(|_| !unlimited), unlimited)
}

fn quota_number(data: &Value, fields: &[&str]) -> Option<f64> {
    fields.iter().find_map(|&field| {
        let value = data.get(field)?;
        let number = value.as_f64().or_else(|| {
            let text = js_trim(value.as_str()?);
            (!text.is_empty()).then(|| parse_js_number(text))
        })?;
        number.is_finite().then_some(number)
    })
}

fn valid_currency_unit(unit: &str) -> bool {
    let mut bytes = unit.bytes();
    (2..=16).contains(&unit.len())
        && bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
