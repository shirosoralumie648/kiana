/// 远端主机的 key 不在 `known_hosts_file` 里；`scan_host_key` 展示它，由所有者决定是否接受。
///
/// TS: packages/env/src/ssh.ts#HostKeyUnknownError
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyUnknownError {
    /// `error.message`。
    pub message: String,
}

impl std::fmt::Display for HostKeyUnknownError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for HostKeyUnknownError {}

/// 远端主机的 key 与 `known_hosts_file` 里的不同；永远不会被自动接受。
///
/// TS: packages/env/src/ssh.ts#HostKeyChangedError
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyChangedError {
    /// `error.message`。
    pub message: String,
}

impl std::fmt::Display for HostKeyChangedError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for HostKeyChangedError {}

/// 因其它原因失败的 `ssh` 调用，带退出码与诊断输出。
///
/// TS: packages/env/src/ssh.ts#SshError
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshError {
    /// `error.message`。
    pub message: String,
    /// 退出码（被信号杀死或超时为 `None`，对应 TS 的 `null`）。
    pub exit_code: Option<i32>,
    /// A recognized SSH diagnostic, with raw subprocess text omitted.
    pub stderr: String,
}

impl std::fmt::Display for SshError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SshError {}

/// `run_ssh` 与部署流程的失败：TS 的三种错误类，外加普通 `Error`（字段校验等）。
///
/// [`std::fmt::Display`] and [`SshFailure::message`] return the user-facing diagnostic.
///
/// TS: packages/env/src/ssh.ts#SshError
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshFailure {
    /// `SshError`。
    Ssh(SshError),
    /// `HostKeyUnknownError`。
    HostKeyUnknown(HostKeyUnknownError),
    /// `HostKeyChangedError`。
    HostKeyChanged(HostKeyChangedError),
    /// 普通 `Error`（`message`）。
    Other(String),
    /// A caller cancelled an SSH operation through its cancellation token.
    Cancelled { message: String },
}

impl SshFailure {
    /// `error.message`。
    pub fn message(&self) -> &str {
        match self {
            SshFailure::Ssh(error) => &error.message,
            SshFailure::HostKeyUnknown(error) => &error.message,
            SshFailure::HostKeyChanged(error) => &error.message,
            SshFailure::Other(message) | SshFailure::Cancelled { message } => message,
        }
    }
}

impl std::fmt::Display for SshFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for SshFailure {}

impl From<SshError> for SshFailure {
    fn from(error: SshError) -> Self {
        SshFailure::Ssh(error)
    }
}

impl From<HostKeyUnknownError> for SshFailure {
    fn from(error: HostKeyUnknownError) -> Self {
        SshFailure::HostKeyUnknown(error)
    }
}

impl From<HostKeyChangedError> for SshFailure {
    fn from(error: HostKeyChangedError) -> Self {
        SshFailure::HostKeyChanged(error)
    }
}

/// Node 的 `fs` 错误消息：`<CODE>: <描述>, <syscall> '<path>'`。
///
/// TS 的 `fs/promises` 拒绝值是 Node 的 `ErrnoException`，`error.message` 形如
/// `EACCES: permission denied, open '/x'`；调用方（`sshConnection` 的 command 函数）把它原样
/// 放进 `RemoteError.message`，所以消息是当前稳定契约，改动需同步测试；不能用 Rust `io::Error` 的 `Display`（格式不同）。
pub(super) fn node_fs_error(error: &std::io::Error, syscall: &str, path: &str) -> SshFailure {
    SshFailure::Other(format!("{}{syscall} '{path}'", fs_error_prefix(error)))
}

/// 两个路径的 fs 错误：`<CODE>: <描述>, rename '<from>' -> '<to>'`。
pub(super) fn node_fs_error_pair(
    error: &std::io::Error,
    syscall: &str,
    from: &str,
    to: &str,
) -> SshFailure {
    SshFailure::Other(format!(
        "{}{syscall} '{from}' -> '{to}'",
        fs_error_prefix(error)
    ))
}

/// `<CODE>: <描述>, ` 前缀；不是 OS 错误时沿用 `io::Error` 的 `Display`。
fn fs_error_prefix(error: &std::io::Error) -> String {
    match crate::remote::uv_error_text(error) {
        Some(text) => format!("{text}, "),
        None => format!("{error}, "),
    }
}

/// `readFile(path)` 的错误：打开失败是 `open`；读到目录时 Node 报 `read`（`ReadFile` 先
/// `open` 再 `read`，EISDIR 来自后者）。
pub(super) fn node_read_file_error(error: &std::io::Error, path: &str) -> SshFailure {
    #[cfg(unix)]
    let syscall = if error.raw_os_error() == Some(libc::EISDIR) {
        "read"
    } else {
        "open"
    };
    #[cfg(not(unix))]
    let syscall = "open";
    node_fs_error(error, syscall, path)
}
