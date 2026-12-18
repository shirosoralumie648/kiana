//! Tracks active v3 prompt turns and translates their completion into session facts.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use kiana_ai::types::ImageContent;
use kiana_ext_api::events::InputSource;
use kiana_session::agent_session::{
    AgentSession, AgentSessionError, AgentSessionEvent, AgentSessionUnsubscribe, PromptOptions,
};
use kiana_session_core::work_protocol::{
    commands::{
        ConversationScope, PromptAccepted, PromptAttachment, SessionCompacted, SessionInterrupt,
        SessionPrompt,
    },
    errors::{ErrorCode, ProtocolError},
    partitions::HandoffPacket,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    dispatcher::value,
    fanout::Fanout,
    traits::{Clock, Fact, Mutation, ProtocolResult, RequestContext, check_cancelled, wire_error},
};

#[derive(Default)]
pub(super) struct LiveTurns {
    pub shutdown: CancellationToken,
    active: Arc<Mutex<Option<ActiveTurn>>>,
}

#[derive(Clone)]
struct ActiveTurn {
    id: String,
    session_id: String,
    cancel: CancellationToken,
}

struct Reservation(Arc<Mutex<Option<ActiveTurn>>>);

impl Drop for Reservation {
    fn drop(&mut self) {
        crate::lock_unpoisoned(&self.0).take();
    }
}

