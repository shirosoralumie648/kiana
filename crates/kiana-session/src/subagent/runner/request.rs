//! Worker request projection and retry. Retries happen before a response is exposed
//! to the agent loop, so a previously dispatched tool is never replayed.

use std::time::Duration;

use futures::FutureExt;
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::request_policy::{
    ProviderErrorClass, TypedProviderError, classify_provider_error_with_typed,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessageEvent, Context, Message, Model, SimpleStreamOptions,
    StopReason, TextContent, TextKind, TranscriptContext, Usage, UserContent, UserContentBlock,
};
use kiana_ai::{AiError, AiErrorKind};
use kiana_core::locale::OutputLanguage;
use kiana_session_core::compaction::estimate_tokens;
use tokio_util::sync::CancellationToken;

const RETRY_LIMIT: u32 = 2;
const INITIAL_BACKOFF: Duration = Duration::from_millis(200);

type RunControl = std::sync::Arc<crate::work_engine::control::RuntimeControl>;

pub(super) fn resilient_stream(
    inner: StreamFn,
    output_language: Option<String>,
    control: Option<RunControl>,
    grant: Option<crate::background::closeout::TaskGrant>,
) -> StreamFn {
    std::sync::Arc::new(move |model, context, options| {
        let inner = inner.clone();
        let output_language = output_language.clone();
        Box::pin(send(
            inner,
            model,
            context,
            options,
            output_language,
            control.clone(),
            grant.clone(),
        ))
    })
}

#[allow(clippy::result_large_err)] // StreamFn carries the shared AiError type by value.
async fn send(
    inner: StreamFn,
    model: Model,
    mut context: TranscriptContext,
    options: Option<SimpleStreamOptions>,
    output_language: Option<String>,
    control: Option<RunControl>,
    grant: Option<crate::background::closeout::TaskGrant>,
) -> Result<AssistantMessageEventStream, AiError> {
    let cancel = options
        .as_ref()
        .and_then(|options| options.base.signal.as_ref())
        .cloned()
        .unwrap_or_default();
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let target = model.context_window.map(|window| {
        let reserve = options
            .as_ref()
            .and_then(|options| options.base.max_tokens)
            .unwrap_or(model.max_tokens.unwrap_or(window / 4));
        window.saturating_sub(reserve.min(window / 4)).max(1)
    });
    if let Some(target) = target
        && let Some(compacted) = compact(&context, target, output_language.as_deref())
    {
        context = compacted;
    }

    for attempt in 0..=RETRY_LIMIT {
        // An in-flight provider request may finish. Its tools and the next model
        // request both wait for Resume, including retry attempts.
        if let Some(control) = &control {
            drop(
                control
                    .wait_for_dispatch(Some(&cancel))
                    .await
                    .ok_or_else(cancelled)?,
            );
        }
        let mut request_options = options.as_ref().map(SimpleStreamOptions::duplicate);
        let request = async {
            if let Some(grant) = &grant {
                grant
                    .admit()
                    .map_err(|error| AiError::new(AiErrorKind::Other, error.to_string()))?;
                request_options
                    .get_or_insert_with(Default::default)
                    .base
                    .signal = Some(cancel.clone());
                return kiana_ai::http::with_model_dispatch(
                    std::sync::Arc::new(grant.clone()),
                    async { inner(model.clone(), context.clone(), request_options).await },
                )
                .await;
            }
            inner(model.clone(), context.clone(), request_options).await
        };
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            response = request => response,
        };
        let (class, response) = inspect(response, &cancel).await;
        if attempt == RETRY_LIMIT {
            return response;
        }
        match class {
            ProviderErrorClass::ContextWindow => {
                let target = target.map_or_else(|| tokens(&context.0) / 2, |target| target / 2);
                let Some(compacted) = compact(&context, target.max(1), output_language.as_deref())
                else {
                    return response;
                };
                context = compacted;
            }
            ProviderErrorClass::RateLimit | ProviderErrorClass::Transient => {}
            _ => return response,
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            _ = tokio::time::sleep(INITIAL_BACKOFF * (1 << attempt)) => {}
        }
    }
    unreachable!("the final attempt returns its response")
}

