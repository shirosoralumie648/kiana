//! Thread-safe LSP client for language servers that communicate over stdio.
//!
//! The manager selects a configured server for a file, starts it on demand, and
//! shares the resulting client across requests. The client tracks document
//! versions and correlates JSON-RPC replies while collecting diagnostics and
//! work progress. Callers can normalize responses and preview workspace edits
//! before applying them. Startup errors and unexpected process exits include
//! diagnostics where available.

pub mod client;
pub mod config;
mod discovery;
mod error;
pub mod jsonrpc;
pub mod manager;
pub mod normalize;
pub mod workspace_edit;

pub use client::{
    DEFAULT_OPEN_DOCUMENT_LIMIT, Diagnostic, DiagnosticCode, DiagnosticCodeDescription,
    DiagnosticRelatedInformation, DiagnosticReport, DiagnosticSeverity, FileChangeKind, LspClient,
    LspNotification, PrepareRenameResult, ProgressToken, WorkDoneProgress,
};
pub use config::{DiscoveryPolicy, LspConfig, LspConfigError, LspServerConfig};
pub use error::{LspError, ProcessDiagnostics};
pub use manager::{
    LspServerManager, ServerId, ServerLifecyclePolicy, ServerResult, ServerState, ServerStatus,
};
pub use normalize::{LspOperation, LspResponse, resolve_symbol_position};
pub use workspace_edit::{WorkspaceEditError, WorkspaceEditPlan, WorkspaceFileEdit};

fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
