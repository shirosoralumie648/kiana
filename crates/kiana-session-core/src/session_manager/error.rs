//! Session file, listing, and cancellation errors with compatibility formatting.

#[cfg(not(target_arch = "wasm32"))]
use kiana_ai::utils::abort::AbortScope;
#[cfg(not(target_arch = "wasm32"))]
use kiana_core::config::APP_NAME;
#[cfg(target_arch = "wasm32")]
const APP_NAME: &str = "kiana";

use super::MAX_SESSION_HEADER_SCAN_BYTES;

/// 会话数据层错误。`Display` 文本是当前稳定契约（改动需同步测试）。
///
/// 变体与 TS 抛出的 `Error` 文案一一对应（由 `Display` 输出）。注意 `Io` 同时承载真实的
/// fs 错误和“TS 会抛 TypeError、但 Rust 侧没有错误通道”时的替代错误（例如会话列表读到
/// 非字符串 `name` 时构造的 `io::Error::other(...)`），因此调用方不能只按 `ErrorKind`
/// 判断错误的真实来源。
#[derive(Debug)]
/// TS: session-manager.ts#SessionManagerError
pub enum SessionManagerError {
    /// 文件系统错误（TS 直接把 fs 的异常抛给调用方）。
    Io(std::io::Error),
    /// `Entry ${id} not found`
    EntryNotFound { id: String },
    /// `Entry ${id} is not on the active branch`
    NotOnActiveBranch { id: String },
    /// `Entry ${id} does not contribute editable model content`
    NotEditable { id: String },
    /// `Context edit replacement must be null or contain string/array content`
    InvalidContextEditReplacement,
    /// `Session id must be non-empty, ...`
    InvalidSessionId,
    /// `Session file is not a valid ${APP_NAME} session: ${path}`
    InvalidSessionFile { path: String },
    /// `Cannot fork: source session file is empty or invalid: ${path}`
    ForkEmptyOrInvalid { path: String },
    /// `Cannot fork: source session has no header: ${path}`
    ForkNoHeader { path: String },
    /// `Session header exceeds ${MAX_SESSION_HEADER_SCAN_BYTES}-byte scan limit: ${path}`
    HeaderScanLimit { path: String },
    /// 另一个持有者（进程内共享 lease 之外）正在写该会话文件。
    SessionBusy { path: String },
    /// 会话以只读跟随方式打开，拒绝写入。
    ReadOnly { path: String },
    /// 打开期间磁盘上的会话文件被替换、截断或换成了另一个会话。
    SessionFileConflict { path: String, reason: String },
    /// 打开期间会话文件被删除（不再用 `create(true)` 复活成残缺文件）。
    SessionFileMissing { path: String },
    /// 迁移覆盖原文件前无法创建备份；迁移已中止，原文件未被改写。
    SessionBackupFailed { path: String, reason: String },
    /// 无法修复会话文件（或修复后的写盘失败）。`backup_path` 是已保留的原文件备份。
    SessionRepairFailed {
        path: String,
        backup_path: Option<String>,
        reason: String,
    },
}

impl std::fmt::Display for SessionManagerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionManagerError::Io(error) => write!(f, "{error}"),
            SessionManagerError::EntryNotFound { id } => write!(f, "Entry {id} not found"),
            SessionManagerError::NotOnActiveBranch { id } => {
                write!(f, "Entry {id} is not on the active branch")
            }
            SessionManagerError::NotEditable { id } => {
                write!(f, "Entry {id} does not contribute editable model content")
            }
            SessionManagerError::InvalidContextEditReplacement => write!(
                f,
                "Context edit replacement must be null or contain string/array content"
            ),
            SessionManagerError::InvalidSessionId => write!(
                f,
                "Session id must be non-empty, contain only alphanumeric characters, '-', '_', and '.', and start and end with an alphanumeric character"
            ),
            SessionManagerError::InvalidSessionFile { path } => write!(
                f,
                "Session file is not a valid {} session: {path}",
                APP_NAME
            ),
            SessionManagerError::ForkEmptyOrInvalid { path } => {
                write!(
                    f,
                    "Cannot fork: source session file is empty or invalid: {path}"
                )
            }
            SessionManagerError::ForkNoHeader { path } => {
                write!(f, "Cannot fork: source session has no header: {path}")
            }
            SessionManagerError::HeaderScanLimit { path } => write!(
                f,
                "Session header exceeds {MAX_SESSION_HEADER_SCAN_BYTES}-byte scan limit: {path}"
            ),
            SessionManagerError::SessionBusy { path } => {
                write!(f, "Session file is busy (locked by another writer): {path}")
            }
            SessionManagerError::ReadOnly { .. } => {
                write!(f, "会话正在只读跟随，不能写入。请先接手这个会话。")
            }
            SessionManagerError::SessionFileConflict { path, reason } => {
                write!(f, "Session file changed while open ({reason}): {path}")
            }
            SessionManagerError::SessionFileMissing { path } => {
                write!(f, "Session file was removed while open: {path}")
            }
            SessionManagerError::SessionBackupFailed { path, reason } => write!(
                f,
                "Cannot back up session file before migration: {path}: {reason}"
            ),
            SessionManagerError::SessionRepairFailed {
                path,
                backup_path: Some(backup_path),
                reason,
            } => write!(
                f,
                "Cannot repair session file: {path}: {reason} (backup kept at {backup_path})"
            ),
            SessionManagerError::SessionRepairFailed {
                path,
                backup_path: None,
                reason,
            } => write!(f, "Cannot repair session file: {path}: {reason}"),
        }
    }
}

