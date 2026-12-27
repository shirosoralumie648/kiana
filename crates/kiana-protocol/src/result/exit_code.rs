//! Maps terminal result categories to stable process exit codes.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::{ProtocolError, ProtocolErrorCode};

use super::{ProtocolStopReason, ResultSubtype, normalize_terminal_subtype};

/// Process exit status defined by the headless CI contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(try_from = "u8", into = "u8")]
pub enum CiExitCode {
    /// Invocation completed successfully.
    Success = 0,
    /// Invalid arguments, configuration, or protocol input.
    UsageOrConfigError = 2,
    /// Authentication or credentials failed.
    AuthError = 3,
    /// A permission, policy, or sandbox decision blocked the operation.
    PermissionDenied = 4,
    /// A budget, turn, time, or rate limit was exhausted.
    BudgetOrTimeoutExceeded = 5,
    /// The user or a signal interrupted the invocation.
    Interrupted = 130,
}

impl CiExitCode {
    /// All statuses assigned by the headless CI contract.
    pub const ALL: [Self; 6] = [
        Self::Success,
        Self::UsageOrConfigError,
        Self::AuthError,
        Self::PermissionDenied,
        Self::BudgetOrTimeoutExceeded,
        Self::Interrupted,
    ];

    /// Returns the native process status.
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    /// Assigns a status when the structured error identifies a standardized cause.
    pub const fn from_error_code(error_code: ProtocolErrorCode) -> Option<Self> {
        ResultErrorCategory::from_error_code(error_code).ci_exit_code()
    }

    /// Infers a status from legacy terminal fields, when they identify the cause.
    pub const fn from_terminal(
        subtype: ResultSubtype,
        stop_reason: Option<ProtocolStopReason>,
    ) -> Option<Self> {
        match (
            normalize_terminal_subtype(subtype, stop_reason),
            stop_reason,
        ) {
            (_, Some(ProtocolStopReason::Aborted)) => Some(Self::Interrupted),
            (ResultSubtype::ErrorBudget | ResultSubtype::ErrorMaxStructuredOutputRetries, _)
            | (
                ResultSubtype::ErrorDuringExecution,
                Some(
                    ProtocolStopReason::TurnCapped
                    | ProtocolStopReason::TokenCapped
                    | ProtocolStopReason::CostCapped
                    | ProtocolStopReason::TimeCapped,
                ),
            ) => Some(Self::BudgetOrTimeoutExceeded),
            (ResultSubtype::Success, _) => Some(Self::Success),
            (ResultSubtype::ErrorDuringExecution, _) => None,
        }
    }
}

impl From<CiExitCode> for u8 {
    fn from(exit_code: CiExitCode) -> Self {
        exit_code as Self
    }
}

impl TryFrom<u8> for CiExitCode {
    type Error = ProtocolError;

    fn try_from(exit_code: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|candidate| u8::from(*candidate) == exit_code)
            .ok_or(ProtocolError::UnexpectedFieldValue {
                field: "exit_code".into(),
                expected: "one of 0, 2, 3, 4, 5, or 130",
            })
    }
}

impl JsonSchema for CiExitCode {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CiExitCode".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer",
            "enum": Self::ALL.map(u8::from),
        })
    }
}

/// Broad classification of a headless failure for CI and SDK consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultErrorCategory {
    /// 用法或配置错误（对应退出码 2）。
    UsageOrConfigError,
    /// 认证失败（对应退出码 3）。
    AuthError,
    /// 权限被拒绝（对应退出码 4）。
    PermissionDenied,
    /// 预算或时间耗尽（对应退出码 5）。
    BudgetOrTimeoutExceeded,
    /// 被中断（对应退出码 130）。
    Interrupted,
    /// An execution failure without a more specific CI status.
    ExecutionError,
}

impl ResultErrorCategory {
    /// Groups specific protocol errors by their CI meaning.
    pub const fn from_error_code(error_code: ProtocolErrorCode) -> Self {
        match error_code {
            ProtocolErrorCode::InvalidRequest
            | ProtocolErrorCode::UnsupportedVersion
            | ProtocolErrorCode::LineTooLong => Self::UsageOrConfigError,
            ProtocolErrorCode::AuthenticationFailed => Self::AuthError,
            ProtocolErrorCode::PermissionDenied => Self::PermissionDenied,
            ProtocolErrorCode::BillingExhausted
            | ProtocolErrorCode::RateLimited
            | ProtocolErrorCode::ContextLimitExceeded
            | ProtocolErrorCode::Timeout => Self::BudgetOrTimeoutExceeded,
            ProtocolErrorCode::Cancelled => Self::Interrupted,
            ProtocolErrorCode::Overloaded
            | ProtocolErrorCode::Disconnected
            | ProtocolErrorCode::InternalError => Self::ExecutionError,
        }
    }

    /// Returns the standardized status for this category, when one is defined.
    pub const fn ci_exit_code(self) -> Option<CiExitCode> {
        match self {
            Self::UsageOrConfigError => Some(CiExitCode::UsageOrConfigError),
            Self::AuthError => Some(CiExitCode::AuthError),
            Self::PermissionDenied => Some(CiExitCode::PermissionDenied),
            Self::BudgetOrTimeoutExceeded => Some(CiExitCode::BudgetOrTimeoutExceeded),
            Self::Interrupted => Some(CiExitCode::Interrupted),
            Self::ExecutionError => None,
        }
    }
}
