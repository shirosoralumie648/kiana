//! Projects agent session updates into ACP notifications and terminal state.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{Client, ConnectionTo, Result, UntypedMessage};
use agent_client_protocol_schema::v1::{
    ContentBlock, ContentChunk, PermissionOption, PermissionOptionKind, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, SessionId, SessionNotification,
    SessionUpdate, ToolCall, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
};
use kiana_ai::types::AssistantMessageEvent;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    AgentSessionEvent, ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::wire::{Version, parse};

const MAX_HISTORY_UPDATES: usize = 4096;
const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct History {
    updates: Vec<Value>,
    bytes: usize,
    truncated: bool,
}

impl History {
    fn retain(&mut self, update: &Value) {
        if self.truncated {
            return;
        }
        let bytes = kiana_json::js_object::stringify(update).len();
        if self.updates.len() >= MAX_HISTORY_UPDATES || bytes > MAX_HISTORY_BYTES - self.bytes {
            self.truncated = true;
            self.updates = Vec::new();
            return;
        }
        self.bytes += bytes;
        self.updates.push(update.clone());
    }

    pub(super) fn replay_updates(&self) -> Result<impl Iterator<Item = &Value>> {
        if self.truncated {
            return Err(super::wire::invalid(
                "session replay from start is no longer available",
            ));
        }
        Ok(self.updates.iter())
    }
}

#[derive(Clone)]
pub(super) struct Publisher {
    pub version: Version,
    pub id: SessionId,
    pub connection: ConnectionTo<Client>,
    pub history: Arc<Mutex<History>>,
}

impl Publisher {
    /// Sends an ACP session update without adding it to the replay history.
    pub fn update(&self, update: Value) -> Result<()> {
        self.connection.send_notification(UntypedMessage::new(
            "session/update",
            json!({"sessionId": self.id, "update": update}),
        )?)
    }

    /// Adds an update to replay history and sends it to the ACP client.
    pub fn record(&self, update: Value) -> Result<()> {
        crate::lock_unpoisoned(&self.history).retain(&update);
        self.update(update)
    }

    /// Sends a session lifecycle update when the client negotiated ACP v2.
    pub fn state(&self, state: &'static str, reason: Option<&str>) -> Result<()> {
        if self.version == Version::V2 {
            let mut update = json!({"sessionUpdate": "state_update", "state": state});
            if let Some(reason) = reason {
                update["stopReason"] = reason.into();
            }
            self.update(update)?;
        }
        Ok(())
    }

    fn v1(&self, update: SessionUpdate) -> Result<()> {
        self.connection
            .send_notification(SessionNotification::new(self.id.clone(), update))
    }

