//! LocalSet-based LSP client for language servers that communicate over stdio.

pub mod client;
pub mod config;
pub mod jsonrpc;
pub mod manager;
pub mod normalize;

use std::path::PathBuf;
use std::process::ExitStatus;

use serde_json::Value;

pub use client::{LspClient, LspNotification};
pub use config::{LspConfig, LspConfigError, LspServerConfig};
pub use manager::{LspServerManager, ServerState, ServerStatus};
pub use normalize::{LspOperation, LspResponse};

#[derive(Debug, Clone, thiserror::Error)]
pub enum LspError {
    #[error("LSP request cancelled")]
    Cancelled,
    #[error("LSP {method} timed out after {timeout:?}")]
    Timeout {
        method: String,
        timeout: std::time::Duration,
    },
    #[error("LSP server executable not found: {command}")]
    ServerNotFound { command: String },
    #[error("no LSP server configured for {}", .path.display())]
    NoServerForFile { path: PathBuf },
    #[error("LSP server process exited: {command}")]
    ProcessExited {
        command: String,
        status: Option<ExitStatus>,
    },
    #[error("LSP server {command} failed after its restart")]
    ServerFailed { command: String },
    #[error("LSP I/O error during {operation}: {message}")]
    Io {
        operation: &'static str,
        message: String,
    },
    #[error("cannot represent {} as a file URI", .path.display())]
    InvalidFilePath { path: PathBuf },
    #[error("LSP framing error: {0}")]
    Protocol(String),
    #[error("LSP server error {code}: {message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("invalid LSP {method} response: {message}")]
    InvalidResponse {
        method: &'static str,
        message: String,
    },
}

impl LspError {
    fn io(operation: &'static str, error: std::io::Error) -> Self {
        Self::Io {
            operation,
            message: error.to_string(),
        }
    }

    fn timeout(method: &str, timeout: std::time::Duration) -> Self {
        Self::Timeout {
            method: method.to_owned(),
            timeout,
        }
    }
}
