//! Language-server startup, exit, timeout, and request errors with subprocess diagnostics.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use serde_json::Value;

use crate::{discovery, normalize::operation_name};

/// Observed exit status and bounded stderr for a language-server process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessDiagnostics {
    /// 进程退出时的状态；没有拿到状态时为 `None`。
    pub exit_status: Option<ExitStatus>,
    /// 进程 stderr 的尾部片段（有长度上限）。
    pub stderr_tail: String,
}

/// A language-server process, transport, or request failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LspError {
    /// 请求被取消。
    #[error("LSP request cancelled")]
    Cancelled,
    /// LSP 请求在时限内没有返回。
    #[error("{}", timeout_message(.method, *.timeout))]
    Timeout {
        /// 超时的 LSP 请求方法名，如 `textDocument/hover`。
        method: String,
        /// 本次请求允许等待的时长。
        timeout: Duration,
    },
    /// 找不到配置的语言服务器可执行文件。
    #[error("Language server executable {command:?} was not found. {}", check_installation(.command))]
    ServerNotFound {
        /// 找不到的语言服务器命令名。
        command: String,
    },
    /// 没有已启用的语言服务器支持这个文件。
    #[error("{}", no_server_message(.path))]
    NoServerForFile {
        /// 没有任何已启用服务器支持的文件路径。
        path: PathBuf,
    },
    /// 这个语言服务器在配置里被禁用了。
    #[error("Language server {command:?} is disabled. Enable it in tools.lsp.servers to use it.")]
    ServerDisabled {
        /// 被配置禁用的语言服务器命令名。
        command: String,
    },
    /// 语言服务器进程意外退出。
    #[error("Language server {command:?} exited unexpectedly ({}). {}{}", exit_description(*.status), check_installation(.command), Stderr(.stderr_tail))]
    ProcessExited {
        /// 意外退出的语言服务器命令名。
        command: String,
        /// 进程退出状态；被信号终止等拿不到状态时为 `None`。
        status: Option<ExitStatus>,
        /// 进程 stderr 的尾部片段，用于定位退出原因。
        stderr_tail: String,
    },
    /// 语言服务器启动失败。
    #[error("Language server {command:?} could not start. {source}{}{diagnostics}", startup_help(.command, .source))]
    StartupFailed {
        /// 启动失败的语言服务器命令名。
        command: String,
        /// 导致启动失败的底层错误。
        source: Box<LspError>,
        /// 启动过程中采集到的退出状态和 stderr 尾部。
        diagnostics: ProcessDiagnostics,
    },
    /// 语言服务器对请求没有在时限内响应。
    #[error("Language server {command:?} did not respond. {}{diagnostics}", timeout_message(.method, *.timeout))]
    RequestTimedOut {
        /// 无响应的语言服务器命令名。
        command: String,
        /// 没有在时限内返回的 LSP 请求方法名。
        method: String,
        /// 等待的时限。
        timeout: Duration,
        /// 超时前后采集到的进程诊断信息。
        diagnostics: ProcessDiagnostics,
    },
    /// 多次重启后语言服务器仍不可用。
    #[error("Language server {command:?} is unavailable. {} Last failure: {last_error}", restart_outcome(*.attempts))]
    ServerFailed {
        /// 多次重启后仍不可用的语言服务器命令名。
        command: String,
        /// 已经尝试过的重启次数。
        attempts: u8,
        /// 最后一次失败的原因。
        last_error: Box<LspError>,
    },
    /// 读写配置或文件时的 I/O 失败。
    #[error("Could not {operation}: {message}")]
    Io {
        /// 失败的操作名（如读取配置），用于拼错误消息。
        operation: &'static str,
        /// 底层 I/O 错误的文字描述。
        message: String,
    },
    /// 这个路径无法表示为 file URI。
    #[error("cannot represent {} as a file URI", .path.display())]
    InvalidFilePath {
        /// 无法转成 file URI 的文件路径（例如不是绝对路径或含非法字符）。
        path: PathBuf,
    },
    /// 语言服务器发来的消息不符合协议。
    #[error("The language server sent an invalid message: {0}")]
    Protocol(String),
    /// 语言服务器拒绝了这次请求。
    #[error("The language server rejected the request: {message} (code {code}).")]
    Rpc {
        /// JSON-RPC 错误码，由服务器返回。
        code: i64,
        /// 服务器给的错误消息。
        message: String,
        /// 可选的附加错误数据；服务器没带时为 `None`。
        data: Option<Value>,
    },
    /// 语言服务器对某个请求返回了无效响应。
    #[error("The language server sent an invalid response while trying to {}: {message}.", operation_name(.method))]
    InvalidResponse {
        /// 发出去并收到无效响应的 LSP 方法名。
        method: &'static str,
        /// 响应为什么不合法的说明。
        message: String,
    },
}

impl LspError {
    pub(crate) fn io(operation: &'static str, error: std::io::Error) -> Self {
        Self::Io {
            operation,
            message: error.to_string(),
        }
    }

