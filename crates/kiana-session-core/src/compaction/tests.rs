use super::summary::{
    SUMMARIZATION_PROMPT, TURN_PREFIX_SUMMARIZATION_PROMPT, UPDATE_SUMMARIZATION_INSTRUCTIONS,
    UPDATE_SUMMARIZATION_PROMPT,
};
use super::{CompactionError, CompactionSettings, should_compact};
use crate::compaction::pipeline::PipelineError;

/// `string.length`（UTF-16 code unit）。
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

#[test]
fn summarization_prompt_is_byte_exact() {
    assert_eq!(units(SUMMARIZATION_PROMPT), 879);
    assert_eq!(SUMMARIZATION_PROMPT.len(), 879);
    assert!(
        SUMMARIZATION_PROMPT.starts_with("The messages above are a conversation to summarize.")
    );
    assert!(SUMMARIZATION_PROMPT.ends_with("error messages."));
}

#[test]
fn update_prompts_are_byte_exact() {
    assert_eq!(units(UPDATE_SUMMARIZATION_INSTRUCTIONS), 1129);
    assert_eq!(units(UPDATE_SUMMARIZATION_PROMPT), 1257);
    let expected = format!(
        "The messages above are NEW conversation messages to incorporate into the existing summary provided in <previous-summary> tags.\n\n{UPDATE_SUMMARIZATION_INSTRUCTIONS}"
    );
    assert_eq!(UPDATE_SUMMARIZATION_PROMPT, expected);
}

#[test]
fn turn_prefix_prompt_is_byte_exact() {
    assert_eq!(units(TURN_PREFIX_SUMMARIZATION_PROMPT), 664);
    assert!(TURN_PREFIX_SUMMARIZATION_PROMPT.starts_with("The messages above are earlier context"));
}

#[test]
fn errors_explain_what_happened_and_offer_a_recovery_command() {
    for (error, reason, command) in [
        (
            CompactionError::SummarizationFailed {
                label: "Summarization".to_owned(),
                message: Some("provider details".to_owned()),
            },
            "The model could not finish the summary.",
            "/compact",
        ),
        (
            CompactionError::ContextOverflow {
                label: "Summarization".to_owned(),
                message: "provider details".to_owned(),
            },
            "This conversation is too long",
            "/model",
        ),
        (
            CompactionError::TokenCap {
                label: "Turn prefix summarization".to_owned(),
            },
            "The summary was too long",
            "/compact keep only the current task and constraints",
        ),
        (
            CompactionError::ToolCallAttempted {
                label: "Branch summarization".to_owned(),
            },
            "The model tried to use a tool",
            "/tree",
        ),
        (
            CompactionError::FirstKeptEntryMissing,
            "Kiana could not locate the message",
            "/export",
        ),
        (
            CompactionError::UnsafeHistory(PipelineError::PairingBroken(
                "provider details".to_owned(),
            )),
            "Compaction could separate actions from their results.",
            "/tree",
        ),
    ] {
        let message = error.to_string();
        assert!(message.starts_with("Your conversation history is unchanged."));
        assert!(message.contains(reason));
        assert!(message.contains(command));
        assert!(!message.contains("provider details"));
    }
}

#[test]
fn should_compact_uses_u128_to_avoid_underflow() {
    let settings = CompactionSettings {
        enabled: true,
        reserve_tokens: 10_000,
        keep_recent_tokens: 20_000,
    };
    assert!(should_compact(95_000, 100_000, &settings));
    assert!(!should_compact(89_000, 100_000, &settings));
    let disabled = CompactionSettings {
        enabled: false,
        ..settings.clone()
    };
    assert!(!should_compact(95_000, 100_000, &disabled));
    // reserve > window：TS 的 `window - reserve` 是负数，任何非负 context 都触发压缩；
    // u128 比较避免无符号下溢并保持同一结果。
    let oversized = CompactionSettings {
        enabled: true,
        reserve_tokens: 200_000,
        keep_recent_tokens: 20_000,
    };
    assert!(should_compact(0, 100_000, &oversized));
}