pub(super) enum PromptBuiltin<'a> {
    Compact(Option<&'a str>),
    Handoff(Option<&'a str>),
}

impl<'a> PromptBuiltin<'a> {
    pub(super) fn parse(text: &'a str) -> Option<Self> {
        let text = text.trim();
        let (command, tail) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let tail = Some(tail.trim()).filter(|tail| !tail.is_empty());
        match command {
            "/compact" => Some(Self::Compact(tail)),
            "/handoff" => Some(Self::Handoff(tail)),
            _ => None,
        }
    }
}

impl LiveTurns {
    pub(super) fn active_id(&self) -> Option<String> {
        crate::lock_unpoisoned(&self.active)
            .as_ref()
            .map(|turn| turn.id.clone())
    }

    pub(super) async fn validate_recipient(
        session: &AgentSession,
        prompt: &SessionPrompt,
    ) -> ProtocolResult<()> {
        if let Some(expected) = &prompt.expected_scope {
            let current = if session.on_pm_home() {
                ConversationScope::PmHome
            } else if let Some(uid) = session
                .work_engine()
                .active_work_uid()
                .await
                .map_err(|_| wire_error(ErrorCode::Conflict))?
            {
                ConversationScope::Work { work_uid: uid.0 }
            } else {
                ConversationScope::Agent
            };
            if &current != expected {
                return Err(ProtocolError::with_data(
                    ErrorCode::Conflict,
                    json!({
                        "reason": "conversation_changed", "current": current
                    }),
                ));
            }
            // Resolve before reserving a turn. A navigation request
            // does not authorize work under the old focus lease.
            if let Some(target) =
                session
                    .pm_navigation_target(&prompt.text)
                    .await
                    .map_err(|_| {
                        ProtocolError::with_data(
                            ErrorCode::InvalidParams,
                            json!({"reason":"work_target_unresolved"}),
                        )
                    })?
            {
                return Err(ProtocolError::with_data(
                    ErrorCode::Conflict,
                    json!({"reason":"work_navigation_required","target":target}),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn prompt(
        &self,
        session: AgentSession,
        prompt: SessionPrompt,
        handoff: Option<HandoffPacket>,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> ProtocolResult<Mutation<Value>> {
        let builtin = PromptBuiltin::parse(&prompt.text).is_some();
        if builtin && !prompt.attachments.is_empty() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        if !builtin && let Some(error) = session.unknown_user_command(&prompt.text) {
            return Err(ProtocolError::with_data(
                ErrorCode::InvalidParams,
                json!({
                    "reason": "unknown_command",
                    "suggestions": error.suggestions,
                }),
            ));
        }
        let images = prompt_images(prompt.attachments)?;
        if images.is_none() && prompt.text.trim().is_empty() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        check_cancelled(context.cancellation)?;
        check_cancelled(&self.shutdown)?;
        let (turn, reservation) = self.reserve(&session, context.trace_id)?;
        let scope = prompt
            .expected_scope
            .or_else(|| session.marked_conversation());
        let ActiveTurn {
            id: turn_id,
            session_id,
            cancel,
        } = turn;
        let accepted_seq = fanout.publish(
            session_fact(
                "run.accepted",
                json!({"session_id": session_id, "turn_id": turn_id, "conversation_scope": scope}),
            ),
            &format!("client:{}", context.client_id),
            context.trace_id,
            context.now_ms,
        )?;
        let accepted = value(PromptAccepted {
            turn_id: turn_id.clone(),
            accepted_seq,
            server_time_ms: context.now_ms,
            trace_id: turn_id.clone(),
        })?;
        let fanout = Arc::clone(fanout);
        tokio::task::spawn_local(async move {
            let _reservation = reservation;
            let settled = Arc::new(AtomicBool::new(false));
            let _listener = Listener(session.subscribe(Arc::new({
                let settled = Arc::clone(&settled);
                move |event| {
                    if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
                        settled.store(true, Ordering::Release);
                    }
                }
            })));
            let options = PromptOptions {
                images,
                source: Some(InputSource::Rpc),
                ..Default::default()
            };
            let outcome = match drive_turn(&session, prompt.text, options, handoff, &cancel).await {
                Ok(Some(result)) => Some(("run.finished", json!({"result": result}))),
                Ok(None) => None,
                Err(code) => Some(("run.failed", json!({"error": {"code": code}}))),
            };
            let publish = |kind, mut payload: Value| {
                payload["session_id"] = json!(session_id);
                payload["turn_id"] = json!(turn_id);
                payload["accepted_seq"] = json!(accepted_seq);
                payload["conversation_scope"] = json!(scope);
                if let Err(error) =
                    fanout.publish(session_fact(kind, payload), "srv", &turn_id, clock.now_ms())
                {
                    crate::logging::stderr_line(format_args!("v3 {kind}: {}", error.code));
                }
            };
            if let Some((kind, payload)) = outcome {
                publish(kind, payload);
            }
            // A cancellation before AgentStart has no session terminal event.
            // Still release clients waiting on the accepted turn exactly once.
            if !settled.load(Ordering::Acquire) && (builtin || cancel.is_cancelled()) {
                publish("run.settled", json!({"aborted": cancel.is_cancelled()}));
            }
        });
        Ok(Mutation::unchanged(accepted))
    }

    pub(super) async fn compact(
        &self,
        session: AgentSession,
        custom_instructions: Option<String>,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        check_cancelled(context.cancellation)?;
        check_cancelled(&self.shutdown)?;
        let (turn, _reservation) = self.reserve(&session, context.trace_id)?;
        let compact = drive_compact(&session, custom_instructions, &turn.cancel);
        tokio::pin!(compact);
        let result = tokio::select! {
            result = &mut compact => result,
            () = context.cancellation.cancelled() => {
                turn.cancel.cancel();
                compact.await
            }
        };
        let result = result.map_err(compaction_error)?;
        Ok(Mutation::unchanged(value(result)?))
    }

    fn reserve(
        &self,
        session: &AgentSession,
        id: &str,
    ) -> ProtocolResult<(ActiveTurn, Reservation)> {
        let mut active = crate::lock_unpoisoned(&self.active);
        if active.is_some() || !session.is_idle() {
            return Err(wire_error(ErrorCode::SessionBusy));
        }
        let turn = ActiveTurn {
            id: id.into(),
            session_id: session.session_id(),
            cancel: self.shutdown.child_token(),
        };
        *active = Some(turn.clone());
        Ok((turn, Reservation(Arc::clone(&self.active))))
    }

    pub(super) fn interrupt(
        &self,
        session: AgentSession,
        request: SessionInterrupt,
        context: &RequestContext<'_>,
        fanout: &Fanout,
    ) -> ProtocolResult<Mutation<Value>> {
        let session_id = session.session_id();
        let active = crate::lock_unpoisoned(&self.active);
        let turn = active.as_ref().filter(|turn| turn.session_id == session_id);
        if request
            .expected_turn_id
            .as_deref()
            .is_some_and(|id| turn.map(|turn| turn.id.as_str()) != Some(id))
            || request
                .expected_scope
                .as_ref()
                .is_some_and(|scope| session.marked_conversation().as_ref() != Some(scope))
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        let interrupt_seq = fanout.publish(
            session_fact(
                "run.interrupt_requested",
                json!({
                    "session_id": session_id, "turn_id": turn.map(|turn| &turn.id),
                }),
            ),
            &format!("client:{}", context.client_id),
            context.trace_id,
            context.now_ms,
        )?;
        if let Some(turn) = turn {
            turn.cancel.cancel();
        }
        drop(active);
        session.request_abort();
        Ok(Mutation::unchanged(json!({"interrupt_seq": interrupt_seq})))
    }
}

struct Listener(AgentSessionUnsubscribe);

impl Drop for Listener {
    fn drop(&mut self) {
        (self.0)();
    }
}

async fn drive_turn(
    session: &AgentSession,
    text: String,
    options: PromptOptions,
    handoff: Option<HandoffPacket>,
    cancel: &CancellationToken,
) -> Result<Option<Value>, &'static str> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    match PromptBuiltin::parse(&text) {
        Some(PromptBuiltin::Compact(instructions)) => {
            let result = drive_compact(session, instructions.map(str::to_owned), cancel)
                .await
                .map_err(|error| compaction_failure(&error))?;
            value(result).map(Some).map_err(|_| "compaction_failed")
        }
        Some(PromptBuiltin::Handoff(_)) => handoff
            .map(|handoff| json!({"handoff": handoff}))
            .map(Some)
            .ok_or("handoff_incomplete"),
        None => drive_prompt(session, text, options, cancel)
            .await
            .map(|()| None)
            .map_err(|error| failure_code(&error)),
    }
}

async fn drive_compact(
    session: &AgentSession,
    instructions: Option<String>,
    cancel: &CancellationToken,
) -> Result<SessionCompacted, AgentSessionError> {
    if cancel.is_cancelled() {
        return Err(AgentSessionError::CompactionCancelled);
    }
    let compact = session.compact(instructions);
    tokio::pin!(compact);
    let result = tokio::select! {
        biased;
        result = &mut compact => result,
        () = cancel.cancelled() => {
            session.abort_compaction();
            compact.await
        }
    }?;
    Ok(SessionCompacted {
        summary: result.summary,
        tokens_before: result.tokens_before,
        estimated_tokens_after: result.estimated_tokens_after,
    })
}

fn compaction_error(error: AgentSessionError) -> ProtocolError {
    let code = match error {
        AgentSessionError::NothingToCompact | AgentSessionError::AlreadyCompacted => {
            ErrorCode::Conflict
        }
        AgentSessionError::CompactionInProgress => ErrorCode::SessionBusy,
        _ => ErrorCode::Invalid,
    };
    ProtocolError::with_data(code, json!({"reason": compaction_failure(&error)}))
}

fn compaction_failure(error: &AgentSessionError) -> &'static str {
    match error {
        AgentSessionError::NothingToCompact => "nothing_to_compact",
        AgentSessionError::AlreadyCompacted => "already_compacted",
        AgentSessionError::CompactionCancelled => "compaction_cancelled",
        AgentSessionError::CompactionFailed { .. } => "compaction_failed",
        _ => failure_code(error),
    }
}

async fn drive_prompt(
    session: &AgentSession,
    text: String,
    options: PromptOptions,
    cancel: &CancellationToken,
) -> Result<(), AgentSessionError> {
    if cancel.is_cancelled() {
        return Ok(());
    }
    let started = Arc::new(AtomicBool::new(false));
    let _listener = Listener(session.subscribe(Arc::new({
        let session = session.clone();
        let started = Arc::clone(&started);
        let cancel = cancel.clone();
        move |event| {
            if matches!(event, AgentSessionEvent::AgentStart) {
                started.store(true, Ordering::Relaxed);
                // A cancellation during session preparation can precede the agent's own token.
                if cancel.is_cancelled() {
                    session.request_abort();
                }
            }
        }
    })));
    let prompt = session.prompt(text, options);
    tokio::pin!(prompt);
    tokio::select! {
        biased;
        () = cancel.cancelled() => {
            // Keep driving a started session through its normal cleanup and durable run receipt.
            if !session.is_idle() || started.load(Ordering::Relaxed) {
                session.request_abort();
                prompt.await?;
            }
            Ok(())
        }
        result = &mut prompt => result,
    }
}

fn session_fact(event_type: &'static str, payload: Value) -> Fact {
    Fact {
        event_type,
        work: None,
        payload,
    }
}

fn failure_code(error: &AgentSessionError) -> &'static str {
    match error {
        AgentSessionError::NoModelSelected => "no_model_selected",
        AgentSessionError::NoApiKey { .. } | AgentSessionError::AuthenticationFailed { .. } => {
            "authentication_failed"
        }
        AgentSessionError::CompactionInProgress | AgentSessionError::StreamingBehaviorRequired => {
            "session_busy"
        }
        AgentSessionError::ContextScope(_) => "context_scope",
        _ => "prompt_failed",
    }
}

fn prompt_images(attachments: Vec<PromptAttachment>) -> ProtocolResult<Option<Vec<ImageContent>>> {
    if attachments.is_empty() {
        return Ok(None);
    }
    attachments
        .into_iter()
        .map(prompt_image)
        .collect::<ProtocolResult<_>>()
        .map(Some)
}

fn prompt_image(attachment: PromptAttachment) -> ProtocolResult<ImageContent> {
    let invalid = || wire_error(ErrorCode::InvalidParams);
    let mime_type = attachment.media_type;
    let valid_mime = mime_type.strip_prefix("image/").is_some_and(|subtype| {
        !subtype.is_empty()
            && subtype
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
    });
    if !valid_mime {
        return Err(invalid());
    }
    // Only inline data is resolved here. A wire reference cannot read a local file or fetch a URL.
    let (metadata, data) = attachment
        .attachment_ref
        .split_once(',')
        .ok_or_else(invalid)?;
    let matches_mime = metadata
        .strip_prefix("data:")
        .and_then(|value| value.strip_suffix(";base64"))
        == Some(&mime_type);
    let digits = data.trim_end_matches('=');
    if !matches_mime
        || digits.is_empty()
        || !data.len().is_multiple_of(4)
        || data.len() - digits.len() > 2
        || !digits
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/".contains(&byte))
    {
        return Err(invalid());
    }
    Ok(ImageContent {
        data: data.into(),
        mime_type,
        ..Default::default()
    })
}
