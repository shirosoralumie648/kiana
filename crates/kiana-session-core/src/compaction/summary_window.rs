//! Budget-aware folding for legacy and structured conversation summaries.

use std::ops::Range;

use crate::messages::convert_to_llm;
use crate::usage_totals::combine_usage;
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::request_policy::estimate_input_tokens;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, Model, SimpleStreamOptions, StopReason,
    TranscriptContext, Usage,
};
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_ai::utils::overflow::is_context_overflow;
use kiana_ai::utils::retry::{RetryCallbacks, RetryPolicy};
use kiana_ai::utils::text::content_text_assistant;
use kiana_ai::utils::uuid::uuidv7;

use crate::compaction::pruning::tool_result_text;
use crate::compaction::ptl::{MAX_PTL_RETRIES, paired_message_boundaries, retry_head_start};
use crate::compaction::structured_summary::evidence::{media_handles, message_anchor};
use crate::compaction::structured_summary::finalize_summary;
use crate::compaction::structured_summary::language::{chinese_was_lost, summary_requires_chinese};
use crate::compaction::utils::{
    SUMMARIZATION_SYSTEM_PROMPT, escape_boundary_tags, prefix_within_tokens, serialize_conversation,
};

use super::summary::{SUMMARY_GUARD, complete_summarization_reusing_prefix};
use super::{
    CompactionError, SummaryWithUsage, build_summarization_context, complete_summarization,
    summarization_failure,
};

const DEFAULT_CONTEXT_WINDOW: u64 = 64_000;
const DEFAULT_SUMMARY_OUTPUT: u64 = 4_096;
const CONVERSATION_SEPARATOR_COST: u64 = 1;
const MESSAGE_FRAMING_COST: u64 = 8;
const TRUNCATION_MARKER: &str = " [truncated for summary]";
const SUMMARY_TOOL_RESULT_CHAR_LIMIT: usize = 4_000;
const SUMMARY_TOOL_HEAD_CHARS: usize = 2_000;
const SUMMARY_TOOL_TAIL_CHARS: usize = 1_200;

pub(crate) struct SummaryRequest<'a> {
    pub prefix: Option<TranscriptContext>,
    pub model: &'a Model,
    pub completion_options: SimpleStreamOptions,
    pub stream_fn: Option<StreamFn>,
    pub retry: Option<RetryPolicy>,
    pub callbacks: Option<RetryCallbacks>,
    pub label: &'static str,
    pub structured: bool,
    pub output_language: Option<&'a str>,
}

struct WindowHistory<'a> {
    messages: &'a [AgentMessage],
    text: Vec<String>,
    costs: Vec<u64>,
    paired: Vec<bool>,
    remaining_costs: Vec<u64>,
    references: Vec<Vec<String>>,
}

impl<'a> WindowHistory<'a> {
    fn new(messages: &'a [AgentMessage], structured: bool) -> Self {
        let mut text = Vec::with_capacity(messages.len());
        let mut references = Vec::with_capacity(messages.len());
        for (index, message) in messages.iter().enumerate() {
            let (rendered, handles) = if structured {
                structured_message(message, index)
            } else {
                (legacy_message(message), Vec::new())
            };
            text.push(escape_boundary_tags(&rendered).into_owned());
            references.push(handles);
        }
        let costs: Vec<_> = text
            .iter()
            .map(|item| {
                estimate_text_tokens(item)
                    + CONVERSATION_SEPARATOR_COST * u64::from(!item.is_empty())
            })
            .collect();
        let mut remaining_costs: Vec<u64> = vec![0; text.len() + 1];
        for index in (0..text.len()).rev() {
            remaining_costs[index] = remaining_costs[index + 1].saturating_add(costs[index]);
        }
        Self {
            messages,
            text,
            costs,
            paired: paired_message_boundaries(messages),
            remaining_costs,
            references,
        }
    }

