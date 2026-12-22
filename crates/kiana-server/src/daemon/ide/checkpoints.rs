//! Local Agent conversation checkpoints with a fresh branch revision on every action.

use kiana_session::checkpoint::RestoreUndoFile;
use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::rpc_mode::checkpoint_action;
use crate::v3_control::Connection;
use crate::v3_control::dispatcher::error_frame;
use crate::v3_control::traits::{ProtocolResult, wire_error};

use super::LocalControl;

pub(super) fn method(frame: &Value) -> Option<&str> {
    frame["method"].as_str().filter(|method| {
        matches!(
            *method,
            "list_checkpoints" | "preview_checkpoint" | "restore_checkpoint" | "undo_checkpoint"
        )
    })
}

pub(super) struct Undo {
    id: String,
    session: String,
    previous_leaf: Option<String>,
    files: Vec<RestoreUndoFile>,
    rewind_leaf: Option<String>,
}

impl LocalControl {
    pub(super) async fn checkpoint_rpc(
        &self,
        client: &Connection,
        method: &str,
        frame: &Value,
        cancel: &CancellationToken,
    ) -> Value {
        let id = frame["id"].as_str().unwrap_or_default();
        if !client.allows_local_checkpoint() || self.dispatcher.is_revoked(client.client_id()) {
            return error_frame(id, wire_error(ErrorCode::CapabilityDenied));
        }
        let _focus = tokio::select! {
            biased;
            () = cancel.cancelled() => return error_frame(id, wire_error(ErrorCode::Invalid)),
            () = client.cancellation().cancelled() => return error_frame(id, wire_error(ErrorCode::TokenInvalid)),
            writer = self.focus_writer.lock() => writer,
        };
        let result = self.execute_checkpoint(method, &frame["params"]).await;
        match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => error_frame(id, error),
        }
    }

    async fn execute_checkpoint(&self, method: &str, request: &Value) -> ProtocolResult<Value> {
        if self.active_turn_id().is_some() {
            return Err(wire_error(ErrorCode::SessionBusy));
        }
        let session = self.session.session_id();
        let manager = self.session.session_manager();
        let leaf = manager.get_leaf_id().map(str::to_owned);
        if method != "list_checkpoints"
            && (request["sessionId"].as_str() != Some(session.as_str())
                || request.get("expectedLeafId") != Some(&json!(leaf)))
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        if method == "undo_checkpoint" {
            return self
                .undo_checkpoint(&session, leaf.as_deref(), request["undoId"].as_str())
                .await;
        }
        if matches!(method, "preview_checkpoint" | "restore_checkpoint")
            && request["mode"] != "conversation"
            && request["checkpoint"].as_str().is_none()
        {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let (mut result, files) = checkpoint_action(&self.session, method, request)
            .await
            .map_err(|message| {
                ProtocolError::with_data(ErrorCode::Conflict, json!({"reason": message}))
            })?;
        let mut undo = self.checkpoint_undo.lock().await;
        if method == "restore_checkpoint" && result["cancelled"] != true {
            let previous_leaf = (result["conversation"] == true)
                .then(|| leaf.clone())
                .flatten();
            if previous_leaf.is_some() || !files.is_empty() {
                *undo = Some(Undo {
                    id: uuid::Uuid::new_v4().to_string(),
                    session: session.clone(),
                    previous_leaf,
                    files,
                    rewind_leaf: self
                        .session
                        .session_manager()
                        .get_leaf_id()
                        .map(str::to_owned),
                });
            }
        }
        if method == "list_checkpoints" {
            let current = undo
                .as_ref()
                .filter(|state| state.session == session && state.rewind_leaf == leaf);
            result["canUndo"] = json!(current.is_some());
            result["undoId"] = json!(current.map(|state| &state.id));
            result["undoFiles"] = json!(current.map_or_else(Vec::new, |state| {
                state.files.iter().map(|file| file.path.as_str()).collect()
            }));
        }
        Ok(result)
    }

    async fn undo_checkpoint(
        &self,
        session: &str,
        leaf: Option<&str>,
        undo_id: Option<&str>,
    ) -> ProtocolResult<Value> {
        if self.session.active_work().is_some() || self.session.on_pm_home() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let mut undo = self.checkpoint_undo.lock().await;
        let state = undo
            .as_mut()
            .filter(|state| {
                state.session == session
                    && state.rewind_leaf.as_deref() == leaf
                    && Some(state.id.as_str()) == undo_id
            })
            .ok_or_else(|| wire_error(ErrorCode::Conflict))?;
        let code = !state.files.is_empty();
        if code {
            self.ide
                .undo_checkpoint_files(&self.space_id, &mut state.files, &self.feed)
                .map_err(|_| wire_error(ErrorCode::Conflict))?;
        }
        if let Some(previous) = &state.previous_leaf {
            self.session
                .undo_rewind_conversation(leaf, previous)
                .map_err(|_| wire_error(ErrorCode::Conflict))?;
        }
        let conversation = state.previous_leaf.is_some();
        *undo = None;
        Ok(json!({ "conversation": conversation, "code": code }))
    }
}