type StreamResult = Result<AssistantMessageEventStream, AiError>;

async fn inspect(
    response: StreamResult,
    cancel: &CancellationToken,
) -> (ProviderErrorClass, StreamResult) {
    let source = match response {
        Ok(source) => source,
        Err(error) => return (classify(&error.message, Some(&error)), Err(error)),
    };
    let mut start = None;
    loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => return (ProviderErrorClass::Unknown, Err(cancelled())),
            event = source.recv() => event,
        };
        if matches!(&event, Some(AssistantMessageEvent::Start { .. })) {
            start = event;
            continue;
        }
        let class = match &event {
            Some(AssistantMessageEvent::Error { error, .. })
                if error.stop_reason == StopReason::Error && error.usage == Usage::default() =>
            {
                if kiana_ai::utils::overflow::is_context_overflow(error, None) {
                    ProviderErrorClass::ContextWindow
                } else {
                    classify(error.error_message.as_deref().unwrap_or_default(), None)
                }
            }
            _ => ProviderErrorClass::Unknown,
        };
        let projected = AssistantMessageEventStream::new().with_parent_span(source.parent_span());
        projected.set_started_at_unix_ms(source.started_at_unix_ms());
        for event in start.into_iter().chain(event) {
            let _ = projected.push(event);
        }
        if class != ProviderErrorClass::Unknown {
            return (class, Ok(projected));
        }
        let output = projected.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    event = source.recv() => event,
                };
                let Some(event) = event else { break };
                let _ = output.push(event);
            }
            if let Some(Ok(message)) = source.result().now_or_never() {
                output.end(message);
            } else {
                output.end_without_result();
            }
        });
        return (class, Ok(projected));
    }
}

fn classify(message: &str, error: Option<&AiError>) -> ProviderErrorClass {
    let typed = TypedProviderError {
        message: Some(message),
        ..TypedProviderError::default()
    };
    if error.is_some_and(AiError::is_aborted) {
        return ProviderErrorClass::Unknown;
    }
    let detail = error
        .and_then(|error| error.detail.as_ref())
        .unwrap_or(&serde_json::Value::Null);
    let class = classify_provider_error_with_typed(Some(&typed), detail);
    if class == ProviderErrorClass::Unknown
        && error.is_some_and(|error| error.kind == AiErrorKind::Transport)
    {
        ProviderErrorClass::Transient
    } else {
        class
    }
}

fn cancelled() -> AiError {
    AiError::aborted("Subagent request cancelled")
}

fn tokens(context: &Context) -> u64 {
    context
        .messages
        .iter()
        .map(|message| estimate_tokens(&AgentMessage::Standard(message.clone())))
        .fold(0, u64::saturating_add)
}