    pub(crate) fn timeout(method: &str, timeout: Duration) -> Self {
        Self::Timeout {
            method: method.to_owned(),
            timeout,
        }
    }

    /// Process information available when the language server failed or timed out.
    pub fn process_diagnostics(&self) -> Option<ProcessDiagnostics> {
        match self {
            Self::ProcessExited {
                status,
                stderr_tail,
                ..
            } => Some(ProcessDiagnostics {
                exit_status: *status,
                stderr_tail: stderr_tail.clone(),
            }),
            Self::StartupFailed { diagnostics, .. } | Self::RequestTimedOut { diagnostics, .. } => {
                Some(diagnostics.clone())
            }
            Self::ServerFailed { last_error, .. } => last_error.process_diagnostics(),
            _ => None,
        }
    }

    pub(crate) fn should_retry_startup(&self) -> bool {
        match self {
            Self::ProcessExited { .. } | Self::Timeout { .. } => true,
            Self::StartupFailed { source, .. } => source.should_retry_startup(),
            _ => false,
        }
    }
}

impl fmt::Display for ProcessDiagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(status) = self.exit_status {
            write!(f, " Process outcome: {}.", exit_description(Some(status)))?;
        }
        Stderr(&self.stderr_tail).fmt(f)
    }
}

struct Stderr<'a>(&'a str);

impl fmt::Display for Stderr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.0.trim();
        if !text.is_empty() {
            write!(f, "\nRecent server stderr:\n{text}")?;
        }
        Ok(())
    }
}

fn exit_description(status: Option<ExitStatus>) -> String {
    let Some(status) = status else {
        return "exit status unavailable".to_owned();
    };
    if let Some(code) = status.code() {
        return format!("exit code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    status.to_string()
}

fn timeout_message(method: &str, timeout: Duration) -> String {
    let millis = timeout.as_millis();
    match method {
        "initialize" => format!(
            "Startup did not finish within {millis} ms. For a large workspace, increase startupTimeout in tools.lsp.servers and try again."
        ),
        "shutdown" => format!(
            "Shutdown did not finish within {millis} ms. If the server takes longer to save its state, increase shutdownTimeout in tools.lsp.servers."
        ),
        _ => format!(
            "The request to {} timed out after {millis} ms. Try again once indexing finishes or increase requestTimeout in tools.lsp.servers.",
            operation_name(method)
        ),
    }
}

fn no_server_message(path: &Path) -> String {
    let path_message = format!("No language server is available for {}.", path.display());
    match discovery::install_for_path(path) {
        Some((name, install)) => format!(
            "{path_message} Make sure {name} is enabled and installed. Install it with `{install}` or configure another server under tools.lsp.servers."
        ),
        None => format!(
            "{path_message} No built-in server matches this file type. Add a custom server and its fileExtensions under tools.lsp.servers."
        ),
    }
}

fn check_installation(command: &str) -> String {
    match discovery::install_for_command(command) {
        Some(install) => {
            format!("Check the installation and PATH. If the server is missing, run `{install}`.")
        }
        None => "Check the executable path and arguments under tools.lsp.servers, then try again."
            .to_owned(),
    }
}

fn startup_help(command: &str, source: &LspError) -> String {
    if matches!(source, LspError::Timeout { .. }) {
        String::new()
    } else {
        format!(" {}", check_installation(command))
    }
}

fn restart_outcome(attempts: u8) -> String {
    match attempts {
        0 => "No automatic restart was attempted.".to_owned(),
        1 => "One automatic restart was attempted.".to_owned(),
        _ => format!("{attempts} automatic restarts were attempted."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_languages_and_executables_offer_install_commands() {
        for (file, command, install) in [
            (
                "lib.RS",
                "rust-analyzer",
                "rustup component add rust-analyzer",
            ),
            (
                "widget.tsx",
                "typescript-language-server.CMD",
                "npm install -g typescript-language-server typescript",
            ),
            ("main.py", "pyright-langserver", "pip install pyright"),
            (
                "main.go",
                "gopls.exe",
                "go install golang.org/x/tools/gopls@latest",
            ),
        ] {
            let path = PathBuf::from(file);
            let unavailable = LspError::NoServerForFile { path }.to_string();
            assert!(unavailable.contains(file));
            assert!(unavailable.contains(install));
            let command = Path::new("tools").join(command).display().to_string();
            assert!(
                LspError::ServerNotFound { command }
                    .to_string()
                    .contains(install)
            );
        }
        let unknown = LspError::NoServerForFile {
            path: PathBuf::from("data.sql"),
        }
        .to_string();
        assert!(unknown.contains("No built-in server matches"));
        assert!(unknown.contains("tools.lsp.servers"));
    }

    #[test]
    fn request_timeout_uses_a_readable_operation_and_configuration_hint() {
        let error = LspError::timeout("textDocument/definition", Duration::from_secs(2));
        let message = error.to_string();
        assert!(message.contains("go to definition"));
        assert!(message.contains("2000 ms"));
        assert!(message.contains("requestTimeout"));
        assert!(!message.contains("textDocument/definition"));
    }
}
