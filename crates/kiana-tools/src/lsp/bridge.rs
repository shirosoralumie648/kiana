use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use kiana_lsp::client::TextDocumentChange;
use kiana_lsp::{FileChangeKind, LspNotification};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::{DiagnosticReport, LspClient, LspError, LspServerManager, Position, Range};

pub use tokio::sync::broadcast::error::RecvError as DiagnosticsRecvError;

const PUBLISH_DIAGNOSTICS: &str = "textDocument/publishDiagnostics";

/// Routes editor and tool calls through one language-server process pool.
#[derive(Clone)]
pub struct SharedLspBridge {
    manager: Arc<LspServerManager>,
    workspace_root: PathBuf,
    workspace_route: Option<PathBuf>,
    request_timeout: Option<Duration>,
}

impl SharedLspBridge {
    /// Uses an existing pool. The workspace root is also the base for relative file paths.
    pub fn new(manager: Arc<LspServerManager>, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        Self {
            manager,
            workspace_root: std::path::absolute(&workspace_root).unwrap_or(workspace_root),
            workspace_route: None,
            request_timeout: None,
        }
    }

    pub(super) fn with_tool_routing(
        mut self,
        workspace_route: Option<PathBuf>,
        request_timeout: Option<Duration>,
    ) -> Self {
        self.workspace_route = workspace_route;
        self.request_timeout = request_timeout;
        self
    }

    /// Returns the shared pool for injection into other tools and for lifecycle management.
    pub fn manager(&self) -> &Arc<LspServerManager> {
        &self.manager
    }

    /// Reaps idle language servers managed by the shared pool and returns the reaped count.
    pub async fn reap_idle_servers(&self) -> Result<usize, LspError> {
        self.manager.reap_idle_servers().await.map(|ids| ids.len())
    }

    /// Gracefully shuts down all language servers managed by the shared pool.
    pub async fn shutdown_all(&self) -> Result<(), LspError> {
        self.manager.shutdown_all().await
    }

