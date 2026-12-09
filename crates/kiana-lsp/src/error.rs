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
    pub exit_status: Option<ExitStatus>,
    pub stderr_tail: String,
}

/// A language-server process, transport, or request failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LspError {
    #[error("LSP request cancelled")]
    Cancelled,
    #[error("{}", timeout_message(.method, *.timeout))]
    Timeout { method: String, timeout: Duration },
    #[error("Language server executable {command:?} was not found. {}", check_installation(.command))]
    ServerNotFound { command: String },
    #[error("{}", no_server_message(.path))]
    NoServerForFile { path: PathBuf },
    #[error("Language server {command:?} is disabled. Enable it in tools.lsp.servers to use it.")]
    ServerDisabled { command: String },
    #[error("Language server {command:?} exited unexpectedly ({}). {}{}", exit_description(*.status), check_installation(.command), Stderr(.stderr_tail))]
    ProcessExited {
        command: String,
        status: Option<ExitStatus>,
        stderr_tail: String,
    },
    #[error("Language server {command:?} could not start. {source}{}{diagnostics}", startup_help(.command, .source))]
    StartupFailed {
        command: String,
        source: Box<LspError>,
        diagnostics: ProcessDiagnostics,
    },
    #[error("Language server {command:?} did not respond. {}{diagnostics}", timeout_message(.method, *.timeout))]
    RequestTimedOut {
        command: String,
        method: String,
        timeout: Duration,
        diagnostics: ProcessDiagnostics,
    },
    #[error("Language server {command:?} is unavailable. {} Last failure: {last_error}", restart_outcome(*.attempts))]
    ServerFailed {
        command: String,
        attempts: u8,
        last_error: Box<LspError>,
    },
    #[error("Could not {operation}: {message}")]
    Io {
        operation: &'static str,
        message: String,
    },
    #[error("cannot represent {} as a file URI", .path.display())]
    InvalidFilePath { path: PathBuf },
    #[error("The language server sent an invalid message: {0}")]
    Protocol(String),
    #[error("The language server rejected the request: {message} (code {code}).")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("The language server sent an invalid response while trying to {}: {message}.", operation_name(.method))]
    InvalidResponse {
        method: &'static str,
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
