//! Dispatches IDE language-server operations and document synchronization requests.

use std::path::{Path, PathBuf};

use kiana_tools::lsp::{LspDocument, Position, Range};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::Space;
use super::diagnostics::SocketDiagnostics;
use super::wire::{BridgeError, resolve_uri, valid_frame, validate_edit, validate_result};
use super::workspace::Workspace;

const OPEN: &str = "textDocument/didOpen";
const CHANGE: &str = "textDocument/didChange";
const SAVE: &str = "textDocument/didSave";
const CLOSE: &str = "textDocument/didClose";
const PREPARE_CALL_HIERARCHY: &str = "textDocument/prepareCallHierarchy";
const INCOMING_CALLS: &str = "callHierarchy/incomingCalls";
const OUTGOING_CALLS: &str = "callHierarchy/outgoingCalls";

pub(super) fn is_sync(frame: &Value) -> bool {
    frame["method"].as_str().is_some_and(sync_method)
}

fn sync_method(method: &str) -> bool {
    matches!(method, OPEN | CHANGE | SAVE | CLOSE)
}

type ContentChange = (Option<Range>, String);

#[derive(Debug)]
pub(super) struct Call<'a> {
    method: &'a str,
    params: &'a Value,
    path: Option<PathBuf>,
}

impl<'a> Call<'a> {
    pub(super) fn parse(
        space: &Space,
        frame: &'a Value,
        fallback: Option<&str>,
    ) -> Result<Self, BridgeError> {
        if !valid_frame(frame) || (frame.get("id").is_none() && !is_sync(frame)) {
            return Err(BridgeError::INVALID_FRAME);
        }
        if !space.trusted() {
            return Err(BridgeError::UNTRUSTED);
        }
        let method = frame["method"].as_str().ok_or(BridgeError::INVALID_FRAME)?;
        let params = &frame["params"];
        let uri = if matches!(method, INCOMING_CALLS | OUTGOING_CALLS) {
            Some(validate_call_hierarchy_item(params)?)
        } else {
            match params.get("textDocument") {
                Some(document) => Some(
                    document["uri"]
                        .as_str()
                        .ok_or(BridgeError::INVALID_PARAMS)?,
                ),
                None if method.starts_with("textDocument/") => {
                    return Err(BridgeError::INVALID_PARAMS);
                }
                None => fallback,
            }
        };
        let path = uri.map(|uri| resolve_uri(&space.root, uri)).transpose()?;
        if let Some(edit) = params.get("edit") {
            validate_edit(&space.root, edit)?;
        }
        if !matches!(
            method,
            OPEN | CHANGE
                | SAVE
                | CLOSE
                | "textDocument/completion"
                | "completionItem/resolve"
                | "textDocument/hover"
                | "textDocument/definition"
                | "textDocument/typeDefinition"
                | "textDocument/implementation"
                | "textDocument/references"
                | "textDocument/documentSymbol"
                | "workspace/symbol"
                | "textDocument/prepareRename"
                | "textDocument/rename"
                | "textDocument/codeAction"
                | "codeAction/resolve"
                | PREPARE_CALL_HIERARCHY
                | INCOMING_CALLS
                | OUTGOING_CALLS
        ) {
            return Err(BridgeError::UNSUPPORTED);
        }
        if path.is_none() && method != "workspace/symbol" {
            return Err(BridgeError::INVALID_PARAMS);
        }
        Ok(Self {
            method,
            params,
            path,
        })
    }

    pub(super) async fn execute(
        &self,
        space: &Space,
        workspace: &Workspace,
        diagnostics: Option<&mut SocketDiagnostics>,
        cancel: &CancellationToken,
    ) -> Result<Value, BridgeError> {
        if !space.trusted() {
            return Err(BridgeError::UNTRUSTED);
        }
        if self.method == "workspace/symbol" {
            return workspace
                .bridge
                .workspace_symbols(self.path.as_deref(), self.string("query")?, cancel)
                .await
                .map(empty_list)
                .map_err(|_| BridgeError::UNAVAILABLE);
        }

        let path = self.path.as_ref().ok_or(BridgeError::INVALID_PARAMS)?;
        let document = workspace
            .bridge
            .route_file(path, cancel)
            .await
            .map_err(|_| BridgeError::UNAVAILABLE)?;
        if sync_method(self.method) {
            return self
                .sync(workspace, path, document, diagnostics, cancel)
                .await;
        }
        let result = self.query(workspace, path, &document, cancel).await?;
        validate_result(&space.root, self.method, &result)?;
        Ok(result)
    }