    /// Selects the server and project root without opening or reading the file.
    pub async fn route_file(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Result<LspDocument, LspError> {
        let path = self.workspace_root.join(path);
        let client = self
            .manager
            .client_for_file_shared(&path, cancellation)
            .await?;
        let uri = client.document_uri(&path)?.into();
        Ok(LspDocument {
            client,
            path,
            uri,
            request_timeout: self.request_timeout,
        })
    }

    /// With a file hint, selects its project server. Otherwise tries the configured
    /// workspace route or probes file extensions represented in the workspace.
    pub async fn route_workspace(
        &self,
        file_hint: Option<&Path>,
        cancellation: &CancellationToken,
    ) -> Result<Arc<LspClient>, LspError> {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        if let Some(path) = file_hint.or(self.workspace_route.as_deref()) {
            return self
                .manager
                .client_for_file_shared(&self.workspace_root.join(path), cancellation)
                .await;
        }

        let mut tried = HashSet::new();
        for entry in ignore::WalkBuilder::new(&self.workspace_root)
            .build()
            .flatten()
        {
            if cancellation.is_cancelled() {
                return Err(LspError::Cancelled);
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(extension) = entry.path().extension().and_then(|value| value.to_str()) else {
                continue;
            };
            if tried.insert(extension.to_ascii_lowercase()) {
                match self
                    .manager
                    .client_for_file_shared(entry.path(), cancellation)
                    .await
                {
                    Err(LspError::NoServerForFile { .. }) => {}
                    result => return result,
                }
            }
            tokio::task::yield_now().await;
        }
        Err(LspError::NoServerForFile {
            path: self.workspace_root.clone(),
        })
    }

    /// Returns the server's original LSP result, including opaque symbol data.
    pub async fn workspace_symbols(
        &self,
        file_hint: Option<&Path>,
        query: &str,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        let client = self.route_workspace(file_hint, cancellation).await?;
        request(
            &client,
            "workspace/symbol",
            json!({"query": query}),
            self.request_timeout,
            cancellation,
        )
        .await
    }
}

/// Holds a specific server route so follow-up requests, such as completion item
/// resolution, reach the same instance. Route again after a server restart.
#[derive(Clone)]
pub struct LspDocument {
    client: Arc<LspClient>,
    path: PathBuf,
    uri: String,
    request_timeout: Option<Duration>,
}

impl LspDocument {
    pub fn uri(&self) -> &str {
        &self.uri
    }

    pub fn document_version(&self) -> Option<i32> {
        self.client
            .document_version(&self.uri.parse().expect("validated file URI"))
    }

    /// Returns whether this document currently has an unsaved in-memory editor buffer.
    pub fn has_unsaved_buffer(&self) -> bool {
        self.client
            .has_unsaved_document(&self.uri.parse().expect("validated file URI"))
    }

    /// Synchronizes the file from disk, sending didOpen on its first synchronization.
    pub async fn did_open(&self, cancellation: &CancellationToken) -> Result<(), LspError> {
        self.client.open_document(&self.path, cancellation).await?;
        Ok(())
    }

    /// Opens or updates the document with in-memory unsaved buffer text without reading disk.
    pub async fn did_open_text(
        &self,
        text: &str,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        self.client
            .open_document_text(&self.path, text, cancellation)
            .await?;
        Ok(())
    }

    /// Opens the document for an editor client, optionally tracking a shared editor reference.
    pub async fn did_open_editor(
        &self,
        text: Option<&str>,
        acquire_ref: bool,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        self.client
            .open_document_editor(&self.path, text, usize::from(acquire_ref), cancellation)
            .await?;
        Ok(())
    }

    /// Refreshes the document from disk even when its modification stamp is unchanged.
    pub async fn did_change(&self, cancellation: &CancellationToken) -> Result<(), LspError> {
        self.client
            .notify_file_change(&self.path, FileChangeKind::Changed, cancellation)
            .await?;
        Ok(())
    }

    /// Updates the tracked in-memory buffer with full editor text and notifies the server.
    pub async fn did_change_text(
        &self,
        text: &str,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        self.client
            .change_document_text(&self.path, text, cancellation)
            .await?;
        Ok(())
    }

    /// Applies full or incremental UTF-16 editor changes to the tracked in-memory buffer.
    pub async fn did_change_content(
        &self,
        changes: &[(Option<Range>, String)],
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        let edits: Vec<TextDocumentChange> = changes
            .iter()
            .map(|(range, text)| TextDocumentChange {
                range: *range,
                text: text.clone(),
            })
            .collect();
        self.client
            .change_document_content(&self.path, &edits, cancellation)
            .await?;
        Ok(())
    }

    /// Synchronizes a saved file and sends didSave according to server capabilities.
    pub async fn did_save(&self, cancellation: &CancellationToken) -> Result<(), LspError> {
        self.client.save_document(&self.path, cancellation).await
    }

    /// Synchronizes a saved file, using explicit editor text when supplied, and sends didSave.
    pub async fn did_save_text(
        &self,
        text: Option<&str>,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        self.client
            .save_document_text(&self.path, text, cancellation)
            .await
    }

    pub async fn did_close(&self, cancellation: &CancellationToken) -> Result<(), LspError> {
        self.client.close_document(&self.path, cancellation).await
    }

    /// Releases an optional editor reference and closes the document once unreferenced.
    pub async fn did_close_editor(
        &self,
        release_ref: bool,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        self.client
            .close_document_editor(&self.path, release_ref, cancellation)
            .await
    }

    /// Synchronously releases one editor reference on disconnect.
    /// Returns `true` when zero editor references remain and the document may be closed.
    pub fn release_editor_ref(&self) -> bool {
        self.client
            .release_editor_ref(&self.uri.parse().expect("validated file URI"))
    }

    /// Subscribes to this URI's push diagnostics. Subscribe before didOpen to see
    /// immediate reports. Use current_diagnostics to recover after lagging.
    pub fn subscribe_diagnostics(&self) -> DiagnosticsSubscription {
        DiagnosticsSubscription {
            client: Arc::downgrade(&self.client),
            uri: self.uri.clone(),
            receiver: self.client.subscribe_notifications(),
        }
    }

    /// Returns the current cached diagnostics for this URI.
    pub fn current_diagnostics(&self) -> Vec<Value> {
        self.client
            .diagnostics(&self.uri.parse().expect("validated file URI"))
    }

    /// Waits for a report at the current document revision to settle.
    pub async fn wait_for_diagnostics_stable(
        &self,
        quiet_window: Duration,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticReport, LspError> {
        self.client
            .wait_for_diagnostics_stable(
                &self.uri.parse().expect("validated file URI"),
                quiet_window,
                timeout,
                cancellation,
            )
            .await
    }

    /// Uses zero-based UTF-16 positions and returns the raw LSP completion result.
    pub async fn completion(
        &self,
        position: Position,
        context: Option<Value>,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        let mut params = json!({"position": position});
        if let Some(context) = context {
            params["context"] = context;
        }
        self.document_request("textDocument/completion", params, cancellation)
            .await
    }

    pub async fn resolve_completion_item(
        &self,
        item: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.request("completionItem/resolve", item, cancellation)
            .await
    }

    pub async fn hover(
        &self,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.position_request("textDocument/hover", position, cancellation)
            .await
    }

    pub async fn definition(
        &self,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.position_request("textDocument/definition", position, cancellation)
            .await
    }

    pub async fn type_definition(
        &self,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.position_request("textDocument/typeDefinition", position, cancellation)
            .await
    }

    pub async fn implementation(
        &self,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.position_request("textDocument/implementation", position, cancellation)
            .await
    }

    pub async fn references(
        &self,
        position: Position,
        include_declaration: bool,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.document_request(
            "textDocument/references",
            json!({"position": position, "context": {"includeDeclaration": include_declaration}}),
            cancellation,
        )
        .await
    }

    pub async fn document_symbols(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.document_request("textDocument/documentSymbol", json!({}), cancellation)
            .await
    }

    pub async fn prepare_rename(
        &self,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.position_request("textDocument/prepareRename", position, cancellation)
            .await
    }

    /// Returns the server's WorkspaceEdit JSON or null.
    pub async fn rename(
        &self,
        position: Position,
        new_name: &str,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.document_request(
            "textDocument/rename",
            json!({"position": position, "newName": new_name}),
            cancellation,
        )
        .await
    }

    pub async fn code_actions(
        &self,
        range: Range,
        context: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.document_request(
            "textDocument/codeAction",
            json!({"range": range, "context": context}),
            cancellation,
        )
        .await
    }

    async fn position_request(
        &self,
        method: &str,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.document_request(method, json!({"position": position}), cancellation)
            .await
    }

    async fn document_request(
        &self,
        method: &str,
        mut params: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        if self.document_version().is_none() {
            self.did_open(cancellation).await?;
        }
        params["textDocument"] = json!({"uri": self.uri()});
        self.request(method, params, cancellation).await
    }

    pub(super) async fn request(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        request(
            &self.client,
            method,
            params,
            self.request_timeout,
            cancellation,
        )
        .await
    }
}

async fn request(
    client: &LspClient,
    method: &str,
    params: Value,
    timeout: Option<Duration>,
    cancellation: &CancellationToken,
) -> Result<Value, LspError> {
    let request = client.request(method, params, cancellation);
    match timeout {
        Some(timeout) => {
            tokio::time::timeout(timeout, request)
                .await
                .map_err(|_| LspError::Timeout {
                    method: method.to_owned(),
                    timeout,
                })?
        }
        None => request.await,
    }
}

/// The params of an LSP textDocument/publishDiagnostics notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublishDiagnostics {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    pub diagnostics: Vec<Value>,
}

pub struct DiagnosticsSubscription {
    client: Weak<LspClient>,
    uri: String,
    receiver: broadcast::Receiver<LspNotification>,
}

impl DiagnosticsSubscription {
    /// Receives the next push report for the routed URI, skipping outdated versioned reports.
    pub async fn recv(&mut self) -> Result<PublishDiagnostics, DiagnosticsRecvError> {
        let uri = self.uri.parse().expect("validated file URI");
        loop {
            let notification = self.receiver.recv().await?;
            if notification.method != PUBLISH_DIAGNOSTICS
                || notification.params["uri"].as_str() != Some(&self.uri)
            {
                continue;
            }
            let Ok(report) = serde_json::from_value::<PublishDiagnostics>(notification.params)
            else {
                continue;
            };
            let client = self.client.upgrade().ok_or(DiagnosticsRecvError::Closed)?;
            let current = client.document_version(&uri);
            if current
                .zip(report.version)
                .is_none_or(|(current, reported)| current == reported)
            {
                return Ok(report);
            }
        }
    }
}
