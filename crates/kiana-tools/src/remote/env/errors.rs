use std::sync::Arc;

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// `FileKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    /// 普通文件。
    File,
    /// 目录。
    Directory,
    /// 符号链接（不会被跟随）。
    Symlink,
}

/// `FileErrorCode`。
///
/// serde 表示是 snake_case 字符串（如 `not_found`）；`testing/env_conformance.rs` 的期望 JSON
/// 也使用这些名字，改变枚举变体名会改变对外表现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileErrorCode {
    /// 上下文已取消。
    Aborted,
    /// 不存在。
    NotFound,
    /// 权限不足。
    PermissionDenied,
    /// 路径的上级不是目录。
    NotDirectory,
    /// 期望文件却是目录。
    IsDirectory,
    /// 参数或目标不合法。
    Invalid,
    /// 环境不支持该操作。
    NotSupported,
    /// 其他失败。
    Unknown,
}

/// `FileError`：文件系统操作的预期失败。
///
/// `Display` 只输出 `message`。`cause` 是共享指针（`Arc`），克隆错误不会深拷贝底层错误。
/// `PartialEq` 比较 `code`、`message`、`path` 以及 `cause` 的 `Display` 文本，而不是 `cause`
/// 的身份——两个底层错误不同但文本相同的 `FileError` 会判为相等（见下方的 `impl`）。
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct FileError {
    /// 机器可读的错误码。
    pub code: FileErrorCode,
    /// 人类可读的消息。
    pub message: String,
    /// 相关路径（如果有）。
    pub path: Option<String>,
    /// 底层原因（如果有）。
    pub cause: Option<Arc<dyn std::error::Error + Send + Sync>>,
}

impl PartialEq for FileError {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.message == other.message
            && self.path == other.path
            && self.cause.as_ref().map(|cause| cause.to_string())
                == other.cause.as_ref().map(|cause| cause.to_string())
    }
}

impl FileError {
    /// `new FileError(code, message)`。
    pub fn new(code: FileErrorCode, message: impl Into<String>) -> Self {
        FileError {
            code,
            message: message.into(),
            path: None,
            cause: None,
        }
    }

    /// 带路径。
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// 带底层原因。
    pub fn with_cause(mut self, cause: Arc<dyn std::error::Error + Send + Sync>) -> Self {
        self.cause = Some(cause);
        self
    }
}

/// `ExecutionErrorCode`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionErrorCode {
    /// 上下文已取消。
    Aborted,
    /// 超时。
    Timeout,
    /// 环境没有 shell。
    ShellUnavailable,
    /// 启动进程失败。
    SpawnError,
    /// 回调抛错。
    CallbackError,
    /// 其他失败。
    Unknown,
}

/// `ExecutionError`。
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct ExecutionError {
    /// 机器可读的错误码。
    pub code: ExecutionErrorCode,
    /// 人类可读的消息。
    pub message: String,
    /// 超时或被取消时，输出越过 spill 阈值后写入的临时文件。
    pub spill_path: Option<String>,
    /// 底层原因（如果有）。
    pub cause: Option<Arc<dyn std::error::Error + Send + Sync>>,
}

impl ExecutionError {
    /// `new ExecutionError(code, message)`。
    pub fn new(code: ExecutionErrorCode, message: impl Into<String>) -> Self {
        ExecutionError {
            code,
            message: message.into(),
            spill_path: None,
            cause: None,
        }
    }

    /// 带 spill 文件。
    pub fn with_spill_path(mut self, spill_path: impl Into<String>) -> Self {
        self.spill_path = Some(spill_path.into());
        self
    }

    /// 带底层原因。
    pub fn with_cause(mut self, cause: Arc<dyn std::error::Error + Send + Sync>) -> Self {
        self.cause = Some(cause);
        self
    }
}