    fn window_end(&self, start: usize, available: u64) -> usize {
        let mut estimate = 0u64;
        let mut last_fitting_cut = None;
        for end in start + 1..=self.text.len() {
            estimate = estimate.saturating_add(self.costs[end - 1]);
            if self.paired[end] {
                if estimate > available {
                    return last_fitting_cut.unwrap_or(end);
                }
                last_fitting_cut = Some(end);
            }
        }
        last_fitting_cut.unwrap_or(start)
    }

    fn render(&self, range: Range<usize>, available: u64) -> String {
        let cost = self.remaining_costs[range.start] - self.remaining_costs[range.end];
        if cost <= available {
            return self.text[range]
                .iter()
                .filter(|text| !text.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        let mut remaining = available;
        let mut visible = self.text[range.clone()]
            .iter()
            .filter(|text| !text.is_empty())
            .count() as u64;
        let mut output = String::new();
        for text in self.text[range].iter().filter(|text| !text.is_empty()) {
            let budget = remaining.saturating_sub(visible.saturating_sub(1)) / visible;
            let clamped = clamp_text(text, budget);
            if !clamped.is_empty() {
                if !output.is_empty() {
                    output.push_str("\n\n");
                }
                output.push_str(&clamped);
                remaining = remaining
                    .saturating_sub(estimate_text_tokens(&clamped) + CONVERSATION_SEPARATOR_COST);
            }
            visible -= 1;
        }
        output
    }

    fn first_window_prefix_context(
        &self,
        request: &mut SummaryRequest<'_>,
        previous: Option<&str>,
        output: u64,
        cursor: usize,
        end: &mut usize,
        render_prefix_prompt: &impl Fn(Option<&str>) -> String,
    ) -> Option<TranscriptContext> {
        if cursor != 0
            || !kiana_ai::request_policy::CacheSemantics::for_model(
                &request.model.provider,
                &request.model.id,
            )
            .is_cached()
        {
            return None;
        }
        let prefix = request.prefix.as_ref()?;
        let prompt = render_prefix_prompt(previous);
        let (context, covered) = prefix_window_request(
            prefix,
            &prompt,
            request.model,
            output,
            self.messages,
            self,
            *end,
        )?;
        *end = covered;
        Some(context)
    }
}

fn legacy_message(message: &AgentMessage) -> String {
    serialize_conversation(&convert_to_llm(std::slice::from_ref(message)))
}

fn structured_message(message: &AgentMessage, index: usize) -> (String, Vec<String>) {
    let mut text = String::new();
    if let AgentMessage::Standard(Message::User(user)) = message {
        let anchor = message_anchor(index, user.timestamp);
        text.push_str(&format!("[Source {anchor}]\n"));
    }
    let handles = media_handles(message, index);
    if !handles.is_empty() {
        let references = handles.join(", ");
        text.push_str(&format!("[Media handles] {references}\n"));
    }
    if let Some(digest) = summary_tool_digest(message) {
        text.push_str(&format!("[Tool result digest]: {digest}"));
    } else {
        text.push_str(&legacy_message(message));
    }
    (text, handles)
}

fn summary_tool_digest(message: &AgentMessage) -> Option<String> {
    let AgentMessage::Standard(Message::ToolResult(result)) = message else {
        return None;
    };
    let text = tool_result_text(result);
    let size = text.chars().count();
    if size <= SUMMARY_TOOL_RESULT_CHAR_LIMIT {
        return None;
    }
    let name = &result.tool_name;
    let header = if result.is_error {
        format!("{name} failed ({size} output chars)")
    } else {
        format!("{name} returned {size} output chars")
    };
    let trimmed = text.trim();
    let trimmed_chars = trimmed.chars().count();
    if trimmed_chars <= SUMMARY_TOOL_HEAD_CHARS + SUMMARY_TOOL_TAIL_CHARS {
        return Some(format!("{header}:\n{trimmed}"));
    }
    let head: String = trimmed.chars().take(SUMMARY_TOOL_HEAD_CHARS).collect();
    let tail_offset = trimmed
        .char_indices()
        .rev()
        .nth(SUMMARY_TOOL_TAIL_CHARS - 1)
        .map_or(0, |(index, _)| index);
    let tail = &trimmed[tail_offset..];
    let omitted = trimmed_chars.saturating_sub(SUMMARY_TOOL_HEAD_CHARS + SUMMARY_TOOL_TAIL_CHARS);
    Some(format!(
        "{header}:\n{head}\n[... {omitted} chars omitted ...]\n{tail}"
    ))
}

fn clamp_text(text: &str, budget: u64) -> std::borrow::Cow<'_, str> {
    if estimate_text_tokens(text) <= budget {
        return text.into();
    }
    let marker_cost = estimate_text_tokens(TRUNCATION_MARKER);
    let marker = if budget > marker_cost {
        TRUNCATION_MARKER
    } else {
        ""
    };
    let prefix = prefix_within_tokens(text, budget.saturating_sub(estimate_text_tokens(marker)));
    if marker.is_empty() {
        prefix.into()
    } else {
        format!("{prefix}{marker}").into()
    }
}

fn estimate_request(prompt: &str) -> u64 {
    // Each of the two messages has a guard and a blank line at both ends.
    estimate_text_tokens(SUMMARIZATION_SYSTEM_PROMPT)
        .saturating_add(estimate_text_tokens(prompt))
        .saturating_add(4 * estimate_text_tokens(SUMMARY_GUARD) + 4)
        .saturating_add(MESSAGE_FRAMING_COST)
}

fn summary_budget(model: &Model, fixed_prompt: u64) -> (u64, u64) {
    let window = model
        .context_window
        .filter(|&window| window > 0)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW);
    let usable = (u128::from(window) * 4 / 5) as u64;
    let model_output = model
        .max_tokens
        .filter(|&cap| cap > 0)
        .unwrap_or(DEFAULT_SUMMARY_OUTPUT);
    // Keep the declared output cap where it fits, including when the caller uses a smaller model.
    let fitting_output = usable
        .saturating_sub(fixed_prompt.saturating_add(64))
        .max(1);
    let output = if model_output <= fitting_output {
        model_output
    } else {
        model_output.min(fitting_output.min((window / 4).max(1)))
    };
    (usable.saturating_sub(output), output)
}

