//! SDK errors for launch, configuration, protocol, and query failures.

use std::io;
use std::path::PathBuf;

use kiana_protocol::error::{ErrorInfo, ProtocolErrorCode};
use kiana_protocol::result::{
    CiExitCode, PermissionDenial, ProtocolStopReason, ResultBudget, ResultErrorCategory,
    ResultObject, ResultSubtype,
};

/// 启动、配置、传输或结束 Kiana 会话时发生的错误。
///
/// 常见失败均提供可编程匹配的语义化变体，并可通过 [`Self::ci_exit_code`] 映射到
/// 无头契约的 [`CiExitCode`]（`0/2/3/4/5/130`）。
#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    /// 可执行文件未找到或安装路径无效。
    #[error(
        "Failed to start Kiana binary at '{}' ({source}). \
         Fix: install `kiana` into PATH, set KIANA_BIN=/path/to/kiana, \
         or pass KianaOptions::new().executable(\"/path/to/kiana\").",
        executable.display()
    )]
    BinaryNotFound {
        /// 启动失败的 Kiana 可执行文件路径，来自 `KianaOptions::executable`、`KIANA_BIN` 环境变量（默认值 `kiana` 时）或 PATH 解析；错误文本用它提示该改哪里。
        executable: PathBuf,
        /// 导致找不到可执行文件的底层 I/O 错误，用来区分路径不存在还是权限不足。
        #[source]
        source: io::Error,
    },
    /// 启动子进程失败（如权限不足或目标非可执行文件）。
    #[error("Failed to spawn Kiana binary at '{}': {source}", executable.display())]
    Spawn {
        /// 尝试启动的 Kiana 可执行文件路径，出错时与错误消息一起显示。
        executable: PathBuf,
        /// `std::process::Command::spawn` 返回的 I/O 错误；权限不足或文件不可执行时看它。
        #[source]
        source: io::Error,
    },
    /// 启动前参数配置冲突或非法，或 CLI 因参数错误退出。
    #[error("Invalid Kiana configuration ({field}): {message}{}", format_suggestion(suggestion.as_deref()))]
    InvalidConfig {
        /// 出错的配置项名称，便于直接定位到对应参数。
        field: String,
        /// 配置为什么非法的说明，由 Kiana CLI 给出。
        message: String,
        /// 可选的修正建议；CLI 没给建议时为 `None`，错误文本会省略这一段。
        suggestion: Option<String>,
    },
    /// 鉴权失败、凭据无效或当前无可用模型。
    #[error("Kiana authentication failed: {detail}")]
    AuthRequired {
        /// 需要鉴权的服务方标识；上游没给出时为 `None`。
        provider: Option<String>,
        /// 鉴权失败的详细说明，由 Kiana 子进程返回。
        detail: String,
        /// 结构化错误信息（类型、重试提示等）；协议没带时为 `None`。
        error_info: Option<Box<ErrorInfo>>,
    },
    /// 权限、策略或沙箱拦截了操作。
    #[error("Kiana permission denied: {detail}")]
    PermissionDenied {
        /// 权限被拒绝的详细说明。
        detail: String,
        /// 逐条列出的拒绝记录，说明哪个操作被哪条策略拦下。
        denials: Vec<PermissionDenial>,
        /// 可选的结构化错误信息；协议没带时为 `None`。
        error_info: Option<Box<ErrorInfo>>,
    },
    /// 预算（轮次/Token/费用/墙钟时间）或上游限流耗尽。
    #[error("Kiana budget or limit exceeded: {detail}")]
    BudgetExceeded {
        /// 预算或限流耗尽的说明文字。
        detail: String,
        /// 耗尽的预算明细；结果未附带预算数据时为 `None`。
        budget: Option<ResultBudget>,
        /// 协议给出的停止原因；没有时为 `None`。
        stop_reason: Option<ProtocolStopReason>,
        /// 可选的结构化错误信息；协议没带时为 `None`。
        error_info: Option<Box<ErrorInfo>>,
    },
    /// 查询返回了未能归入更细类别的失败结果对象。
    #[error("Kiana turn failed ({:?}): {detail}", result.subtype)]
    TurnFailed {
        /// 失败结果的说明文字。
        detail: String,
        /// 未能归入更细类别的原始结果对象，含 subtype 等字段。
        result: Box<ResultObject>,
    },
    /// 客户端与 Kiana 子进程的协议版本协商不兼容。
    #[error("Unsupported Kiana protocol version: {detail}")]
    UnsupportedProtocol {
        /// 版本协商不兼容的细节，说明客户端与子进程各期待什么版本。
        detail: String,
        /// 可选的结构化错误信息；协议没带时为 `None`。
        error_info: Option<Box<ErrorInfo>>,
    },
    /// 底层管道 I/O 错误。
    #[error("Kiana I/O error: {0}")]
    Io(#[from] io::Error),
    /// 协议帧解析失败或状态机顺序错误。
    #[error("Kiana protocol error: {0}")]
    Protocol(String),
    /// Kiana 进程以未分类的非零退出码或信号异常退出。
    #[error("Kiana exited with code {code:?}. Stderr: {stderr}")]
    Exit {
        /// 进程退出码；被信号终止时为 `None`。
        code: Option<i32>,
        /// 进程退出时 stderr 的尾部输出，用于判断异常退出的原因。
        stderr: String,
    },
    /// 会话已关闭。
    #[error("Kiana session is closed")]
    Closed,
    /// 操作被主动取消或收到中断信号。
    #[error("Kiana operation was cancelled")]
    Cancelled,
    /// 连接握手或查询等待超时。
    #[error("Kiana query timed out")]
    Timeout,
}

