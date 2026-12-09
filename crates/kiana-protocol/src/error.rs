//! 面向 headless 消费者的错误码和重试信息。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Machine-readable category of a protocol or execution error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolErrorCode {
    InvalidRequest,
    UnsupportedVersion,
    LineTooLong,
    AuthenticationFailed,
    PermissionDenied,
    BillingExhausted,
    RateLimited,
    Overloaded,
    ContextLimitExceeded,
    Timeout,
    Disconnected,
    Cancelled,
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
