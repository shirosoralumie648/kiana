//! Stable v3 protocol errors and the UI-facing recovery suggestions they carry.

use serde::{Deserialize, Serialize};
use serde_json::Value;

wire_enum!("Stable wire codes for failures in the v3 control protocol.", ErrorCode {
    AlreadyInitialized => "E_ALREADY_INITIALIZED",
    Backpressure => "E_BACKPRESSURE",
    Busy => "E_BUSY",
    CapabilityDenied => "E_CAPABILITY_DENIED",
    Capacity => "E_CAPACITY",
    Conflict => "E_CONFLICT",
    DeprecatedMethod => "E_DEPRECATED_METHOD",
    FeatureDeferred => "E_FEATURE_DEFERRED",
    FocusRepairRequired => "E_FOCUS_REPAIR_REQUIRED",
    HandoffIncomplete => "E_HANDOFF_INCOMPLETE",
    IdempotencyExpired => "E_IDEMPOTENCY_EXPIRED",
    IdempotencyMismatch => "E_IDEMPOTENCY_MISMATCH",
    Invalid => "E_INVALID",
    InvalidParams => "E_INVALID_PARAMS",
    LineTooLong => "E_LINE_TOO_LONG",
    MethodNotFound => "E_METHOD_NOT_FOUND",
    NotFound => "E_NOT_FOUND",
    NotImplemented => "E_NOT_IMPLEMENTED",
    NotInitialized => "E_NOT_INITIALIZED",
    ProtocolVersion => "E_PROTOCOL_VERSION",
    RateLimited => "E_RATE_LIMITED",
    ResyncRequired => "E_RESYNC_REQUIRED",
    RetentionExpired => "E_RETENTION_EXPIRED",
    SeqGap => "E_SEQ_GAP",
    SessionBusy => "E_SESSION_BUSY",
    StaleClaim => "E_STALE_CLAIM",
    Timeout => "E_TIMEOUT",
    TokenInvalid => "E_TOKEN_INVALID",
    UiRequestGone => "E_UI_REQUEST_GONE",
    UnsupportedSchema => "E_UNSUPPORTED_SCHEMA",
});

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for ErrorCode {}

/// Protocol failure with a stable code and optional structured details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message_key: String,
    pub message_args: Vec<MessageArg>,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Box<Value>>,
}

impl ProtocolError {
    /// Constructs an error with the default fields associated with its code.
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message_key: super::sanitize::message_key("ErrorCode", code.as_str()).into(),
            message_args: Vec::new(),
            retryable: matches!(
                code,
                ErrorCode::Busy
                    | ErrorCode::RateLimited
                    | ErrorCode::SessionBusy
                    | ErrorCode::Timeout
            ),
            data: None,
        }
    }

    /// Constructs a coded error with extra structured data for the client.
    pub fn with_data(code: ErrorCode, data: Value) -> Self {
        Self {
            data: Some(Box::new(data)),
            ..Self::new(code)
        }
    }
}

wire_enum!("Stable display state associated with a v3 response.", UiState {
    Empty => "empty",
    Error => "error",
    Offline => "offline",
    Expired => "expired",
    Conflict => "conflict",
});

wire_enum!("Reason a requested projection contains no data.", EmptyReason {
    NoWork => "no_work",
    WorkDisabled => "work_disabled",
    NoPermission => "no_permission",
    Offline => "offline",
    FilteredEmpty => "filtered_empty",
});

/// Action hint included when the client has a way to respond to an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedAction {
    pub command: String,
    pub label_key: String,
}

/// Display projection of a protocol error, including its trace and localized message data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiError {
    pub state: UiState,
    pub reason: String,
    pub message_key: String,
    pub message_args: Vec<MessageArg>,
    pub doc_url: Option<String>,
    pub trace_id: String,
    pub retry_after_ms: Option<u64>,
    pub suggested_action: Option<SuggestedAction>,
}

/// Typed argument used when rendering a localized protocol message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageArg {
    Text(String),
    Number(serde_json::Number),
    Boolean(bool),
    Null(()),
}

impl EmptyReason {
    /// Converts the protocol error to a client display projection with a trace ID.
    pub fn ui_error(self, trace_id: String) -> UiError {
        let (command, label_key) = match self {
            Self::NoWork => ("work.open", "action.open_work"),
            Self::WorkDisabled => ("config.get", "action.enable_work"),
            Self::NoPermission => ("auth.status", "action.request_access"),
            Self::Offline => ("hello", "action.reconnect"),
            Self::FilteredEmpty => ("foreground.clear_filter", "action.clear_filter"),
        };
        UiError {
            state: UiState::Empty,
            reason: self.as_str().into(),
            message_key: super::sanitize::message_key("EmptyReason", self.as_str()).into(),
            message_args: vec![],
            doc_url: None,
            trace_id,
            retry_after_ms: None,
            suggested_action: Some(SuggestedAction {
                command: command.into(),
                label_key: label_key.into(),
            }),
        }
    }
}
