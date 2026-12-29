//! 【云端 / 远控纯契约】上游配额中转的传输无关契约，与本地子进程 [`crate::KianaClient`] 零耦合。
//!
//! 调用方提供时钟、凭据解析和 HTTP 传输。

use std::{collections::BTreeSet, fmt, iter, net::Ipv6Addr};

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::MAX_SAFE_JSON_INTEGER;

/// Gateway API variants with distinct quota endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamGatewayKind {
    /// New API 协议；配额查询走 `/api/usage/token/`。
    NewApi,
    /// Sub2Api 协议；配额查询走 `/v1/usage`。
    #[serde(rename = "sub2api")]
    Sub2Api,
    /// OpenAI 兼容协议；没有统一的配额查询端点。
    OpenAiCompatible,
}

impl UpstreamGatewayKind {
    /// 网关当前 API key 的只读配额路径。通用 OpenAI 兼容协议没有统一配额端点。
    pub fn quota_path(self) -> Option<&'static str> {
        match self {
            Self::NewApi => Some("/api/usage/token/"),
            Self::Sub2Api => Some("/v1/usage"),
            Self::OpenAiCompatible => None,
        }
    }
}

/// Upstream routing, timeout, and credential-reference configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamGatewayConfig {
    /// 上游网关协议类型，决定配额查询路径。
    pub kind: UpstreamGatewayKind,
    /// 首选上游的基址；进入冷却期后按 `fallback_endpoints` 的顺序回退。
    pub base_url: String,
    /// 调用方交给凭据解析器的引用。
    pub api_key_ref: String,
    /// 用于选择对应组的凭据。上游通过已解析的 key 识别组。
    pub channel_group: Option<String>,
    /// 单次上游请求的超时毫秒数；为 0 时构造路由器返回 `ZeroDuration`。
    pub timeout_ms: u64,
    /// 按优先级列出的受信任备用基址，沿用同一种上游协议。
    #[serde(default)]
    pub fallback_endpoints: Vec<String>,
}

impl UpstreamGatewayConfig {
    /// 构造发往已选定上游的 Bearer 请求头。调用方传入该端点已解析的 key。
    pub fn build_request_headers(
        &self,
        resolved_api_key: &str,
    ) -> Result<GatewayRequestHeaders, GatewayRequestError> {
        for (index, base_url) in iter::once(&self.base_url)
            .chain(&self.fallback_endpoints)
            .enumerate()
        {
            if validated_base_url(base_url).is_none() {
                return Err(GatewayRequestError::InvalidBaseUrl { index });
            }
        }
        let token = resolved_api_key.trim_end_matches('=');
        if token.is_empty()
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
        {
            return Err(GatewayRequestError::InvalidApiKey);
        }
        Ok(GatewayRequestHeaders {
            authorization: format!("Bearer {resolved_api_key}"),
        })
    }

    /// 编码 Chat Completions 或 Responses 的 JSON 查询对象，保留调用方提供的字段。
    pub fn build_query_payload(&self, payload: &Value) -> Result<String, GatewayRequestError> {
        if !payload.is_object() {
            return Err(GatewayRequestError::ExpectedQueryObject);
        }
        Ok(stringify(payload))
    }
}

/// 已解析的凭据仅由传输通过显式方法读取。调试格式会脱敏。
pub struct GatewayRequestHeaders {
    authorization: String,
}

impl GatewayRequestHeaders {
    /// 仅供 HTTP 传输发送请求。返回的 Authorization 值包含真实凭据。
    pub fn as_pairs(&self) -> [(&'static str, &str); 2] {
        [
            ("authorization", self.authorization.as_str()),
            ("content-type", "application/json"),
        ]
    }

    /// 导出可安全记录的非敏感请求元数据。
    pub fn to_json(&self) -> String {
        stringify(&serde_json::json!({"content-type": "application/json"}))
    }
}

impl fmt::Debug for GatewayRequestHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GatewayRequestHeaders")
            .field("authorization", &"<redacted>")
            .finish()
    }
}

