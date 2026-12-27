//! 面向 headless 消费者的错误码和重试信息。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Machine-readable category of a protocol or execution error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolErrorCode {
    /// 请求本身不合法（缺字段、类型不对或取值越界）；重试不会改变结果。
    InvalidRequest,
    /// 客户端要求的协议版本不受支持；需要升级或改用兼容版本。
    UnsupportedVersion,
    /// 单行超过读取器的字节上限，该行会被丢弃。
    LineTooLong,
    /// 凭据缺失、过期或校验失败；需要重新认证。
    AuthenticationFailed,
    /// 调用方没有执行该操作的权限。
    PermissionDenied,
    /// 账户的计费额度已用尽；充值或等下一周期后可能恢复。
    BillingExhausted,
    /// 触发了速率限制；可参考 `retry_after_ms` 稍后重试。
    RateLimited,
    /// 服务端暂时过载；通常可退避后重试。
    Overloaded,
    /// 上下文超出模型上限，需要压缩或换更短的输入。
    ContextLimitExceeded,
    /// 操作在限定时间内没有完成。
    Timeout,
    /// 连接在操作完成前断开。
    Disconnected,
    /// 操作被调用方取消。
    Cancelled,
    /// 服务端内部错误，无法归入更具体的分类。
    InternalError,
}

/// Structured error with retry information for headless clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[error("{message}")]
pub struct ErrorInfo {
    /// Machine-readable error category.
    pub code: ProtocolErrorCode,
    /// Human-readable explanation of the error.
    pub message: String,
    /// Whether the operation can be retried.
    pub retryable: bool,
    /// Suggested delay in milliseconds before retrying, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    /// HTTP response status code, when the error came from an HTTP request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// Optional structured metadata specific to this error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl ErrorInfo {
    /// Creates a structured protocol error with its display message and retry flag.
    pub fn new(code: ProtocolErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
            retry_after_ms: None,
            http_status: None,
            details: None,
        }
    }
}
