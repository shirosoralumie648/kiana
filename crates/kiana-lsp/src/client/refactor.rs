//! Issues rename, navigation, and related language-server requests for source documents.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::normalize::{Location, Position, Range, decode_locations};
use crate::{FileChangeKind, LspError, WorkspaceEditError, WorkspaceEditPlan};

use super::LspClient;

/// The three result forms permitted by `textDocument/prepareRename`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PrepareRenameResult {
    /// 服务器给出可重命名的范围和占位符。
    RangeWithPlaceholder {
        /// 可重命名的范围，替换时以它为准。
        range: Range,
        /// 服务器建议在重命名输入框里预填的占位符。
        placeholder: String,
    },
    /// 服务器只给出可重命名的范围。
    Range(Range),
    /// 服务器要求使用默认的重命名行为。
    DefaultBehavior {
        /// 服务器是否只接受默认的重命名行为；`true` 时没有可选范围。
        #[serde(rename = "defaultBehavior")]
        default_behavior: bool,
    },
}

impl LspClient {
    /// Asks the server if a symbol is renameable and returns its optional rename range or placeholder.
    pub async fn prepare_rename(
        &self,
        path: &Path,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Option<PrepareRenameResult>, LspError> {
        let method = "textDocument/prepareRename";
        let uri = self.open_document(path, cancellation).await?;
        let response = self
            .request(
                method,
                json!({
                    "textDocument": {"uri": uri.as_str()}, "position": position,
                }),
                cancellation,
            )
            .await?;
        serde_json::from_value(response).map_err(|error| invalid(method, error.to_string()))
    }

    /// Requests an edit for preview or explicit application by the caller.
    pub async fn rename(
        &self,
        path: &Path,
        position: Position,
        new_name: &str,
        cancellation: &CancellationToken,
    ) -> Result<Option<Value>, LspError> {
        let method = "textDocument/rename";
        let uri = self.open_document(path, cancellation).await?;
        let response = self.request(method, json!({
            "textDocument": {"uri": uri.as_str()}, "position": position, "newName": new_name,
        }), cancellation).await?;
        match response {
            Value::Null => Ok(None),
            Value::Object(_) => Ok(Some(response)),
            _ => Err(invalid(method, "expected a workspace edit")),
        }
    }

    /// `context` is a protocol CodeActionContext, including the diagnostics relevant to the range.
    pub async fn code_actions(
        &self,
        path: &Path,
        range: Range,
        context: Value,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Value>, LspError> {
        let method = "textDocument/codeAction";
        let uri = self.open_document(path, cancellation).await?;
        let response = self
            .request(
                method,
                json!({
                    "textDocument": {"uri": uri.as_str()}, "range": range, "context": context,
                }),
                cancellation,
            )
            .await?;
        serde_json::from_value::<Option<Vec<Value>>>(response)
            .map(Option::unwrap_or_default)
            .map_err(|error| invalid(method, error.to_string()))
    }

    /// Resolves a server-provided action without applying its edit or executing its command.
    pub async fn resolve_code_action(
        &self,
        action: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        let method = "codeAction/resolve";
        let response = self.request(method, action, cancellation).await?;
        if !response.is_object() {
            return Err(invalid(method, "expected a code action"));
        }
        Ok(response)
    }

    /// Finds the definition of the type at a UTF-16 document position.
    pub async fn type_definition(
        &self,
        path: &Path,
        position: Position,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Location>, LspError> {
        let method = "textDocument/typeDefinition";
        let uri = self.open_document(path, cancellation).await?;
        let response = self
            .request(
                method,
                json!({
                    "textDocument": {"uri": uri.as_str()}, "position": position,
                }),
                cancellation,
            )
            .await?;
        decode_locations(response).map_err(|error| invalid(method, error.to_string()))
    }

    /// Previews an edit in this client's workspace and checks versioned edits against synced text.
    pub async fn plan_workspace_edit(
        &self,
        edit: Value,
    ) -> Result<WorkspaceEditPlan, WorkspaceEditError> {
        let root = self.inner.root.clone();
        let client = self.clone();
        let token = CancellationToken::new();
        let _documents = self
            .lock_documents(&token)
            .await
            .map_err(|error| edit_io("lock LSP documents", &root, io::Error::other(error)))?;
        tokio::task::spawn_blocking(move || {
            let plan =
                WorkspaceEditPlan::with_document_versions(&client.inner.root, &edit, |uri| {
                    client.document_version(uri)
                })?;
            client.verify_workspace_edit(&plan)?;
            Ok(plan)
        })
        .await
        .map_err(|error| edit_io("plan workspace edit", &root, io::Error::other(error)))?
    }

    /// Applies an approved preview and reports any post-commit synchronization errors by file.
    pub async fn apply_workspace_edit(
        &self,
        plan: WorkspaceEditPlan,
    ) -> Result<Vec<(PathBuf, LspError)>, WorkspaceEditError> {
        let client = self.clone();
        let root = self.inner.root.clone();
        tokio::spawn(async move {
            let token = CancellationToken::new();
            let documents = client.lock_documents(&token).await.map_err(|error| {
                edit_io(
                    "lock LSP documents",
                    &client.inner.root,
                    io::Error::other(error),
                )
            })?;
            let editor = client.clone();
            let paths = tokio::task::spawn_blocking(move || {
                let canonical = editor
                    .inner
                    .root
                    .canonicalize()
                    .map_err(|error| edit_io("resolve workspace", &editor.inner.root, error))?;
                if canonical != plan.root() {
                    return Err(WorkspaceEditError::InvalidTarget(
                        plan.root().display().to_string(),
                    ));
                }
                editor.verify_workspace_edit(&plan)?;
                plan.apply_with_document_versions(|uri| editor.document_version(uri))?;
                Ok(plan
                    .preview()
                    .iter()
                    .map(|file| {
                        file.uri()
                            .to_file_path()
                            .unwrap_or_else(|()| file.path().to_owned())
                    })
                    .collect::<Vec<_>>())
            })
            .await
            .map_err(|error| {
                edit_io(
                    "apply workspace edit",
                    &client.inner.root,
                    io::Error::other(error),
                )
            })??;
            drop(documents);
            let mut failures = Vec::new();
            for path in paths {
                if let Err(error) = client
                    .notify_file_change(&path, FileChangeKind::Saved, &token)
                    .await
                {
                    failures.push((path, error));
                }
            }
            Ok(failures)
        })
        .await
        .map_err(|error| edit_io("synchronize workspace edit", &root, io::Error::other(error)))?
    }

    fn verify_workspace_edit(&self, plan: &WorkspaceEditPlan) -> Result<(), WorkspaceEditError> {
        for file in plan.preview() {
            if file.version().is_some() && !self.document_matches(file.uri(), file.before()) {
                return Err(WorkspaceEditError::Changed(file.path().to_owned()));
            }
        }
        Ok(())
    }
}

fn invalid(method: &'static str, message: impl Into<String>) -> LspError {
    LspError::InvalidResponse {
        method,
        message: message.into(),
    }
}

fn edit_io(operation: &'static str, path: &Path, source: io::Error) -> WorkspaceEditError {
    WorkspaceEditError::Io {
        operation,
        path: path.to_owned(),
        source,
    }
}