fn overflow_error(label: &str, message: Option<String>) -> CompactionError {
    CompactionError::ContextOverflow {
        label: label.to_owned(),
        message: message
            .unwrap_or_else(|| "summary input exceeds the available model window".to_owned()),
    }
}

fn check_summary_response(response: &AssistantMessage, label: &str) -> Result<(), CompactionError> {
    if let Some(failure) = summarization_failure(response, label) {
        return Err(failure);
    }
    if response
        .content
        .iter()
        .any(|block| matches!(block, AssistantContentBlock::ToolCall(_)))
    {
        return Err(CompactionError::ToolCallAttempted {
            label: label.to_owned(),
        });
    }
    Ok(())
}

/// Align every original message with the prefix message that renders the same text.
/// Returns the prefix index just past each message, or `None` when the prefix does not
/// cover the whole message list in order.
fn prefix_match_positions(
    prefix: &TranscriptContext,
    messages: &[AgentMessage],
) -> Option<Vec<usize>> {
    let mut positions = Vec::with_capacity(messages.len());
    let mut cursor = 0;
    for (index, message) in prefix.0.messages.iter().enumerate() {
        if cursor == messages.len() {
            break;
        }
        let rendered = escape_boundary_tags(&serialize_conversation(std::slice::from_ref(message)))
            .into_owned();
        let converted = convert_to_llm(std::slice::from_ref(&messages[cursor]));
        let expected = escape_boundary_tags(&serialize_conversation(&converted)).into_owned();
        let same_role = converted
            .first()
            .is_some_and(|m| message.role() == m.role());
        if same_role && rendered == expected {
            cursor += 1;
            positions.push(index + 1);
        }
    }
    (cursor == messages.len()).then_some(positions)
}