    fn chunk(&self, state: &mut MessageProjection, delta: &str) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        let content = ContentBlock::from(delta.to_owned());
        match self.version {
            Version::V1 => self.v1(SessionUpdate::AgentMessageChunk(ContentChunk::new(content))),
            Version::V2 => self.record(json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": state.message_id.get_or_insert_with(message_id),
                "content": content,
            })),
        }
    }

    fn new_tool(&self, id: &str, name: &str, input: &Value, status: ToolCallStatus) -> Result<()> {
        match self.version {
            Version::V1 => self.v1(SessionUpdate::ToolCall(
                ToolCall::new(id.to_owned(), name)
                    .name(name.to_owned())
                    .raw_input(input.clone())
                    .status(status),
            )),
            Version::V2 => self.record(json!({
                "sessionUpdate": "tool_call_update", "toolCallId": id, "name": name,
                "title": name, "rawInput": input, "status": status,
            })),
        }
    }

    fn tool_update(&self, id: &str, status: ToolCallStatus, output: Option<&Value>) -> Result<()> {
        match self.version {
            Version::V1 => self.v1(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                id.to_owned(),
                ToolCallUpdateFields::new()
                    .status(status)
                    .raw_output(output.cloned()),
            ))),
            Version::V2 => {
                let mut update = json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": id, "status": status,
                });
                if let Some(output) = output {
                    update["rawOutput"] = output.clone();
                }
                self.record(update)
            }
        }
    }

    /// Projects an agent session event to the corresponding ACP update.
    pub fn event(&self, state: &mut MessageProjection, event: &AgentSessionEvent) -> Result<()> {
        match event {
            AgentSessionEvent::MessageStart { .. } => {
                state.message_id = None;
                state.streamed_text.clear();
                Ok(())
            }
            AgentSessionEvent::MessageUpdate {
                assistant_message_event,
                ..
            } => self.assistant_update(state, assistant_message_event),
            AgentSessionEvent::TurnEnd { message, .. }
                if message.as_assistant().is_some_and(|assistant| {
                    assistant.raw_stop_reason.as_deref() == Some("loopDetected")
                }) =>
            {
                if let Some(assistant) = message.as_assistant() {
                    if let Some(reason) = &assistant.error_message {
                        self.chunk(state, &format!("\n\n{reason}\n"))?;
                    }
                }
                Ok(())
            }
            AgentSessionEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
                ..
            } => {
                if state.tools.insert(tool_call_id.clone()) {
                    self.new_tool(tool_call_id, tool_name, args, ToolCallStatus::InProgress)
                } else {
                    self.tool_update(tool_call_id, ToolCallStatus::InProgress, None)
                }
            }
            AgentSessionEvent::ToolExecutionUpdate {
                tool_call_id,
                partial_result,
                ..
            } => self.tool_update(
                tool_call_id,
                ToolCallStatus::InProgress,
                Some(partial_result),
            ),
            AgentSessionEvent::ToolExecutionEnd {
                tool_call_id,
                result,
                is_error,
                ..
            } => {
                let status = if *is_error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                };
                self.tool_update(tool_call_id, status, Some(result))
            }
            _ => Ok(()),
        }
    }

    fn assistant_update(
        &self,
        state: &mut MessageProjection,
        event: &AssistantMessageEvent,
    ) -> Result<()> {
        match event {
            AssistantMessageEvent::TextDelta {
                content_index,
                delta,
                ..
            } => {
                if !delta.is_empty() {
                    state.streamed_text.insert(*content_index);
                }
                self.chunk(state, delta)
            }
            AssistantMessageEvent::TextEnd {
                content_index,
                content,
                ..
            } if !state.streamed_text.contains(content_index) => self.chunk(state, content),
            AssistantMessageEvent::ToolCallEnd { tool_call, .. }
                if state.tools.insert(tool_call.id.clone()) =>
            {
                self.new_tool(
                    &tool_call.id,
                    &tool_call.name,
                    &json!(tool_call.arguments),
                    ToolCallStatus::Pending,
                )
            }
            _ => Ok(()),
        }
    }

    async fn request_permission(
        &self,
        request: &PermissionPromptRequest,
    ) -> Result<RequestPermissionResponse> {
        let allow =
            PermissionOption::new("allow_once", "Allow once", PermissionOptionKind::AllowOnce);
        let deny = PermissionOption::new("reject_once", "Reject", PermissionOptionKind::RejectOnce);
        let title = request.title.as_deref().unwrap_or(&request.tool_name);
        let call_id = request.tool_use_id.clone().unwrap_or_else(message_id);
        let tool = ToolCallUpdate::new(
            call_id,
            ToolCallUpdateFields::new()
                .title(title.to_owned())
                .raw_input(request.input.clone()),
        );
        match self.version {
            Version::V1 => {
                self.connection
                    .send_request(RequestPermissionRequest::new(
                        self.id.clone(),
                        tool,
                        vec![allow, deny],
                    ))
                    .block_task()
                    .await
            }
            Version::V2 => {
                let message = UntypedMessage::new(
                    "session/request_permission",
                    json!({
                        "sessionId": self.id,
                        "title": title,
                        "description": request.description,
                        "subject": {"type": "tool_call", "toolCall": tool},
                        "options": [allow, deny]
                    }),
                )?;
                parse(self.connection.send_request(message).block_task().await?)
            }
        }
    }
}

impl ExternalPermissionHandler for Publisher {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            let answer = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ExternalPermissionError::Aborted),
                response = self.request_permission(&request) => response
                    .map_err(|error| ExternalPermissionError::RequestFailed(error.to_string()))?,
            };
            if matches!(answer.outcome, RequestPermissionOutcome::Selected(selected)
                if selected.option_id.0.as_ref() == "allow_once")
            {
                return Ok(PermissionPromptOutcome::Allow {
                    updated_input: None,
                    updated_permissions: Vec::new(),
                    tool_use_id: request.tool_use_id,
                });
            }
            Ok(PermissionPromptOutcome::Deny {
                message: "ACP client denied permission".into(),
                interrupt: false,
                tool_use_id: request.tool_use_id,
            })
        })
    }
}

#[derive(Default)]
pub(super) struct MessageProjection {
    message_id: Option<String>,
    streamed_text: HashSet<usize>,
    tools: HashSet<String>,
}

pub(super) fn message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
