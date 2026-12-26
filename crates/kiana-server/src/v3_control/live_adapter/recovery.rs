//! Explicit chat interruption recovery and the `foreground.snapshot` projection.
use std::sync::Arc;

use kiana_session::agent_session::{AgentSession, interrupted_continuation_prompt};
use kiana_session_core::work_protocol::{
    commands::{SessionPrompt, SessionRecover, SessionRecoverResult},
    envelope::Request,
    errors::ErrorCode,
};
use serde_json::{Value, json};

use super::LiveAdapter;
use crate::v3_control::{
    dispatcher::{params, value},
    fanout::Fanout,
    traits::{Mutation, ProtocolResult, RequestContext, wire_error},
    turns::LiveTurns,
};

pub(super) fn interruption_projection(session: &AgentSession) -> Value {
    if session.durable_work_store().is_some() {
        return Value::Null;
    }
    let Some(task) = session.interrupted_task() else {
        return Value::Null;
    };
    let partial = session
        .interrupted_partial(&task)
        .map(|text| text.chars().take(2048).collect::<String>());
    let steps: Vec<Value> = task
        .steps
        .iter()
        .take(20)
        .map(|s| json!({"tool": s.tool, "state": s.state.as_str(), "summary": s.summary}))
        .collect();
    json!({
        "v": 1,
        "last_message": task.last_message,
        "user_id": task.user_id,
        "original": task.original,
        "has_images": task.has_images,
        "partial": partial,
        "steps": steps,
    })
}

impl LiveAdapter {
    pub(super) async fn recover_command(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
    ) -> ProtocolResult<Mutation<Value>> {
        let req: SessionRecover = params(request)?;
        if !matches!(req.action.as_str(), "continue" | "discard" | "restart")
            || req.expected_last_message.trim().is_empty()
            || req.idempotency_key.trim().is_empty()
        {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let session = self.session()?;
        if session.durable_work_store().is_some() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        if req.session_id != session.session_id() {
            return Err(wire_error(ErrorCode::NotFound));
        }
        if self.turns.active_id().is_some() || session.is_streaming() {
            return Err(wire_error(ErrorCode::SessionBusy));
        }

        match req.action.as_str() {
            "discard" => {
                let Some(task) = session.interrupted_task() else {
                    return Ok(Mutation::unchanged(value(SessionRecoverResult {
                        accepted: true,
                        action: "discard".into(),
                        has_images: false,
                        applied: false,
                        turn_id: None,
                        draft: None,
                        last_message: None,
                    })?));
                };
                if task.last_message != req.expected_last_message {
                    return Err(wire_error(ErrorCode::Conflict));
                }
                session
                    .dismiss_interrupted_task(&task)
                    .map_err(|_| wire_error(ErrorCode::Conflict))?;
                Ok(Mutation::unchanged(value(SessionRecoverResult {
                    accepted: true,
                    action: "discard".into(),
                    has_images: task.has_images,
                    applied: true,
                    turn_id: None,
                    draft: None,
                    last_message: Some(task.last_message),
                })?))
            }
            "restart" => {
                let Some(task) = session.interrupted_task() else {
                    return Err(wire_error(ErrorCode::Conflict));
                };
                if task.last_message != req.expected_last_message {
                    return Err(wire_error(ErrorCode::Conflict));
                }
                session
                    .restart_interrupted_task(&task)
                    .map_err(|_| wire_error(ErrorCode::Conflict))?;
                Ok(Mutation::unchanged(value(SessionRecoverResult {
                    accepted: true,
                    action: "restart".into(),
                    has_images: task.has_images,
                    applied: true,
                    turn_id: None,
                    draft: Some(task.original),
                    last_message: Some(task.last_message),
                })?))
            }
            _ => self.recover_continue(session, req, context, fanout).await,
        }
    }

    async fn recover_continue(
        &self,
        session: AgentSession,
        req: SessionRecover,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
    ) -> ProtocolResult<Mutation<Value>> {
        let Some(task) = session.interrupted_task() else {
            return Err(wire_error(ErrorCode::Conflict));
        };
        if task.last_message != req.expected_last_message {
            return Err(wire_error(ErrorCode::Conflict));
        }
        session
            .prepare_interrupted_task(&task)
            .map_err(|_| wire_error(ErrorCode::Conflict))?;
        let prompt = SessionPrompt {
            session_id: Some(req.session_id),
            expected_scope: None,
            text: interrupted_continuation_prompt(&task),
            attachments: Vec::new(),
            expected_focus_epoch: req.expected_focus_epoch,
            idempotency_key: req.idempotency_key,
        };
        if let Err(error) = LiveTurns::validate_recipient(&session, &prompt).await {
            session.clear_interruption_guard();
            return Err(error);
        }
        match self.turns.prompt(
            session.clone(),
            prompt,
            None,
            context,
            fanout,
            Arc::clone(&self.clock),
        ) {
            Ok(mutation) => {
                let turn_id = mutation
                    .result
                    .get("turn_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Ok(Mutation {
                    result: value(SessionRecoverResult {
                        accepted: true,
                        action: "continue".into(),
                        has_images: task.has_images,
                        applied: true,
                        turn_id,
                        draft: None,
                        last_message: Some(task.last_message),
                    })?,
                    fact: mutation.fact,
                })
            }
            Err(error) => {
                session.clear_interruption_guard();
                Err(error)
            }
        }
    }
}
