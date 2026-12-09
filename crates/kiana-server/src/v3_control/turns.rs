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
    commands::{PromptAccepted, PromptAttachment, SessionPrompt},
    errors::ErrorCode,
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

impl LiveTurns {
    pub(super) fn prompt(
        &self,
        session: AgentSession,
        prompt: SessionPrompt,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> ProtocolResult<Mutation<Value>> {
        let images = prompt_images(prompt.attachments)?;
        if images.is_none() && prompt.text.trim().is_empty() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        check_cancelled(context.cancellation)?;
        check_cancelled(&self.shutdown)?;
        let turn = ActiveTurn {
            id: context.trace_id.into(),
            session_id: session.session_id(),
            cancel: self.shutdown.child_token(),
        };
        let turn_id = turn.id.clone();
        let session_id = turn.session_id.clone();
        let cancel = turn.cancel.clone();
        {
            let mut active = crate::lock_unpoisoned(&self.active);
            if active.is_some() || !session.is_idle() {
                return Err(wire_error(ErrorCode::SessionBusy));
            }
            *active = Some(turn);
        }
        let reservation = Reservation(Arc::clone(&self.active));
        let accepted_seq = fanout.publish(
            session_fact(
                "run.accepted",
                json!({"session_id": session_id, "turn_id": turn_id}),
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
            let options = PromptOptions {
                images,
                source: Some(InputSource::Rpc),
                ..Default::default()
            };
            if let Err(error) = drive_prompt(&session, prompt.text, options, &cancel).await {
                let failure = json!({"session_id": session_id, "turn_id": turn_id,
                    "accepted_seq": accepted_seq, "error": {"code": failure_code(&error)}});
                if let Err(publish_error) = fanout.publish(
                    session_fact("run.failed", failure),
                    "srv",
                    &turn_id,
                    clock.now_ms(),
                ) {
                    crate::logging::stderr_line(format_args!(
                        "v3 run.failed: {}",
                        publish_error.code
                    ));
                }
            }
        });
        Ok(Mutation::unchanged(accepted))
    }

    pub(super) fn interrupt(
        &self,
        session: AgentSession,
        context: &RequestContext<'_>,
        fanout: &Fanout,
    ) -> ProtocolResult<Mutation<Value>> {
        let session_id = session.session_id();
        let active = crate::lock_unpoisoned(&self.active);
        let turn = active.as_ref().filter(|turn| turn.session_id == session_id);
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