impl std::error::Error for SessionManagerError {}

impl From<std::io::Error> for SessionManagerError {
    fn from(error: std::io::Error) -> Self {
        SessionManagerError::Io(error)
    }
}

/// `io::Error` → Node/libuv 的 `(CODE, description)`。只覆盖 Node fs 异常在 CLI 里会出现的
/// errno；不认识的错误退回 Rust 的错误种类。
#[cfg(not(target_arch = "wasm32"))]
fn node_error_parts(error: &std::io::Error) -> (&'static str, &'static str) {
    #[cfg(unix)]
    if let Some(raw) = error.raw_os_error() {
        let known = match raw {
            1 => Some(("EPERM", "operation not permitted")),
            2 => Some(("ENOENT", "no such file or directory")),
            13 => Some(("EACCES", "permission denied")),
            17 => Some(("EEXIST", "file already exists")),
            20 => Some(("ENOTDIR", "not a directory")),
            21 => Some(("EISDIR", "illegal operation on a directory")),
            28 => Some(("ENOSPC", "no space left on device")),
            30 => Some(("EROFS", "read-only file system")),
            36 => Some(("ENAMETOOLONG", "name too long")),
            40 => Some(("ELOOP", "too many symbolic links encountered")),
            _ => None,
        };
        if let Some(parts) = known {
            return parts;
        }
    }
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        ErrorKind::StorageFull => ("ENOSPC", "no space left on device"),
        ErrorKind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        _ => ("UNKNOWN", "unknown error"),
    }
}

/// 把 fs 异常转成 Node 的 `error.message`
/// （`EACCES: permission denied, mkdir '<dir>'` / `ENOENT: no such file or directory, open '<file>'`）。
///
/// TS 的 `SessionManager` 直接把 fs 异常抛给 CLI，CLI 打印 `Error: <message>`；Rust 的
/// `io::Error` Display 只有 `Permission denied (os error 13)`，因此在这里补齐
/// `<code>: <description>, <syscall> '<path>'`。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn node_fs_error(
    error: std::io::Error,
    syscall: &str,
    path: &str,
) -> SessionManagerError {
    let (code, description) = node_error_parts(&error);
    SessionManagerError::Io(std::io::Error::new(
        error.kind(),
        format!("{code}: {description}, {syscall} '{path}'"),
    ))
}

impl SessionManagerError {
    /// 是否是头部扫描上限错误（`SessionManager::open` 据此回退到全量加载）。
    /// TS: session-manager.ts#isHeaderScanLimit
    pub fn is_header_scan_limit(&self) -> bool {
        matches!(self, SessionManagerError::HeaderScanLimit { .. })
    }

    /// 是否表示另一个写者占用了会话文件。
    pub fn is_session_busy(&self) -> bool {
        matches!(self, SessionManagerError::SessionBusy { .. })
    }
}

/// 会话列表取消错误（TS 的 `AbortError`）。
///
/// 由本文件的 `throw_if_aborted` 在检测到 signal 中止时构造：通常
/// `name == "AbortError"`、`message == "This operation was aborted"`；若 abort reason
/// 自带 name/message 则原样采用。`Display` 只输出 `message`（与 CLI 打印
/// `error.message` 一致）。
#[derive(Debug, Clone, PartialEq, Eq)]
/// TS: session-manager.ts#SessionListError
pub struct SessionListError {
    /// `error.name`（通常为 `"AbortError"`；abort reason 自带 name 时沿用该值）。
    pub name: String,
    /// `error.message`。
    pub message: String,
}

impl std::fmt::Display for SessionListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SessionListError {}

/// `signal.throwIfAborted()`。
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn throw_if_aborted(signal: Option<&AbortScope>) -> Result<(), SessionListError> {
    match signal {
        Some(signal) if signal.is_aborted() => {
            let reason = signal.reason();
            Err(SessionListError {
                name: reason
                    .as_ref()
                    .map(|reason| reason.name.clone())
                    .unwrap_or_else(|| "AbortError".to_string()),
                message: reason
                    .map(|reason| reason.message)
                    .unwrap_or_else(|| "This operation was aborted".to_string()),
            })
        }
        _ => Ok(()),
    }
}