/// Invalid route, credential, or query payload for an upstream request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GatewayRequestError {
    /// `base_url` 或 `fallback_endpoints[index]` 不是合法的 http(s) 基址。
    #[error("invalid upstream base URL at route index {index}")]
    InvalidBaseUrl {
        /// 出错端点在路由表中的序号：0 是首选 base_url，之后依次是 fallback_endpoints。
        index: usize,
    },
    /// 解析出的 API key 为空，或含 Bearer 令牌不允许的字符。
    #[error("invalid upstream Bearer API key")]
    InvalidApiKey,
    /// 传给 `build_query_payload` 的载荷不是 JSON 对象。
    #[error("upstream query payload must be a JSON object")]
    ExpectedQueryObject,
}

/// Quota and rate-limit measurements captured at a specific time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    /// 剩余额度数量；必须有限，否则 `to_json` 失败。
    pub remaining_quota: f64,
    /// 已用额度数量；必须有限，否则 `to_json` 失败。
    pub used_quota: f64,
    /// 额度数值的货币单位。
    pub currency_unit: String,
    /// 每分钟请求数上限；上游未提供时为 `None`。
    pub rate_limit_rpm: Option<u32>,
    /// 快照采集的毫秒时间戳；超过 `MAX_SAFE_JSON_INTEGER` 时 `to_json` 失败。
    pub checked_at_ms: u64,
}

impl QuotaSnapshot {
    /// 在额度有限且毫秒时间戳可由 JavaScript 精确表示时编码快照。
    pub fn to_json(&self) -> Result<String, InvalidQuotaSnapshot> {
        if !self.remaining_quota.is_finite()
            || !self.used_quota.is_finite()
            || self.checked_at_ms > MAX_SAFE_JSON_INTEGER
        {
            return Err(InvalidQuotaSnapshot);
        }
        let value = serde_json::to_value(self).map_err(|_| InvalidQuotaSnapshot)?;
        Ok(stringify(&value))
    }
}

/// The snapshot contains a quota amount or timestamp that cannot be encoded safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("quota amounts must be finite and checked_at_ms must be a safe JSON integer")]
pub struct InvalidQuotaSnapshot;

/// The chosen endpoint or the time when an endpoint becomes eligible again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayRouteDecision {
    /// 使用首选上游 `base_url`。
    Primary {
        /// 当前选中的首选上游基址。
        base_url: String,
    },
    /// 首选处于冷却期，改用这个备用 `base_url`。
    Fallback {
        /// 冷却期内选中的备用上游基址。
        base_url: String,
    },
    /// 所有端点都在冷却期；`retry_at_ms` 是最早可重试的毫秒时刻，超出时钟范围时为 `u64::MAX`。
    Unavailable {
        /// 最早可重试的毫秒时刻；时钟值溢出时为 `u64::MAX`。
        retry_at_ms: u64,
    },
}

/// Invalid static gateway options detected before routing begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GatewayConfigError {
    /// 上游 API key 引用为空白。
    #[error("upstream API key reference is empty")]
    EmptyApiKeyRef,
    /// `timeout_ms` 或冷却时长为 0。
    #[error("upstream timeout and cooldown must be positive")]
    ZeroDuration,
    /// 第 `index` 个端点（0 起算，含首选和备用）的基址不合法。
    #[error("invalid upstream base URL at route index {index}")]
    InvalidBaseUrl {
        /// 第几个端点（0 起算，含首选和备用）的基址不合法。
        index: usize,
    },
    /// 第 `index` 个端点的基址与前面的重复。
    #[error("duplicate upstream base URL at route index {index}")]
    DuplicateBaseUrl {
        /// 与前面端点重复的那个端点的序号（0 起算）。
        index: usize,
    },
}

/// 固定优先级的熔断路由。失败端点在冷却窗口中不参与选择，到期后自动恢复。
/// 路由和故障报告使用调用方同一单调时钟的毫秒值。
#[derive(Debug)]
pub struct UpstreamGatewayRouter {
    config: UpstreamGatewayConfig,
    cooldown_ms: u64,
    last_failure_ms: Vec<Option<u64>>,
}

