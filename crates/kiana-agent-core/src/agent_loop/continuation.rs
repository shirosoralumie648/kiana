//! One text-only follow-up, with independent provider usage and no tool execution.
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageDiagnostic, Model, StopReason,
    TextContent, TextKind,
};
use kiana_ai::utils::{overflow::is_context_overflow, text::content_text_assistant};

/// Existing diagnostic field used to join adjacent parts for display.
pub const TEXT_CONTINUATION: &str = "kiana_text_continuation";

pub(super) const REMINDER: &str = "Your answer reached the output limit. Continue directly from the last character. Output only the remaining text, without repeating the beginning, a preamble, or any tool calls.";

pub(super) fn eligible(message: &AssistantMessage, model: &Model) -> bool {
    message.stop_reason == StopReason::Length
        && !message.is_model_refusal()
        && message.api == model.api
        && message.provider == model.provider
        && message.model == model.id
        && !is_context_overflow(message, model.context_window)
        && model.context_window.is_none_or(|limit| {
            limit == 0 || crate::budget::usage_token_count(&message.usage) < limit
        })
        && message
            .content
            .iter()
            .all(|block| matches!(block, AssistantContentBlock::Text(_)))
        && !content_text_assistant(&message.content, "")
            .trim()
            .is_empty()
}

// Only accept the original answer after host projection. Never restore content that
// a context boundary has filtered, or send newly injected tools.
pub(super) fn matches_request(
    previous: &AssistantMessage,
    model: &Model,
    context: &kiana_ai::types::TranscriptContext,
) -> bool {
    use kiana_ai::types::Message;
    let messages = &context.as_context().messages;
    let Some(Message::User(last)) = messages.last() else {
        return false;
    };
    eligible(previous, model)
        && kiana_ai::utils::transcript::get_current_tools(messages).is_empty()
        && kiana_ai::utils::text::content_text_user_content(&last.content, "")
            .ends_with(&format!("{REMINDER}\n</system-reminder>"))
        && messages.iter().rev().find_map(|message| match message {
            Message::Assistant(assistant) => Some(assistant),
            _ => None,
        }) == Some(previous)
}

// Longest suffix of the previous answer matching a prefix of this one. The prefix
// table keeps repetitive output linear. A full match ends on a UTF-8 boundary.
fn overlap(previous: &str, next: &str) -> usize {
    let n = previous.len().min(next.len());
    if n == 0 {
        return 0;
    }
    let pattern = &next.as_bytes()[..n];
    let mut prefix = vec![0; n];
    let mut matched = 0;
    for i in 1..n {
        while matched > 0 && pattern[matched] != pattern[i] {
            matched = prefix[matched - 1];
        }
        matched += usize::from(pattern[matched] == pattern[i]);
        prefix[i] = matched;
    }
    matched = 0;
    for &byte in &previous.as_bytes()[previous.len() - n..] {
        while matched > 0 && pattern[matched] != byte {
            matched = prefix[matched - 1];
        }
        matched += usize::from(pattern[matched] == byte);
    }
    // Don't drop an incidental space, punctuation, or the repeated last letter of a word.
    if previous == next || next[..matched].trim().len() >= 4 {
        matched
    } else {
        0
    }
}

pub(super) fn finish(message: &mut AssistantMessage, previous: &AssistantMessage) {
    let mut details = kiana_ai::types::JsonObject::new();
    details.insert("previousTimestamp".into(), previous.timestamp.into());
    message
        .diagnostics
        .get_or_insert_with(Vec::new)
        .push(AssistantMessageDiagnostic {
            kind: TEXT_CONTINUATION.into(),
            timestamp: super::now_unix_ms(),
            details: Some(details),
            error: None,
        });
    if message.is_model_refusal() {
        return;
    }
    let unexpected_tool = message.stop_reason == StopReason::ToolUse
        || message.content.iter().any(|block| {
            !matches!(
                block,
                AssistantContentBlock::Text(_) | AssistantContentBlock::Thinking(_)
            )
        });
    let prior = content_text_assistant(&previous.content, "");
    let mut text = content_text_assistant(&message.content, "");
    let repeated = overlap(&prior, &text);
    text.drain(..repeated);
    if matches!(message.stop_reason, StopReason::Stop | StopReason::ToolUse)
        && (unexpected_tool || text.trim().is_empty())
    {
        message.stop_reason = StopReason::Length;
    }
    // The second message owns its own usage. Its provider signature no longer
    // describes the visible text after removing overlap.
    message.content = vec![AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(text: &str, stop_reason: StopReason) -> AssistantMessage {
        AssistantMessage {
            content: vec![AssistantContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: text.into(),
                text_signature: None,
            })],
            stop_reason,
            ..Default::default()
        }
    }

    #[test]
    fn removes_repeated_start_or_tail_without_eating_an_incidental_boundary() {
        for (prior, next, expected) in [
            ("前言\n下一段", "前言\n下一段写完了", "写完了"),
            ("前言\n下一段", "下一段写完了", "写完了"),
            ("a🙂", "🙂 and more", " and more"),
            ("a🙂", "你", "你"),
            ("hel", "lo", "lo"),
            ("ha", "ha!", "ha!"),
            ("ha", "ha", ""),
            ("foo ", " bar", " bar"),
            ("abcabcab", "abcab-end", "-end"),
            ("complete", "complete", ""),
        ] {
            assert_eq!(&next[overlap(prior, next)..], expected);
        }
    }

    #[test]
    fn stops_on_repetition_and_keeps_each_parts_usage_and_failure() {
        let mut previous = answer("partial", StopReason::Length);
        previous.timestamp = 15;
        previous.usage.output = 5;
        for (reason, expected) in [
            (StopReason::Stop, StopReason::Length),
            (StopReason::Length, StopReason::Length),
            (StopReason::Error, StopReason::Error),
            (StopReason::Aborted, StopReason::Aborted),
            (StopReason::TimeCapped, StopReason::TimeCapped),
        ] {
            let mut next = answer("partial", reason);
            next.usage.output = 7;
            finish(&mut next, &previous);
            assert_eq!(next.stop_reason, expected);
            assert_eq!(previous.usage.output, 5);
            assert_eq!(next.usage.output, 7);
            assert_eq!(
                next.diagnostics.unwrap()[0].details.as_ref().unwrap()["previousTimestamp"],
                15
            );
        }
    }

    #[test]
    fn strips_unexpected_tool_requests_and_preserves_the_text_suffix() {
        let mut previous = answer("opening", StopReason::Length);
        let call = AssistantContentBlock::ToolCall(Default::default());
        let mut next = answer("opening end", StopReason::ToolUse);
        next.content.push(call.clone());
        finish(&mut next, &previous);
        assert_eq!(next.stop_reason, StopReason::Length);
        assert!(
            matches!(next.content.as_slice(), [AssistantContentBlock::Text(block)] if block.text == " end")
        );
        previous.content.push(call);
        assert!(!eligible(&previous, &Model::default()));
    }

    #[test]
    fn real_overflow_empty_and_non_length_are_not_eligible() {
        let model = Model {
            context_window: Some(100),
            ..Default::default()
        };
        let mut message = answer("部分", StopReason::Length);
        assert!(eligible(&message, &model));
        message.usage.input = 99;
        assert!(!eligible(&message, &model));
        assert!(!eligible(&answer("", StopReason::Length), &model));
        assert!(!eligible(&answer("正常", StopReason::Stop), &model));
        assert!(!eligible(&answer("取消", StopReason::Aborted), &model));
    }
}