/// Build a prefixed request covering the largest paired window boundary `<= max_end`
/// that still fits the model window. Keep prior roles, system instructions and tools
/// intact; only the final summary instruction is new. Returns the projected context
/// and how many original messages it covers.
fn prefix_window_request(
    prefix: &TranscriptContext,
    prompt: &str,
    model: &Model,
    output: u64,
    messages: &[AgentMessage],
    history: &WindowHistory<'_>,
    max_end: usize,
) -> Option<(TranscriptContext, usize)> {
    let instruction = build_summarization_context(prompt).0.messages.pop()?;
    let positions = prefix_match_positions(prefix, messages)?;
    let mut covered = max_end.min(messages.len());
    while covered > 0 {
        if history.paired[covered] {
            let cut = if covered == messages.len() {
                prefix.0.messages.len()
            } else {
                positions[covered - 1]
            };
            let mut truncated = prefix.to_owned();
            truncated.0.messages.truncate(cut);
            truncated.0.messages.push(instruction.clone());
            let projected =
                kiana_ai::api::input_projection::project_transcript_for_model(model, truncated);
            if kiana_ai::request_policy::precheck_input(&projected, model, output.max(1024)).is_ok()
            {
                return Some((projected, covered));
            }
        }
        covered -= 1;
    }
    None
}

async fn request_window(
    request: &SummaryRequest<'_>,
    context: TranscriptContext,
    prefix_reused: bool,
) -> Result<AssistantMessage, CompactionError> {
    let result = if prefix_reused {
        complete_summarization_reusing_prefix(
            request.model,
            context,
            request.completion_options.duplicate(),
            request.stream_fn.clone(),
            request.retry.clone(),
            request.callbacks.clone(),
        )
        .await
    } else {
        complete_summarization(
            request.model,
            context,
            request.completion_options.duplicate(),
            request.stream_fn.clone(),
            request.retry.clone(),
            request.callbacks.clone(),
        )
        .await
    };
    match result {
        Ok(response) if is_context_overflow(&response, request.model.context_window) => {
            Err(overflow_error(request.label, response.error_message))
        }
        Err(CompactionError::ContextOverflow { message, .. }) => {
            Err(overflow_error(request.label, Some(message)))
        }
        Err(CompactionError::StreamFailed { message })
            if hard_context_overflow(&message, request.model) =>
        {
            Err(overflow_error(request.label, Some(message)))
        }
        _ => result,
    }
}

fn hard_context_overflow(error: &str, model: &Model) -> bool {
    error.starts_with("context window overflow:")
        || is_context_overflow(
            &AssistantMessage {
                provider: model.provider.clone(),
                stop_reason: StopReason::Error,
                error_message: Some(error.to_owned()),
                ..AssistantMessage::default()
            },
            model.context_window,
        )
}

