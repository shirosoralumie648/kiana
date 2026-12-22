//! Session-scoped planning projection and structured local controls.

use kiana_config::settings::PlanMode;
use kiana_session::agent_session::AgentSession;
use kiana_session_core::work_protocol::{
    envelope::Frame,
    errors::{ErrorCode, ProtocolError},
    sanitize::{sanitize_multiline_text, sanitize_text},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::v3_control::Connection;
use crate::v3_control::dispatcher::error_frame;
use crate::v3_control::traits::{ProtocolResult, wire_error};

use super::LocalControl;

pub(super) const GET: &str = "session.planning.get";
pub(super) const UPDATE: &str = "session.planning.update";
const MAX_DOCUMENT_BYTES: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    session_id: String,
    revision: u64,
    action: Action,
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Enter,
    Leave,
    AskOnly,
    EndAskOnly,
    Save,
}

pub(super) fn view(session: &AgentSession, ask_only: bool) -> Value {
    let plan = session.plan_for_review();
    let mode = session.permission_mode().map(|mode| mode.as_str());
    let setting = session.settings_manager().get_planning_settings().plan_mode;
    let content = plan.content.filter(|_| plan.plan_mode).or_else(|| {
        if !plan.plan_mode || plan.steps.is_empty() {
            return None;
        }
        let mut markdown = "# Plan\n\n".to_owned();
        for (index, step) in plan.steps.iter().enumerate() {
            use std::fmt::Write;
            let _ = writeln!(markdown, "{}. {}", index + 1, step.step);
            if markdown.len() > MAX_DOCUMENT_BYTES {
                break;
            }
        }
        Some(markdown)
    });
    let document = content.as_deref().map(|text| {
        let safe = sanitize_multiline_text(text, &[]);
        let truncated = safe.len() > MAX_DOCUMENT_BYTES;
        let editable = safe == text && !truncated;
        let end = safe.floor_char_boundary(MAX_DOCUMENT_BYTES.min(safe.len()));
        json!({"text": &safe[..end], "editable": editable, "truncated": truncated})
    });
    let steps = plan
        .steps
        .iter()
        .map(|step| {
            json!({
                "text": sanitize_text(&step.step, &[]),
                "status": step.status.as_str(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "permission": mode,
        "mode": if plan.plan_mode { "plan" } else if ask_only { "ask_only" } else { "normal" },
        "revision": plan.revision,
        "available": setting != PlanMode::Off && mode != Some("bypass") && !ask_only,
        "can_leave_plan": plan.plan_mode && setting != PlanMode::Strict,
        "can_start_ask_only": mode.is_some_and(|mode| mode != "read-only" && mode != "bypass") && !plan.plan_mode && !ask_only,
        "document": document,
        "steps": steps,
    })
}

impl LocalControl {
    pub(super) async fn planning_rpc(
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
        if frame["method"] == GET {
            if frame["params"]["session_id"] != self.session.session_id() {
                return error_frame(id, wire_error(ErrorCode::NotFound));
            }
            let ask_only = crate::lock_unpoisoned(&self.ask_only).is_some();
            return json!({"id": id, "result": view(&self.session, ask_only)});
        }
        let _focus = tokio::select! {
            biased;
            () = cancel.cancelled() => return error_frame(id, wire_error(ErrorCode::Invalid)),
            () = client.cancellation().cancelled() => return error_frame(id, wire_error(ErrorCode::TokenInvalid)),
            writer = self.focus_writer.lock() => writer,
        };
        let result = serde_json::from_value(frame["params"].clone())
            .map_err(|_| wire_error(ErrorCode::InvalidParams))
            .and_then(|request| self.update_planning(request));
        match result {
            Ok(value) => json!({"id": id, "result": value}),
            Err(error) => error_frame(id, error),
        }
    }

    fn update_planning(&self, request: Update) -> ProtocolResult<Value> {
        let session = &self.session;
        let mut ask_only = crate::lock_unpoisoned(&self.ask_only);
        let plan = view(session, ask_only.is_some());
        if request.session_id != session.session_id()
            || plan["revision"].as_u64() != Some(request.revision)
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        if self.active_turn_id().is_some() || !session.is_idle() {
            return Err(wire_error(ErrorCode::SessionBusy));
        }
        let change = match (request.action, request.content) {
            (Action::Enter, None) if plan["available"] == true => session.enter_plan_mode(),
            (Action::Leave, None) if plan["can_leave_plan"] == true => {
                session.leave_plan_mode_off()
            }
            (Action::AskOnly, None) if plan["can_start_ask_only"] == true => {
                *ask_only = session.permission_mode().map(|mode| mode.as_str());
                session.set_permission_mode("read-only".parse().expect("known mode"));
                Ok(())
            }
            (Action::EndAskOnly, None)
                if plan["mode"] == "ask_only" && plan["permission"] == "read-only" =>
            {
                let previous = ask_only
                    .take()
                    .expect("ask-only mode has a previous setting");
                session.set_permission_mode(previous.parse().expect("known mode"));
                Ok(())
            }
            (Action::Save, Some(content))
                if plan["mode"] == "plan"
                    && plan["document"]["editable"] != false
                    && !content.trim().is_empty()
                    && content.len() <= MAX_DOCUMENT_BYTES =>
            {
                session
                    .save_reviewed_plan(request.revision, content)
                    .map(|_| ())
            }
            _ => return Err(wire_error(ErrorCode::InvalidParams)),
        };
        change.map_err(|error| {
            ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"reason": sanitize_text(&error.to_string(), &[])}),
            )
        })?;
        Ok(view(session, ask_only.is_some()))
    }
}