    async fn sync(
        &self,
        workspace: &Workspace,
        path: &Path,
        document: LspDocument,
        mut diagnostics: Option<&mut SocketDiagnostics>,
        cancel: &CancellationToken,
    ) -> Result<Value, BridgeError> {
        if let Some(relay) = diagnostics.as_deref_mut() {
            if self.method == CLOSE {
                relay.unwatch(path);
            } else {
                relay.watch(path.to_path_buf(), &document);
            }
        }
        let previous_version = document.document_version();
        match self.method {
            OPEN => {
                let text = optional_string(self.params["textDocument"].get("text"))?;
                let acquire_ref = diagnostics
                    .as_deref()
                    .is_some_and(|relay| !relay.is_opened(path));
                document
                    .did_open_editor(text, acquire_ref, cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?;
                if acquire_ref && let Some(relay) = diagnostics.as_deref_mut() {
                    relay.mark_opened(path.to_path_buf(), document.clone());
                }
            }
            CHANGE => match self.content_changes()? {
                Some(changes) if !changes.is_empty() => document
                    .did_change_content(&changes, cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?,
                Some(_) => {}
                None => document
                    .did_change(cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?,
            },
            SAVE => {
                let text = optional_string(self.params.get("text"))?;
                document
                    .did_save_text(text, cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?;
            }
            CLOSE => {
                let release_ref = diagnostics.is_some_and(|relay| relay.mark_closed(path));
                document
                    .did_close_editor(release_ref, cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?;
            }
            _ => return Err(BridgeError::UNSUPPORTED),
        }
        if matches!(self.method, OPEN | SAVE)
            || (self.method == CHANGE && previous_version != document.document_version())
        {
            workspace
                .diagnostics
                .after_sync(path.to_path_buf(), document, cancel);
        }
        Ok(Value::Null)
    }

    async fn sync_query_document(
        &self,
        document: &LspDocument,
        cancel: &CancellationToken,
    ) -> Result<(), BridgeError> {
        // Reflect changes written by another client without replacing an unsaved buffer.
        let refresh_from_disk = matches!(
            self.method,
            "textDocument/hover"
                | "textDocument/definition"
                | "textDocument/implementation"
                | "textDocument/references"
                | "textDocument/documentSymbol"
                | PREPARE_CALL_HIERARCHY
        );
        let first_hierarchy_query = matches!(self.method, INCOMING_CALLS | OUTGOING_CALLS)
            && document.document_version().is_none();
        if (refresh_from_disk || first_hierarchy_query) && !document.has_unsaved_buffer() {
            document
                .did_open(cancel)
                .await
                .map_err(|_| BridgeError::UNAVAILABLE)?;
        }
        Ok(())
    }

    async fn query(
        &self,
        workspace: &Workspace,
        path: &Path,
        document: &LspDocument,
        cancel: &CancellationToken,
    ) -> Result<Value, BridgeError> {
        self.sync_query_document(document, cancel).await?;
        let result = match self.method {
            "textDocument/completion" => {
                document
                    .completion(
                        self.position()?,
                        self.params.get("context").cloned(),
                        cancel,
                    )
                    .await
            }
            "completionItem/resolve" => {
                document
                    .resolve_completion_item(self.params.clone(), cancel)
                    .await
            }
            "textDocument/hover" => document.hover(self.position()?, cancel).await,
            "textDocument/definition" => document.definition(self.position()?, cancel).await,
            "textDocument/typeDefinition" => {
                document.type_definition(self.position()?, cancel).await
            }
            "textDocument/implementation" => {
                document.implementation(self.position()?, cancel).await
            }
            "textDocument/references" => {
                document
                    .references(
                        self.position()?,
                        self.params["context"]["includeDeclaration"]
                            .as_bool()
                            .ok_or(BridgeError::INVALID_PARAMS)?,
                        cancel,
                    )
                    .await
            }
            "textDocument/documentSymbol" => document.document_symbols(cancel).await,
            "textDocument/prepareRename" => document.prepare_rename(self.position()?, cancel).await,
            "textDocument/rename" => {
                document
                    .rename(self.position()?, self.string("newName")?, cancel)
                    .await
            }
            "textDocument/codeAction" => {
                document
                    .code_actions(
                        self.field("range")?,
                        self.field::<serde_json::Map<String, Value>>("context")?
                            .into(),
                        cancel,
                    )
                    .await
            }
            "codeAction/resolve" => {
                workspace
                    .bridge
                    .route_workspace(Some(path), cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?
                    .request(self.method, self.params.clone(), cancel)
                    .await
            }
            PREPARE_CALL_HIERARCHY => {
                let position = self.position()?;
                workspace
                    .bridge
                    .route_workspace(Some(path), cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?
                    .request(
                        self.method,
                        serde_json::json!({
                            "textDocument": { "uri": document.uri() },
                            "position": position,
                        }),
                        cancel,
                    )
                    .await
            }
            INCOMING_CALLS | OUTGOING_CALLS => {
                let mut params = self.params.clone();
                if let Some(item) = params.get_mut("item").and_then(Value::as_object_mut) {
                    item.insert("uri".to_owned(), Value::String(document.uri().to_owned()));
                }
                workspace
                    .bridge
                    .route_workspace(Some(path), cancel)
                    .await
                    .map_err(|_| BridgeError::UNAVAILABLE)?
                    .request(self.method, params, cancel)
                    .await
            }
            _ => return Err(BridgeError::UNSUPPORTED),
        }
        .map_err(|error| match error {
            kiana_tools::lsp::LspError::Rpc { code: -32601, .. } => BridgeError::UNSUPPORTED,
            kiana_tools::lsp::LspError::Rpc { code: -32602, .. } => BridgeError::INVALID_PARAMS,
            _ => BridgeError::UNAVAILABLE,
        })?;
        super::wire::wire_result(self.method, result)
    }

    fn field<T: DeserializeOwned>(&self, name: &str) -> Result<T, BridgeError> {
        T::deserialize(&self.params[name]).map_err(|_| BridgeError::INVALID_PARAMS)
    }

    fn position(&self) -> Result<Position, BridgeError> {
        self.field("position")
    }

    fn string(&self, name: &str) -> Result<&str, BridgeError> {
        self.params[name]
            .as_str()
            .ok_or(BridgeError::INVALID_PARAMS)
    }

    fn content_changes(&self) -> Result<Option<Vec<ContentChange>>, BridgeError> {
        let Some(value) = self.params.get("contentChanges").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let items = value.as_array().ok_or(BridgeError::INVALID_PARAMS)?;
        let mut changes = Vec::with_capacity(items.len());
        for item in items {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .ok_or(BridgeError::INVALID_PARAMS)?
                .to_owned();
            let range = match item.get("range") {
                None | Some(Value::Null) => None,
                Some(range) => {
                    Some(Range::deserialize(range).map_err(|_| BridgeError::INVALID_PARAMS)?)
                }
            };
            changes.push((range, text));
        }
        Ok(Some(changes))
    }
}

fn optional_string(value: Option<&Value>) -> Result<Option<&str>, BridgeError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(BridgeError::INVALID_PARAMS),
    }
}

fn empty_list(value: Value) -> Value {
    if value.is_null() {
        Value::Array(Vec::new())
    } else {
        value
    }
}

fn validate_call_hierarchy_item(params: &Value) -> Result<&str, BridgeError> {
    let item = params
        .get("item")
        .and_then(Value::as_object)
        .ok_or(BridgeError::INVALID_PARAMS)?;
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .ok_or(BridgeError::INVALID_PARAMS)?;
    if name.is_empty() {
        return Err(BridgeError::INVALID_PARAMS);
    }
    item.get("kind")
        .and_then(Value::as_u64)
        .ok_or(BridgeError::INVALID_PARAMS)?;
    let uri = item
        .get("uri")
        .and_then(Value::as_str)
        .ok_or(BridgeError::INVALID_PARAMS)?;
    let range = item.get("range").ok_or(BridgeError::INVALID_PARAMS)?;
    Range::deserialize(range).map_err(|_| BridgeError::INVALID_PARAMS)?;
    let selection_range = item
        .get("selectionRange")
        .ok_or(BridgeError::INVALID_PARAMS)?;
    Range::deserialize(selection_range).map_err(|_| BridgeError::INVALID_PARAMS)?;
    Ok(uri)
}

#[cfg(test)]
mod tests;
