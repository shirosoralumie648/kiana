//! 把当前回合投影为模型请求，打开响应流并将增量转为 Agent 事件。
//! 连接和读取期间均可中断，已接收的部分响应由中断消息保留。

use futures::FutureExt;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, AssistantRole, Context, Message, ModelThinkingLevel,
    StopReason, ToolChoice, TranscriptContext, UserContent, UserMessage, UserRole,
};
use kiana_ai::utils::identity::merge_client_identity;
use kiana_ai::utils::transcript::normalize_owned_context;
use tokio_util::sync::CancellationToken;

use super::run_control::RunControl;
use super::{AgentEventSink, AgentLoopError, ai_level_to_model, now_unix_ms};
use crate::budget::BudgetStopReason;
use crate::identity::default_agent_identity;
use crate::types::{AgentContext, AgentEvent, AgentLoopConfig, AgentMessage, StreamFn};

pub(super) enum ResponseMode<'a> {
    Regular(Option<BudgetStopReason>),
    Continue(&'a AssistantMessage),
}

pub(super) async fn stream_assistant_response(
    context: &mut AgentContext,
    config: &AgentLoopConfig,
    control: &RunControl,
    emit: &AgentEventSink,
    stream_fn: &StreamFn,
    mode: ResponseMode<'_>,
    mut reminders: Vec<String>,
) -> Result<AssistantMessage, AgentLoopError> {
    let (final_turn, previous) = match mode {
        ResponseMode::Regular(reason) => (reason, None),
        ResponseMode::Continue(message) => {
            reminders.push(super::continuation::REMINDER.to_owned());
            (None, Some(message))
        }
    };
    let signal = control.signal.clone();
    let llm_context = project_request_context(
        context,
        config,
        signal.clone(),
        reminders,
        previous.is_some(),
    )
    .await;
    let mut draft = None;
    let result = match control
        .interruptible(open_stream(
            llm_context,
            config,
            control,
            stream_fn,
            final_turn.is_some(),
            previous,
        ))
        .await
    {
        Ok(Ok(response)) => {
            read_stream(
                response,
                context,
                control,
                emit,
                &mut draft,
                previous.is_some(),
            )
            .await
        }
        Ok(Err(error)) => Err(error),
        Err(reason) => Ok(Err(reason)),
    };
    let started = draft.is_some();
    let mut message = match result {
        Ok(Ok(message)) => apply_stop_override(message, final_turn),
        Ok(Err(reason)) => interrupted_message(config, draft, reason),
        Err(error) if previous.is_some() => {
            let mut failed = interrupted_message(config, draft, StopReason::Error);
            failed.error_message = Some(error.to_string());
            failed
        }
        Err(error) => return Err(error),
    };
    if let Some(previous) = previous {
        super::continuation::finish(&mut message, previous);
    }
    message.thinking_level = Some(
        config
            .options
            .reasoning
            .map(ai_level_to_model)
            .unwrap_or(ModelThinkingLevel::Off),
    );
    let standard = AgentMessage::Standard(Message::Assistant(message.clone()));
    if started {
        if let Some(last) = context.messages.last_mut() {
            *last = standard.clone();
        }
    } else {
        context.messages.push(standard.clone());
        emit(AgentEvent::MessageStart {
            message: standard.clone(),
        })
        .await;
    }
    emit(AgentEvent::MessageEnd { message: standard }).await;
    Ok(message)
}

/// 把提醒包成写入会话历史的用户消息，后续请求只在其后追加。
pub(super) fn reminder_message(reminders: Vec<String>) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(format!(
            "<system-reminder>\n{}\n</system-reminder>",
            reminders.join("\n")
        )),
        timestamp: now_unix_ms(),
    }))
}

async fn project_request_context(
    context: &AgentContext,
    config: &AgentLoopConfig,
    signal: Option<CancellationToken>,
    reminders: Vec<String>,
    text_only: bool,
) -> TranscriptContext {
    let mut messages = context.messages.clone();
    if text_only {
        for message in &mut messages {
            if let AgentMessage::Standard(Message::System(system)) = message {
                system.tools_added = None;
                system.tools_removed = None;
            }
        }
    }
    if !reminders.is_empty() {
        messages.push(reminder_message(reminders));
    }
    // Hosts can attest the projected request inside transform_context. Include the reminder
    // in that snapshot so the provider receives exactly the messages the host authorized.
    if let Some(transform) = &config.transform_context {
        messages = transform(messages, signal).await;
    }
    normalize_owned_context(Context {
        system_prompt: None,
        messages: (config.convert_to_llm)(messages),
        tools: None,
    })
}