impl UpstreamGatewayRouter {
    /// Validates endpoint URLs and starts with every endpoint available.
    pub fn new(
        mut config: UpstreamGatewayConfig,
        cooldown_ms: u64,
    ) -> Result<Self, GatewayConfigError> {
        if config.api_key_ref.trim().is_empty() {
            return Err(GatewayConfigError::EmptyApiKeyRef);
        }
        if config.timeout_ms == 0 || cooldown_ms == 0 {
            return Err(GatewayConfigError::ZeroDuration);
        }
        let mut seen = BTreeSet::new();
        for (index, base_url) in iter::once(&mut config.base_url)
            .chain(&mut config.fallback_endpoints)
            .enumerate()
        {
            let Some(validated) = validated_base_url(base_url) else {
                return Err(GatewayConfigError::InvalidBaseUrl { index });
            };
            base_url.truncate(validated.len());
            if !seen.insert(base_url.as_str()) {
                return Err(GatewayConfigError::DuplicateBaseUrl { index });
            }
        }
        Ok(Self {
            last_failure_ms: vec![None; 1 + config.fallback_endpoints.len()],
            config,
            cooldown_ms,
        })
    }

    /// Returns the validated routing configuration.
    pub fn config(&self) -> &UpstreamGatewayConfig {
        &self.config
    }

    /// 依次选择主站和备用站。全部熔断时返回最早可重试的时刻，超出时钟范围时返回 `u64::MAX`。
    pub fn route(&self, now_ms: u64) -> GatewayRouteDecision {
        let mut retry_at_ms = u64::MAX;
        for (index, (base_url, &last_failure_ms)) in
            self.endpoints().zip(&self.last_failure_ms).enumerate()
        {
            if let Some(failed_at_ms) = last_failure_ms
                && now_ms.saturating_sub(failed_at_ms) < self.cooldown_ms
            {
                retry_at_ms = retry_at_ms.min(failed_at_ms.saturating_add(self.cooldown_ms));
                continue;
            }
            let base_url = base_url.to_owned();
            return if index == 0 {
                GatewayRouteDecision::Primary { base_url }
            } else {
                GatewayRouteDecision::Fallback { base_url }
            };
        }
        GatewayRouteDecision::Unavailable { retry_at_ms }
    }

    /// 对已配置端点的一次可切换上游故障开启或延长冷却窗口。
    /// 调用方区分上游故障与单个请求的输入错误。
    pub fn record_failure(&mut self, base_url: &str, now_ms: u64) -> bool {
        let base_url = base_url.trim_end_matches('/');
        let Some(index) = self.endpoints().position(|endpoint| endpoint == base_url) else {
            return false;
        };
        let last_failure_ms = &mut self.last_failure_ms[index];
        *last_failure_ms = Some(last_failure_ms.map_or(now_ms, |last_ms| last_ms.max(now_ms)));
        true
    }

    fn endpoints(&self) -> impl Iterator<Item = &str> {
        iter::once(self.config.base_url.as_str())
            .chain(self.config.fallback_endpoints.iter().map(String::as_str))
    }
}

fn validated_base_url(base_url: &str) -> Option<&str> {
    let base = base_url.trim_end_matches('/');
    let (scheme, rest) = base.split_once("://")?;
    let authority = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https")
        || authority.contains(['@', '%'])
        || base.contains(['?', '#', '\\'])
        || base.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    let host = authority_host(authority)?;
    if scheme == "http" && !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    Some(base)
}

fn authority_host(authority: &str) -> Option<&str> {
    let host_end = if authority.starts_with('[') {
        let close = authority.find(']')?;
        authority[1..close].parse::<Ipv6Addr>().ok()?;
        close + 1
    } else {
        let host_end = authority.find(':').unwrap_or(authority.len());
        let host = &authority[..host_end];
        let name = host.strip_suffix('.').unwrap_or(host);
        if name.len() > 253 || !name.split('.').all(valid_dns_label) {
            return None;
        }
        host_end
    };
    let (host, suffix) = authority.split_at(host_end);
    if !suffix.is_empty() {
        let port = suffix.strip_prefix(':')?;
        if !port.bytes().all(|byte| byte.is_ascii_digit()) || port.parse::<u16>().is_err() {
            return None;
        }
    }
    Some(host)
}

fn valid_dns_label(label: &str) -> bool {
    label.len() <= 63
        && label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}