/// Submit consecutive paired windows and fold each completed checkpoint into the next window.
pub(crate) async fn fold_summary(
    messages: &[AgentMessage],
    previous: Option<&str>,
    mut request: SummaryRequest<'_>,
    render_prompt: impl Fn(&str, Option<&str>) -> String,
    render_prefix_prompt: impl Fn(Option<&str>) -> String,
) -> Result<SummaryWithUsage, CompactionError> {
    let history = WindowHistory::new(messages, request.structured);
    let chinese_input =
        request.structured && summary_requires_chinese(messages, request.output_language);
    let mut carry = previous
        .filter(|summary| !summary.trim().is_empty())
        .map(|text| escape_boundary_tags(text).into_owned());
    let base_without_carry = estimate_request(&render_prompt("", None));
    let base_with_carry = estimate_request(&render_prompt("", Some("x")));
    let (budget, output) = summary_budget(request.model, base_with_carry.max(base_without_carry));
    request.completion_options.base.max_tokens = Some(output);
    if request.completion_options.base.session_id.is_none() {
        request.completion_options.base.session_id = Some(
            uuidv7(None)
                .map_err(|error| CompactionError::SessionIdUnavailable(error.to_string()))?,
        );
    }
    let mut usage = None;
    let mut cursor = 0;
    let mut retries = 0;
    let mut payload_limit = budget;
    loop {
        let overhead = if carry.is_some() {
            base_with_carry
        } else {
            base_without_carry
        };
        let available = budget
            .checked_sub(overhead + 2)
            .ok_or_else(|| overflow_error(request.label, None))?
            .min(payload_limit);
        let carry_budget =
            (available / 2).max(available.saturating_sub(history.remaining_costs[cursor]));
        let previous = carry.as_deref().map(|text| clamp_text(text, carry_budget));
        let carried_cost = previous.as_deref().map_or(0, estimate_text_tokens);
        let room = available.saturating_sub(carried_cost);
        let mut end = history.window_end(cursor, room);
        let prefix_context = history.first_window_prefix_context(
            &mut request,
            previous.as_deref(),
            output,
            cursor,
            &mut end,
            &render_prefix_prompt,
        );
        let prefix_reused = prefix_context.is_some();
        let (context, sent_estimate) = match prefix_context {
            Some(context) => (estimate_input_tokens(&context), context),
            None => {
                let prompt = render_prompt(&history.render(cursor..end, room), previous.as_deref());
                let context = build_summarization_context(&prompt);
                (context, estimate_request(&prompt))
            }
        };
        match request_window(&request, context, prefix_reused).await {
            Ok(response) => {
                check_summary_response(&response, request.label)?;
                let text = content_text_assistant(&response.content, "\n");
                if chinese_input
                    && response.stop_reason != StopReason::Aborted
                    && chinese_was_lost(&text)
                    && summary_requires_chinese(&messages[cursor..end], request.output_language)
                {
                    return Err(CompactionError::SummaryLanguageChanged {
                        label: request.label.to_owned(),
                    });
                }
                let text = escape_boundary_tags(&text).into_owned();
                let complete = end == messages.len() || response.stop_reason == StopReason::Aborted;
                let text = if request.structured {
                    let references = if complete {
                        &history.references[..end]
                    } else {
                        &history.references[cursor..end]
                    };
                    finalize_summary(
                        carry.as_deref(),
                        &text,
                        references.iter().flatten().cloned(),
                    )
                } else {
                    text
                };
                let total = sum_usage(usage.take(), response.usage);
                if complete {
                    return Ok(SummaryWithUsage { text, usage: total });
                }
                cursor = end;
                usage = Some(total);
                retries = 0;
                carry = Some(text);
            }
            Err(error @ CompactionError::ContextOverflow { .. }) if retries < MAX_PTL_RETRIES => {
                let sent = sent_estimate.saturating_sub(if prefix_reused { 0 } else { overhead });
                let next = sent / 2;
                if next >= available || next < 2 {
                    return Err(error);
                }
                if retries > 0
                    && let Some(drop) = retry_head_start(
                        &history.messages[cursor..end],
                        &history.costs[cursor..end],
                    )
                {
                    cursor += drop;
                }
                payload_limit = next;
                retries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn sum_usage(previous: Option<Usage>, current: Usage) -> Usage {
    match previous {
        Some(previous) => combine_usage(&previous, &current),
        None => current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{TextContent, ToolResultMessage, UserContentBlock};

    fn tool_message(text: String) -> AgentMessage {
        AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
            role: Default::default(),
            tool_call_id: "call_1".into(),
            tool_name: "shell".into(),
            content: vec![UserContentBlock::Text(TextContent {
                text,
                ..Default::default()
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 1,
            duration_ms: None,
        }))
    }

    #[test]
    fn keeps_normal_tool_results_intact_and_previews_bulky_results_with_head_and_tail() {
        let normal = format!("diff --git a/a.rs b/a.rs\n{}", "+line\n".repeat(200));
        assert!(
            normal.chars().count() > 600
                && normal.chars().count() <= SUMMARY_TOOL_RESULT_CHAR_LIMIT
        );
        let (rendered, _) = structured_message(&tool_message(normal.clone()), 0);
        assert!(!rendered.contains("[Tool result digest]"));
        assert!(rendered.contains(&normal));

        let bulky = format!("START_MARKER\n{}\nEND_MARKER", "x".repeat(5_000));
        let (rendered, _) = structured_message(&tool_message(bulky), 0);
        assert!(rendered.contains("[Tool result digest]: shell returned"));
        assert!(rendered.contains("START_MARKER"));
        assert!(rendered.contains("END_MARKER"));
        assert!(rendered.contains("chars omitted"));
    }
}
