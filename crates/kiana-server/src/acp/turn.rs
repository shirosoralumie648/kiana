//! Drives one ACP prompt and maps agent completion to the wire stop reason.

use std::{
    cell::Cell,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{Error, Responder, Result};
use agent_client_protocol_schema::v1::StopReason;
use kiana_ai::types::StopReason as KianaStop;
use kiana_session::agent_session::{AgentSession, AgentSessionEvent};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    projection::{MessageProjection, Publisher},
    wire::Turn,
};

pub(super) async fn run_turn(
    agent: AgentSession,
    publisher: Arc<Publisher>,
    turn: Turn,
    cancel: CancellationToken,
    response: Option<Responder>,
) -> Result<()> {
    agent.begin_invocation();
    let unsubscribe = agent.subscribe(Arc::new({
        let publisher = publisher.clone();
        let state = Mutex::new(MessageProjection::default());
        let cancel = cancel.clone();
        let agent = agent.clone();
        move |event| {
            if matches!(event, AgentSessionEvent::AgentStart) && cancel.is_cancelled() {
                agent.request_abort();
            }
            let _ = publisher.event(&agent, &mut crate::lock_unpoisoned(&state), event);
        }
    }));
    let result = drive_turn(&agent, turn, &cancel).await.and_then(|()| {
        if agent.last_invocation_stop_reason() == Some(KianaStop::Error) {
            let detail = agent
                .messages()
                .iter()
                .rev()
                .find_map(|message| message.as_assistant())
                .and_then(|assistant| assistant.error_message.clone())
                .unwrap_or_else(|| "model turn failed".to_string());
            return Err(Error::internal_error().data(detail));
        }
        Ok(())
    });
    unsubscribe();
    let outcome = stop_reason(&agent, cancel.is_cancelled());
    match response {
        Some(response) if cancel.is_cancelled() => response.respond(json!({"stopReason": outcome})),
        Some(response) => {
            response.respond_with_result(result.map(|()| json!({"stopReason": outcome})))
        }
        None => publisher.state(
            "idle",
            Some(if cancel.is_cancelled() {
                "cancelled"
            } else if result.is_err() {
                "error"
            } else {
                match outcome {
                    StopReason::MaxTokens => "max_tokens",
                    StopReason::MaxTurnRequests => "max_turn_requests",
                    StopReason::Refusal => "refusal",
                    StopReason::Cancelled => "cancelled",
                    _ => "end_turn",
                }
            }),
        ),
    }
}

async fn drive_turn(agent: &AgentSession, turn: Turn, cancel: &CancellationToken) -> Result<()> {
    let started = Cell::new(false);
    let prompt = async {
        started.set(true);
        agent.prompt(turn.text, turn.options).await
    };
    tokio::pin!(prompt);
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            agent.request_abort();
            if !started.get() {
                return Ok(());
            }
            prompt.await
        }
        result = &mut prompt => result,
    };
    result.map_err(|error| Error::internal_error().data(error.to_string()))
}

fn stop_reason(agent: &AgentSession, cancelled: bool) -> StopReason {
    if cancelled {
        return StopReason::Cancelled;
    }
    match agent.last_invocation_stop_reason() {
        Some(KianaStop::Aborted) => StopReason::Cancelled,
        Some(KianaStop::Length | KianaStop::TokenCapped) => StopReason::MaxTokens,
        Some(KianaStop::TurnCapped) => StopReason::MaxTurnRequests,
        _ if agent.permission_interrupted() => StopReason::Refusal,
        _ => StopReason::EndTurn,
    }
}