/// Compact wire history without changing the durable transcript. The current
/// user instruction, system/tool declarations and remaining call/result links
/// are preserved. Tool output can be re-read if the reduced view is insufficient.
fn compact(
    context: &TranscriptContext,
    target: u64,
    output_language: Option<&str>,
) -> Option<TranscriptContext> {
    let original = tokens(&context.0);
    if original <= target {
        return None;
    }
    let (user_label, tool_label) = match output_language.map(OutputLanguage::from) {
        None => (
            "Earlier user instructions (extract):",
            "Earlier tool output shortened. Re-read if needed.",
        ),
        Some(language) if language.is_traditional_chinese() => (
            "先前使用者指令摘錄：",
            "先前的工具輸出已縮短。如有需要，請重新讀取。",
        ),
        Some(language) if language.is_chinese() => (
            "先前用户指令摘录：",
            "先前的工具输出已缩短。如有需要，请重新读取。",
        ),
        // The excerpts preserve their source text. A neutral truncation marker works
        // even when the requested language has no localized deterministic label.
        Some(_) => ("[…]", "[…]"),
    };
    let mut projected = context.0.clone();
    if let Some(latest_user) = projected
        .messages
        .iter()
        .rposition(|message| matches!(message, Message::User(_)))
    {
        let (history, current) = projected.messages.split_at(latest_user);
        let mut messages = history
            .iter()
            .filter(|message| matches!(message, Message::System(_)))
            .cloned()
            .collect::<Vec<_>>();
        let mut summary = String::from(user_label);
        let excerpts = history
            .iter()
            .rev()
            .filter_map(user_excerpt)
            .take(6)
            .collect::<Vec<_>>();
        for message in excerpts.into_iter().rev() {
            summary.push('\n');
            summary.push_str(&message);
        }
        if let Message::User(user) = &current[0]
            && summary.len() > user_label.len()
        {
            let mut summary_message = user.clone();
            summary_message.content = UserContent::Text(summary);
            messages.push(Message::User(summary_message));
        }
        messages.extend_from_slice(current);
        if !has_cross_boundary_tool_results(history, current)
            && tokens(&Context {
                messages: messages.clone(),
                ..Context::default()
            }) < original
        {
            projected.messages = messages;
        }
    }

    let mut projected_tokens = tokens(&projected);
    for message in &mut projected.messages {
        if projected_tokens <= target {
            break;
        }
        let Message::ToolResult(result) = message else {
            continue;
        };
        let before = std::mem::take(&mut result.content);
        let prior_tokens = estimate_tokens(&AgentMessage::Standard(Message::ToolResult(
            kiana_ai::types::ToolResultMessage {
                content: before.clone(),
                ..result.clone()
            },
        )));
        let preview = before
            .iter()
            .filter_map(user_text)
            .next()
            .unwrap_or_default();
        result.content = vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: format!(
                "{tool_label}\n{}",
                preview.chars().take(80).collect::<String>()
            ),
            text_signature: None,
        })];
        let after = estimate_tokens(&AgentMessage::Standard(Message::ToolResult(result.clone())));
        if after < prior_tokens {
            projected_tokens = projected_tokens.saturating_sub(prior_tokens - after);
        } else {
            result.content = before;
        }
    }
    (projected_tokens < original).then(|| TranscriptContext::from_normalized(projected))
}

fn user_text(block: &UserContentBlock) -> Option<&str> {
    match block {
        UserContentBlock::Text(text) => Some(&text.text),
        UserContentBlock::Image(_) => None,
    }
}

fn user_excerpt(message: &Message) -> Option<String> {
    // Keep user authority: model-generated text and tool output never enter a user-role summary.
    let Message::User(user) = message else {
        return None;
    };
    let text = match &user.content {
        UserContent::Text(text) => text.as_str(),
        UserContent::Blocks(blocks) => blocks.iter().find_map(user_text)?,
    };
    Some(text.chars().take(160).collect())
}

fn has_cross_boundary_tool_results(history: &[Message], current: &[Message]) -> bool {
    let earlier_calls = history
        .iter()
        .filter_map(|message| match message {
            Message::Assistant(message) => Some(message),
            _ => None,
        })
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            AssistantContentBlock::ToolCall(call) => Some(call.id.as_str()),
            _ => None,
        })
        .collect::<std::collections::HashSet<_>>();
    current.iter().any(|message| {
        matches!(message,
            Message::ToolResult(result) if earlier_calls.contains(result.tool_call_id.as_str())
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{AssistantMessage, UserMessage};

    #[test]
    fn compaction_labels_preserved_user_excerpts_in_the_configured_language() {
        let user = |text: &str| {
            Message::User(UserMessage {
                role: Default::default(),
                content: UserContent::Text(text.to_owned()),
                timestamp: 0,
            })
        };
        let context = TranscriptContext::from_normalized(Context {
            messages: vec![
                user("Inspect the original report."),
                Message::Assistant(AssistantMessage {
                    content: vec![AssistantContentBlock::Text(TextContent {
                        text: "Further details. ".repeat(300),
                        ..Default::default()
                    })],
                    ..Default::default()
                }),
                user("Now send the result."),
            ],
            ..Default::default()
        });
        let compacted = compact(&context, 100, Some("zh-CN")).expect("reduce history");
        assert_eq!(
            user_excerpt(&compacted.0.messages[0]).as_deref(),
            Some("先前用户指令摘录：\nInspect the original report.")
        );
        assert_eq!(
            user_excerpt(&compacted.0.messages[1]).as_deref(),
            Some("Now send the result.")
        );
    }
}
