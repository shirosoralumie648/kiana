//! Projects agent session updates into ACP notifications and terminal state.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{Client, ConnectionTo, Error, Result, UntypedMessage};
use agent_client_protocol_schema::v1::{
    ContentBlock, ContentChunk, PermissionOption, PermissionOptionKind, Plan, PlanEntry,
    PlanEntryPriority, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SessionId, SessionNotification, SessionUpdate, ToolCall,
    ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
};
use kiana_ai::types::AssistantMessageEvent;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent, ExternalPermissionError, ExternalPermissionFuture,
    ExternalPermissionHandler, SessionPlanState,
};
use kiana_session::provenance::extract_structured_tool_targets;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::projection_diffs::{
    FileSnapshot, ToolFileDiff, actual_diffs, edit_preview, plan_entries, plan_status_str,
    snapshot_for_path, v1_content, v1_locations, v2_content, v2_locations, write_preview,
};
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
    pub cwd: PathBuf,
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

    fn thought_chunk(&self, state: &mut MessageProjection, delta: &str) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        let content = ContentBlock::from(delta.to_owned());
        match self.version {
            Version::V1 => self.v1(SessionUpdate::AgentThoughtChunk(ContentChunk::new(content))),
            Version::V2 => self.record(json!({
                "sessionUpdate": "agent_thought_chunk",
                "messageId": state.message_id.get_or_insert_with(message_id),
                "content": content,
            })),
        }
    }

    fn new_tool(
        &self,
        id: &str,
        name: &str,
        input: &Value,
        status: ToolCallStatus,
        diffs: &[ToolFileDiff],
        locations: &[PathBuf],
    ) -> Result<()> {
        match self.version {
            Version::V1 => self.v1(SessionUpdate::ToolCall(
                ToolCall::new(id.to_owned(), name)
                    .name(name.to_owned())
                    .raw_input(input.clone())
                    .status(status)
                    .content(v1_content(diffs))
                    .locations(v1_locations(locations)),
            )),
            Version::V2 => {
                let mut update = json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": id, "name": name,
                    "title": name, "rawInput": input, "status": status,
                });
                if !diffs.is_empty() {
                    update["content"] = v2_content(diffs);
                }
                if !locations.is_empty() {
                    update["locations"] = v2_locations(locations);
                }
                self.record(update)
            }
        }
    }

    fn tool_update(
        &self,
        id: &str,
        status: ToolCallStatus,
        output: Option<&Value>,
        diffs: &[ToolFileDiff],
        locations: &[PathBuf],
    ) -> Result<()> {
        match self.version {
            Version::V1 => {
                let mut fields = ToolCallUpdateFields::new()
                    .status(status)
                    .raw_output(output.cloned());
                if !diffs.is_empty() {
                    fields = fields.content(v1_content(diffs));
                }
                if !locations.is_empty() {
                    fields = fields.locations(v1_locations(locations));
                }
                self.v1(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    id.to_owned(),
                    fields,
                )))
            }
            Version::V2 => {
                let mut update = json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": id, "status": status,
                });
                if let Some(output) = output {
                    update["rawOutput"] = output.clone();
                }
                if !diffs.is_empty() {
                    update["content"] = v2_content(diffs);
                }
                if !locations.is_empty() {
                    update["locations"] = v2_locations(locations);
                }
                self.record(update)
            }
        }
    }

    /// Projects an agent session event to the corresponding ACP update.
    pub fn event(
        &self,
        agent: &AgentSession,
        state: &mut MessageProjection,
        event: &AgentSessionEvent,
    ) -> Result<()> {
        match event {
            AgentSessionEvent::MessageStart { .. } => {
                state.begin_message();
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
                if let Some(assistant) = message.as_assistant()
                    && let Some(reason) = &assistant.error_message
                {
                    self.chunk(state, &format!("\n\n{reason}\n"))?;
                }
                Ok(())
            }
            AgentSessionEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
                ..
            } => {
                if agent.is_builtin_plan_tool(tool_name) {
                    state
                        .plan_states
                        .insert(tool_call_id.clone(), agent.plan_state());
                }
                let snapshots = self.snapshots(tool_name, args);
                let diffs = self.preview_diffs(tool_name, args, &snapshots);
                let locations: Vec<PathBuf> = snapshots.iter().map(|s| s.path.clone()).collect();
                if !snapshots.is_empty() {
                    state
                        .snapshots
                        .entry(tool_call_id.clone())
                        .or_insert(snapshots);
                }
                if state.tools.insert(tool_call_id.clone()) {
                    self.new_tool(
                        tool_call_id,
                        tool_name,
                        args,
                        ToolCallStatus::InProgress,
                        &diffs,
                        &locations,
                    )
                } else {
                    self.tool_update(
                        tool_call_id,
                        ToolCallStatus::InProgress,
                        None,
                        &diffs,
                        &locations,
                    )
                }
            }
            AgentSessionEvent::ToolExecutionUpdate {
                tool_call_id,
                partial_result,
                ..
            } => {
                let locations: Vec<PathBuf> = state
                    .snapshots
                    .get(tool_call_id)
                    .map(|snapshots| snapshots.iter().map(|s| s.path.clone()).collect())
                    .unwrap_or_default();
                self.tool_update(
                    tool_call_id,
                    ToolCallStatus::InProgress,
                    Some(partial_result),
                    &[],
                    &locations,
                )
            }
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
                let snapshots = state.snapshots.remove(tool_call_id).unwrap_or_default();
                let locations: Vec<PathBuf> = snapshots.iter().map(|s| s.path.clone()).collect();
                let diffs = actual_diffs(&snapshots);
                let plan_state_changed = state
                    .plan_states
                    .remove(tool_call_id)
                    .is_some_and(|before| before != agent.plan_state());
                self.tool_update(tool_call_id, status, Some(result), &diffs, &locations)?;
                if plan_state_changed {
                    self.plan_update(agent)?;
                }
                Ok(())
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
            AssistantMessageEvent::ThinkingDelta {
                content_index,
                delta,
                ..
            } => {
                if !delta.is_empty() {
                    state.streamed_thinking.insert(*content_index);
                }
                self.thought_chunk(state, delta)
            }
            AssistantMessageEvent::ThinkingEnd {
                content_index,
                content,
                ..
            } if !state.streamed_thinking.contains(content_index) => {
                self.thought_chunk(state, content)
            }
            AssistantMessageEvent::ToolCallEnd { tool_call, .. }
                if state.tools.insert(tool_call.id.clone()) =>
            {
                let arguments = json!(tool_call.arguments);
                let snapshots = self.snapshots(&tool_call.name, &arguments);
                let diffs = self.preview_diffs(&tool_call.name, &arguments, &snapshots);
                let locations: Vec<PathBuf> = snapshots.iter().map(|s| s.path.clone()).collect();
                if !snapshots.is_empty() {
                    state
                        .snapshots
                        .entry(tool_call.id.clone())
                        .or_insert(snapshots);
                }
                self.new_tool(
                    &tool_call.id,
                    &tool_call.name,
                    &arguments,
                    ToolCallStatus::Pending,
                    &diffs,
                    &locations,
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
            PermissionOption::new("allow_once", "允许一次", PermissionOptionKind::AllowOnce);
        let deny = PermissionOption::new("reject_once", "拒绝", PermissionOptionKind::RejectOnce);
        let snapshots = self.snapshots(&request.tool_name, &request.input);
        let diffs = self.preview_diffs(&request.tool_name, &request.input, &snapshots);
        let locations: Vec<PathBuf> = snapshots.iter().map(|s| s.path.clone()).collect();
        let title = request
            .title
            .clone()
            .or_else(|| request.display_name.clone())
            .unwrap_or_else(|| match locations.first() {
                Some(path) => format!("{} {}", request.tool_name, path.display()),
                None => request.tool_name.clone(),
            });
        let call_id = request.tool_use_id.clone().unwrap_or_else(message_id);
        let mut fields = ToolCallUpdateFields::new()
            .title(title.clone())
            .raw_input(request.input.clone());
        if !diffs.is_empty() {
            fields = fields.content(v1_content(&diffs));
        }
        if !locations.is_empty() {
            fields = fields.locations(v1_locations(&locations));
        }
        let mut meta = serde_json::Map::new();
        if let Some(description) = &request.description {
            meta.insert("description".to_owned(), json!(description));
        }
        if let Some(reason) = &request.decision_reason {
            meta.insert("decisionReason".to_owned(), json!(reason));
        }
        let tool = ToolCallUpdate::new(call_id, fields).meta((!meta.is_empty()).then_some(meta));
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
                let mut tool_json = serde_json::to_value(&tool)
                    .map_err(|error| Error::internal_error().data(error.to_string()))?;
                if !diffs.is_empty() {
                    tool_json["content"] = v2_content(&diffs);
                }
                if !locations.is_empty() {
                    tool_json["locations"] = v2_locations(&locations);
                }
                let message = UntypedMessage::new(
                    "session/request_permission",
                    json!({
                        "sessionId": self.id,
                        "title": title,
                        "description": request.description,
                        "decisionReason": request.decision_reason,
                        "subject": {"type": "tool_call", "toolCall": tool_json},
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
    streamed_thinking: HashSet<usize>,
    tools: HashSet<String>,
    snapshots: HashMap<String, Vec<FileSnapshot>>,
    plan_states: HashMap<String, SessionPlanState>,
}

impl MessageProjection {
    fn begin_message(&mut self) {
        self.message_id = None;
        self.streamed_text.clear();
        self.streamed_thinking.clear();
        self.snapshots.clear();
        self.plan_states.clear();
    }
}

pub(super) fn message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Publisher {
    fn resolve(&self, path: &str) -> PathBuf {
        self.cwd.join(path)
    }

    /// 记录工具调用开始前这些文件的原始内容，供结束时比对出真实改动。
    fn snapshots(&self, tool_name: &str, args: &Value) -> Vec<FileSnapshot> {
        if !matches!(
            tool_name.to_ascii_lowercase().as_str(),
            "edit" | "write" | "apply_patch"
        ) {
            return Vec::new();
        }
        let mut paths: Vec<PathBuf> = Vec::new();
        for target in extract_structured_tool_targets(tool_name, args, None) {
            for raw in std::iter::once(Some(target.path)).chain(std::iter::once(target.old_path)) {
                let Some(raw) = raw else { continue };
                if raw.is_empty() {
                    continue;
                }
                let path = self.resolve(&raw);
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths.into_iter().filter_map(snapshot_for_path).collect()
    }

    fn preview_diffs(
        &self,
        tool_name: &str,
        args: &Value,
        snapshots: &[FileSnapshot],
    ) -> Vec<ToolFileDiff> {
        let Some(snapshot) = snapshots.first() else {
            return Vec::new();
        };
        match tool_name.to_ascii_lowercase().as_str() {
            "write" => write_preview(snapshot, args).into_iter().collect(),
            "edit" => edit_preview(snapshot, args).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn plan_update(&self, agent: &AgentSession) -> Result<()> {
        let entries = plan_entries(agent.plan_state());
        match self.version {
            Version::V1 => self.v1(SessionUpdate::Plan(Plan::new(
                entries
                    .iter()
                    .map(|(content, status)| {
                        PlanEntry::new(content.clone(), PlanEntryPriority::Medium, status.clone())
                    })
                    .collect(),
            ))),
            Version::V2 => self.record(json!({
                "sessionUpdate": "plan_update",
                "plan": {
                    "type": "items",
                    "planId": "kiana-plan",
                    "entries": entries
                        .iter()
                        .map(|(content, status)| json!({
                            "content": content,
                            "priority": "medium",
                            "status": plan_status_str(status),
                        }))
                        .collect::<Vec<_>>(),
                },
            })),
        }
    }
}

#[cfg(test)]
mod tests;
