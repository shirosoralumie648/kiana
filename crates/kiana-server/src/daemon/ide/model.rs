//! Session-local model inspection/switching and image thumbnails.

use std::collections::BTreeSet;

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{
    Message, Model, ModelInputModality, ModelType, UserContent, UserContentBlock,
};
use kiana_session::agent_session::ModelMutationOptions;
use kiana_session_core::work_protocol::{
    envelope::Frame,
    errors::{ErrorCode, ProtocolError},
    sanitize::sanitize_text,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::v3_control::Connection;
use crate::v3_control::dispatcher::error_frame;
use crate::v3_control::traits::{ProtocolResult, wire_error};

use super::LocalControl;

pub(super) const GET_MODEL: &str = "session.model.get";
pub(super) const SET_MODEL: &str = "session.model.set";
pub(super) const PREVIEW_IMAGE: &str = "session.image.preview";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionOnlyParams {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetModelParams {
    session_id: String,
    provider: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewImageParams {
    session_id: String,
    entry_id: String,
    block_index: usize,
}

fn is_chat(model: &Model) -> bool {
    model.model_type.unwrap_or_default() == ModelType::Chat
}

fn model_json(model: Option<&Model>, with_input: bool) -> Value {
    match model {
        Some(m) if with_input => json!({
            "provider": m.provider,
            "id": m.id,
            "name": m.name,
            "input": m.input,
        }),
        Some(m) => json!({"provider": m.provider, "id": m.id, "name": m.name}),
        None => Value::Null,
    }
}

impl LocalControl {
    pub(super) async fn model_rpc(
        &self,
        client: &Connection,
        frame: &Value,
        cancel: &CancellationToken,
    ) -> Value {
        let id = frame["id"].as_str().unwrap_or_default();
        if !client.allows_local_checkpoint() || self.dispatcher.is_revoked(client.client_id()) {
            return error_frame(id, wire_error(ErrorCode::CapabilityDenied));
        }
        if !matches!(Frame::decode(frame.clone()), Ok(Frame::Request(_))) {
            return error_frame(id, wire_error(ErrorCode::InvalidParams));
        }
        let result = match frame["method"].as_str() {
            Some(GET_MODEL) => match parse_session_only(&frame["params"], &self.session_id()) {
                Ok(()) => Ok(self.model_snapshot()),
                Err(error) => Err(error),
            },
            Some(PREVIEW_IMAGE) => self.preview_image(&frame["params"]).await,
            Some(SET_MODEL) => {
                let _focus = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return error_frame(id, wire_error(ErrorCode::Invalid)),
                    () = client.cancellation().cancelled() => return error_frame(id, wire_error(ErrorCode::TokenInvalid)),
                    writer = self.focus_writer.lock() => writer,
                };
                self.set_session_model(&frame["params"]).await
            }
            _ => Err(wire_error(ErrorCode::InvalidParams)),
        };
        match result {
            Ok(value) => json!({"id": id, "result": value}),
            Err(error) => error_frame(id, error),
        }
    }

    fn session_id(&self) -> String {
        self.session.session_id()
    }

    fn model_snapshot(&self) -> Value {
        let mut seen = BTreeSet::new();
        let mut vision: Vec<Value> = self
            .session
            .model_runtime()
            .get_available_snapshot()
            .into_iter()
            .filter(|m| is_chat(m) && m.input.contains(&ModelInputModality::Image))
            .filter(|m| seen.insert((m.provider.clone(), m.id.clone())))
            .take(200)
            .map(|m| model_json(Some(&m), false))
            .collect();
        vision.shrink_to_fit();
        json!({
            "model": model_json(self.session.selected_model().as_ref(), true),
            "visionModels": vision,
        })
    }

    async fn set_session_model(&self, params: &Value) -> ProtocolResult<Value> {
        let request: SetModelParams = serde_json::from_value(params.clone())
            .map_err(|_| wire_error(ErrorCode::InvalidParams))?;
        if request.session_id != self.session_id() {
            return Err(wire_error(ErrorCode::NotFound));
        }
        if self.active_turn_id().is_some()
            || !self.session.is_idle()
            || self.session.is_streaming()
            || self.session.is_compacting()
        {
            return Err(ProtocolError::with_data(
                ErrorCode::SessionBusy,
                json!({"retry_after_ms": 250}),
            ));
        }
        let target = self
            .session
            .model_runtime()
            .get_physical_model(&request.provider, &request.id)
            .filter(is_chat)
            .ok_or_else(|| {
                ProtocolError::with_data(
                    ErrorCode::InvalidParams,
                    json!({"reason": "该模型不是可用的对话模型。"}),
                )
            })?;
        let previous = model_json(self.session.selected_model().as_ref(), true);
        self.session
            .set_model(
                target,
                ModelMutationOptions {
                    persist: Some(false),
                },
            )
            .await
            .map_err(|error| {
                let reason = sanitize_text(
                    &kiana_core::provider_diagnostic::explain_request_failure(&error.to_string()),
                    &[],
                );
                ProtocolError::with_data(ErrorCode::Conflict, json!({"reason": reason}))
            })?;
        Ok(json!({
            "model": model_json(self.session.selected_model().as_ref(), true),
            "previous": previous,
        }))
    }

    async fn preview_image(&self, params: &Value) -> ProtocolResult<Value> {
        let request: PreviewImageParams = serde_json::from_value(params.clone())
            .map_err(|_| wire_error(ErrorCode::InvalidParams))?;
        if request.session_id != self.session_id() {
            return Err(wire_error(ErrorCode::NotFound));
        }
        let data = self
            .image_block_data(&request.entry_id, request.block_index)
            .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        Ok(crate::daemon::image_preview::thumbnail_value(&data).await)
    }

    fn image_block_data(&self, entry_id: &str, block_index: usize) -> Option<String> {
        let entries = self.session.foreground_entries();
        let entry = entries.iter().find(|e| e.id() == entry_id)?;
        let AgentMessage::Standard(message) = entry.message()? else {
            return None;
        };
        let block = match message {
            Message::ToolResult(tool_result) => tool_result.content.get(block_index)?,
            Message::User(user) => match &user.content {
                UserContent::Blocks(blocks) => blocks.get(block_index)?,
                UserContent::Text(_) => return None,
            },
            _ => return None,
        };
        match block {
            UserContentBlock::Image(image) => Some(image.data.clone()),
            UserContentBlock::Text(_) => None,
        }
    }
}

fn parse_session_only(params: &Value, session_id: &str) -> ProtocolResult<()> {
    let parsed: SessionOnlyParams =
        serde_json::from_value(params.clone()).map_err(|_| wire_error(ErrorCode::InvalidParams))?;
    if parsed.session_id != session_id {
        return Err(wire_error(ErrorCode::NotFound));
    }
    Ok(())
}