async fn open_stream(
    llm_context: TranscriptContext,
    config: &AgentLoopConfig,
    control: &RunControl,
    stream_fn: &StreamFn,
    final_turn: bool,
    previous: Option<&AssistantMessage>,
) -> Result<AssistantMessageEventStream, AgentLoopError> {
    if let Some(previous) = previous
        && !super::continuation::matches_request(previous, &config.model, &llm_context)
    {
        return Err(AgentLoopError::Ai(Box::new(kiana_ai::AiError::new(
            kiana_ai::AiErrorKind::Other,
            "续写上下文已变化，请手动输入“继续”。",
        ))));
    }
    let resolved_api_key = match &config.get_api_key {
        Some(get_api_key) => get_api_key(config.model.provider.clone())
            .await
            .filter(|key| !key.is_empty()),
        None => None,
    }
    .or_else(|| config.options.base.api_key.clone());
    let mut options = config.options.duplicate();
    options.base.api_key = resolved_api_key;
    options.base.identity = merge_client_identity([
        Some(default_agent_identity()),
        config.options.base.identity.clone(),
    ]);
    options.base.signal = control.signal.clone();
    options.base.retry_deadline = control.deadline;
    if previous.is_some() {
        restrict_text_continuation(&mut options);
    } else if final_turn {
        options.tool_choice = Some(ToolChoice::None);
    }
    stream_fn(config.model.clone(), llm_context, Some(options))
        .await
        .map_err(|error| AgentLoopError::Ai(Box::new(error)))
}

async fn read_stream(
    response: AssistantMessageEventStream,
    context: &mut AgentContext,
    control: &RunControl,
    emit: &AgentEventSink,
    draft: &mut Option<AssistantMessage>,
    buffer_text: bool,
) -> Result<Result<AssistantMessage, StopReason>, AgentLoopError> {
    let interruption = control.interruption();
    tokio::pin!(interruption);
    loop {
        let event = tokio::select! {
            biased;
            reason = &mut interruption => {
                // A provider result that settled before cancellation still owns the actual usage.
                return match response.result().now_or_never() {
                    Some(result) => Ok(Ok(result?)),
                    None => Ok(Err(reason)),
                };
            }
            event = response.recv() => event,
        };
        match event {
            Some(AssistantMessageEvent::Start { partial }) => {
                let partial = *partial;
                let message = AgentMessage::Standard(Message::Assistant(partial.clone()));
                context.messages.push(message.clone());
                *draft = Some(partial);
                emit(AgentEvent::MessageStart { message }).await;
            }
            Some(AssistantMessageEvent::Done { .. } | AssistantMessageEvent::Error { .. })
            | None => {
                // A settled result keeps its real usage, including when cancellation arrives
                // while finishing a provider event. Streams closed without a result can be interrupted.
                return tokio::select! {
                    biased;
                    result = response.result() => Ok(Ok(result?)),
                    reason = &mut interruption => Ok(Err(reason)),
                };
            }
            Some(event) => {
                if let Some(partial) = event.partial().filter(|_| draft.is_some()) {
                    *draft = Some(partial.clone());
                    if buffer_text {
                        // Do not display a repeated prefix until its overlap is known.
                        continue;
                    }
                    let message = AgentMessage::Standard(Message::Assistant(partial.clone()));
                    if let Some(last) = context.messages.last_mut() {
                        *last = message.clone();
                    }
                    emit(AgentEvent::MessageUpdate {
                        message,
                        assistant_message_event: event,
                    })
                    .await;
                }
            }
        }
    }
}

fn interrupted_message(
    config: &AgentLoopConfig,
    draft: Option<AssistantMessage>,
    reason: StopReason,
) -> AssistantMessage {
    let mut message = draft.unwrap_or_default();
    message.role = AssistantRole::Assistant;
    message.api = config.model.api.clone();
    message.provider = config.model.provider.clone();
    message.model = config.model.id.clone();
    message.stop_reason = reason;
    message.raw_stop_reason =
        (reason == StopReason::TimeCapped).then(|| BudgetStopReason::TimeCapped.as_str().into());
    message.error_message = (reason == StopReason::Aborted).then(|| "Request aborted".into());
    if message.timestamp == 0 {
        message.timestamp = now_unix_ms();
    }
    message
}

fn apply_stop_override(
    mut message: AssistantMessage,
    reason: Option<BudgetStopReason>,
) -> AssistantMessage {
    if let Some(reason) = reason
        && !matches!(
            message.stop_reason,
            StopReason::Error | StopReason::Aborted | StopReason::Pending
        )
    {
        message.stop_reason = reason.stop_reason();
        message.raw_stop_reason = Some(reason.as_str().into());
    }
    message
}

fn restrict_text_continuation(options: &mut kiana_ai::types::SimpleStreamOptions) {
    options.base.max_retries = Some(0);
    options.base.extra.insert("webSearch".into(), false.into());
    options.tool_choice = Some(ToolChoice::None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_only_options_apply_just_to_the_extra_request() {
        let mut original = kiana_ai::types::SimpleStreamOptions::default();
        original.base.max_retries = Some(3);
        original.base.extra.insert("webSearch".into(), true.into());
        let mut request = original.duplicate();
        restrict_text_continuation(&mut request);
        assert_eq!(request.base.max_retries, Some(0));
        assert!(matches!(request.tool_choice, Some(ToolChoice::None)));
        assert_eq!(request.base.extra["webSearch"], false);
        assert_eq!(original.base.max_retries, Some(3));
        assert!(original.tool_choice.is_none());
        assert_eq!(original.base.extra["webSearch"], true);
    }
}