fn format_suggestion(suggestion: Option<&str>) -> String {
    match suggestion {
        Some(text) if !text.is_empty() => format!(" Suggestion: {text}"),
        _ => String::new(),
    }
}

impl From<kiana_protocol::ProtocolError> for SdkError {
    fn from(error: kiana_protocol::ProtocolError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl SdkError {
    /// 构造配置冲突错误。
    pub fn invalid_config(
        field: impl Into<String>,
        message: impl Into<String>,
        suggestion: impl Into<Option<String>>,
    ) -> Self {
        Self::InvalidConfig {
            field: field.into(),
            message: message.into(),
            suggestion: suggestion.into(),
        }
    }

    /// 按 `io::ErrorKind` 将子进程启动失败细分为 `BinaryNotFound` 或 `Spawn`。
    pub(crate) fn from_spawn(executable: PathBuf, source: io::Error) -> Self {
        if source.kind() == io::ErrorKind::NotFound {
            Self::BinaryNotFound { executable, source }
        } else {
            Self::Spawn { executable, source }
        }
    }

    /// 根据子进程退出码和标准错误诊断，映射到语义化错误变体。
    pub(crate) fn from_exit(code: Option<i32>, stderr: String) -> Self {
        if code == Some(CiExitCode::AuthError.as_i32()) || looks_like_auth_failure(&stderr) {
            let provider = detect_provider_hint(&stderr);
            let detail = format_headless_auth_detail(&stderr);
            return Self::AuthRequired {
                provider,
                detail,
                error_info: None,
            };
        }
        if code == Some(CiExitCode::PermissionDenied.as_i32()) {
            return Self::PermissionDenied {
                detail: non_empty_or(
                    &stderr,
                    "Permission or sandbox policy blocked the operation",
                ),
                denials: Vec::new(),
                error_info: None,
            };
        }
        if code == Some(CiExitCode::BudgetOrTimeoutExceeded.as_i32()) {
            return Self::BudgetExceeded {
                detail: non_empty_or(&stderr, "Budget, turn, or time limit exceeded"),
                budget: None,
                stop_reason: None,
                error_info: None,
            };
        }
        if code == Some(CiExitCode::Interrupted.as_i32()) {
            return Self::Cancelled;
        }
        if code == Some(CiExitCode::UsageOrConfigError.as_i32()) {
            return Self::InvalidConfig {
                field: "cli".into(),
                message: non_empty_or(&stderr, "Kiana rejected CLI arguments or configuration"),
                suggestion: None,
            };
        }
        Self::Exit { code, stderr }
    }

    /// 将协议层的结构化 [`ErrorInfo`] 转换为语义化 `SdkError`。
    pub fn from_error_info(info: ErrorInfo) -> Self {
        match info.code {
            ProtocolErrorCode::AuthenticationFailed => Self::AuthRequired {
                provider: detect_provider_hint(&info.message),
                detail: format_headless_auth_detail(&info.message),
                error_info: Some(Box::new(info)),
            },
            ProtocolErrorCode::PermissionDenied => Self::PermissionDenied {
                detail: info.message.clone(),
                denials: Vec::new(),
                error_info: Some(Box::new(info)),
            },
            ProtocolErrorCode::BillingExhausted
            | ProtocolErrorCode::RateLimited
            | ProtocolErrorCode::ContextLimitExceeded => Self::BudgetExceeded {
                detail: info.message.clone(),
                budget: None,
                stop_reason: None,
                error_info: Some(Box::new(info)),
            },
            ProtocolErrorCode::Timeout => Self::Timeout,
            ProtocolErrorCode::Cancelled => Self::Cancelled,
            ProtocolErrorCode::UnsupportedVersion => Self::UnsupportedProtocol {
                detail: info.message.clone(),
                error_info: Some(Box::new(info)),
            },
            ProtocolErrorCode::InvalidRequest | ProtocolErrorCode::LineTooLong => {
                Self::Protocol(info.message)
            }
            ProtocolErrorCode::Overloaded
            | ProtocolErrorCode::Disconnected
            | ProtocolErrorCode::InternalError => Self::Protocol(info.message),
        }
    }

    /// 将失败的 [`ResultObject`] 分类为语义化 `SdkError`。
    pub fn from_result(result: ResultObject) -> Self {
        let error_info = result.error_code.map(|code| {
            let retryable = matches!(
                code,
                ProtocolErrorCode::RateLimited
                    | ProtocolErrorCode::Overloaded
                    | ProtocolErrorCode::Timeout
                    | ProtocolErrorCode::Disconnected
            );
            ErrorInfo::new(code, result.result.clone(), retryable)
        });
        let exit_code = result.ci_exit_code();
        let detail = if result.result.trim().is_empty() {
            format!("turn finished with subtype {:?}", result.subtype)
        } else {
            result.result.clone()
        };

        if result.error_code == Some(ProtocolErrorCode::AuthenticationFailed)
            || result.error_category == Some(ResultErrorCategory::AuthError)
            || exit_code == Some(CiExitCode::AuthError)
            || looks_like_auth_failure(&result.result)
        {
            return Self::AuthRequired {
                provider: detect_provider_hint(&detail),
                detail: format_headless_auth_detail(&detail),
                error_info: error_info.map(Box::new),
            };
        }

        if result.error_code == Some(ProtocolErrorCode::PermissionDenied)
            || result.error_category == Some(ResultErrorCategory::PermissionDenied)
            || exit_code == Some(CiExitCode::PermissionDenied)
            || !result.permission_denials.is_empty()
        {
            let detail = if !result.permission_denials.is_empty() && result.result.trim().is_empty()
            {
                result
                    .permission_denials
                    .iter()
                    .map(|denial| format!("{}: {}", denial.tool_name, denial.reason))
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                detail
            };
            return Self::PermissionDenied {
                detail,
                denials: result.permission_denials,
                error_info: error_info.map(Box::new),
            };
        }

        if matches!(
            result.error_code,
            Some(
                ProtocolErrorCode::BillingExhausted
                    | ProtocolErrorCode::RateLimited
                    | ProtocolErrorCode::ContextLimitExceeded
                    | ProtocolErrorCode::Timeout
            )
        ) || result.error_category == Some(ResultErrorCategory::BudgetOrTimeoutExceeded)
            || exit_code == Some(CiExitCode::BudgetOrTimeoutExceeded)
            || result.subtype == ResultSubtype::ErrorBudget
            || result.budget.is_some()
            || matches!(
                result.stop_reason,
                Some(
                    ProtocolStopReason::TurnCapped
                        | ProtocolStopReason::TokenCapped
                        | ProtocolStopReason::CostCapped
                        | ProtocolStopReason::TimeCapped
                )
            )
        {
            return Self::BudgetExceeded {
                detail,
                budget: result.budget,
                stop_reason: result.stop_reason,
                error_info: error_info.map(Box::new),
            };
        }

        if result.error_code == Some(ProtocolErrorCode::Cancelled)
            || result.error_category == Some(ResultErrorCategory::Interrupted)
            || exit_code == Some(CiExitCode::Interrupted)
            || result.stop_reason == Some(ProtocolStopReason::Aborted)
        {
            return Self::Cancelled;
        }

        if result.error_code == Some(ProtocolErrorCode::UnsupportedVersion) {
            return Self::UnsupportedProtocol {
                detail,
                error_info: error_info.map(Box::new),
            };
        }

        if result.error_category == Some(ResultErrorCategory::UsageOrConfigError)
            || exit_code == Some(CiExitCode::UsageOrConfigError)
        {
            return Self::InvalidConfig {
                field: "request".into(),
                message: detail,
                suggestion: None,
            };
        }

        Self::TurnFailed {
            detail,
            result: Box::new(result),
        }
    }

    /// 映射到无头 CI 契约的标准退出码（`0/2/3/4/5/130`）。
    pub fn ci_exit_code(&self) -> Option<CiExitCode> {
        match self {
            Self::BinaryNotFound { .. }
            | Self::Spawn { .. }
            | Self::InvalidConfig { .. }
            | Self::UnsupportedProtocol { .. }
            | Self::Protocol(_) => Some(CiExitCode::UsageOrConfigError),
            Self::AuthRequired { .. } => Some(CiExitCode::AuthError),
            Self::PermissionDenied { .. } => Some(CiExitCode::PermissionDenied),
            Self::BudgetExceeded { .. } | Self::Timeout => {
                Some(CiExitCode::BudgetOrTimeoutExceeded)
            }
            Self::Cancelled => Some(CiExitCode::Interrupted),
            Self::TurnFailed { result, .. } => result.ci_exit_code(),
            Self::Exit {
                code: Some(code), ..
            } => u8::try_from(*code)
                .ok()
                .and_then(|value| CiExitCode::try_from(value).ok()),
            Self::Exit { code: None, .. } | Self::Io(_) | Self::Closed => None,
        }
    }

    /// 返回关联的结构化协议错误详情（如有）。
    pub fn error_info(&self) -> Option<&ErrorInfo> {
        match self {
            Self::AuthRequired { error_info, .. }
            | Self::PermissionDenied { error_info, .. }
            | Self::BudgetExceeded { error_info, .. }
            | Self::UnsupportedProtocol { error_info, .. } => error_info.as_deref(),
            _ => None,
        }
    }

    /// 当前错误是否标记为可重试。
    pub fn is_retryable(&self) -> bool {
        self.error_info().is_some_and(|info| info.retryable)
    }

    /// 协议给出的建议退避毫秒数（如有）。
    pub fn retry_after_ms(&self) -> Option<u64> {
        self.error_info().and_then(|info| info.retry_after_ms)
    }

    /// 若错误直接包含子进程 `stderr`，则返回其文本。
    pub fn stderr(&self) -> Option<&str> {
        match self {
            Self::Exit { stderr, .. } => Some(stderr),
            _ => None,
        }
    }

    /// 同一个终止错误可能同时交付给查询和多个控制请求。
    pub(crate) fn duplicate(&self) -> Self {
        fn duplicate_io(error: &io::Error) -> io::Error {
            error.raw_os_error().map_or_else(
                || io::Error::new(error.kind(), error.to_string()),
                io::Error::from_raw_os_error,
            )
        }

        match self {
            Self::BinaryNotFound { executable, source } => Self::BinaryNotFound {
                executable: executable.clone(),
                source: duplicate_io(source),
            },
            Self::Spawn { executable, source } => Self::Spawn {
                executable: executable.clone(),
                source: duplicate_io(source),
            },
            Self::InvalidConfig {
                field,
                message,
                suggestion,
            } => Self::InvalidConfig {
                field: field.clone(),
                message: message.clone(),
                suggestion: suggestion.clone(),
            },
            Self::AuthRequired {
                provider,
                detail,
                error_info,
            } => Self::AuthRequired {
                provider: provider.clone(),
                detail: detail.clone(),
                error_info: error_info.clone(),
            },
            Self::PermissionDenied {
                detail,
                denials,
                error_info,
            } => Self::PermissionDenied {
                detail: detail.clone(),
                denials: denials.clone(),
                error_info: error_info.clone(),
            },
            Self::BudgetExceeded {
                detail,
                budget,
                stop_reason,
                error_info,
            } => Self::BudgetExceeded {
                detail: detail.clone(),
                budget: budget.clone(),
                stop_reason: *stop_reason,
                error_info: error_info.clone(),
            },
            Self::TurnFailed { detail, result } => Self::TurnFailed {
                detail: detail.clone(),
                result: result.clone(),
            },
            Self::UnsupportedProtocol { detail, error_info } => Self::UnsupportedProtocol {
                detail: detail.clone(),
                error_info: error_info.clone(),
            },
            Self::Io(error) => Self::Io(duplicate_io(error)),
            Self::Protocol(error) => Self::Protocol(error.clone()),
            Self::Exit { code, stderr } => Self::Exit {
                code: *code,
                stderr: stderr.clone(),
            },
            Self::Closed => Self::Closed,
            Self::Cancelled => Self::Cancelled,
            Self::Timeout => Self::Timeout,
        }
    }
}

fn non_empty_or(text: &str, fallback: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed.into()
    }
}

fn looks_like_auth_failure(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("no models available")
        || lower.contains("authentication failed")
        || lower.contains("invalid api key")
        || lower.contains("missing api key")
        || lower.contains("api key is required")
        || lower.contains("unauthorized")
}

fn detect_provider_hint(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for provider in ["anthropic", "openai", "google", "gemini", "openrouter"] {
        if lower.contains(provider) {
            return Some(provider.into());
        }
    }
    None
}

fn format_headless_auth_detail(raw: &str) -> String {
    let base = non_empty_or(raw, "Missing or invalid provider credentials");
    if base.contains("/login") {
        format!(
            "{base} (Headless fix: set ANTHROPIC_API_KEY / OPENAI_API_KEY / GEMINI_API_KEY, \
             or pass credentials via KianaOptions::new().env(...).)"
        )
    } else {
        base
    }
}
