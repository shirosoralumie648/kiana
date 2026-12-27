//! Request transformations and protocol data for preserving model caches.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::types::{AssistantContentBlock, AssistantMessage, Message, Model, StopReason, Tool};

/// Sort declarations by tool name so equivalent tool lists produce the same request prefix.
/// Equal names retain their relative order to preserve declaration precedence.
pub fn sort_tools_deterministically(tools: &mut [Tool]) {
    tools.sort_by(|left, right| left.name.cmp(&right.name));
}

pub(crate) fn sort_transcript_tools(messages: &mut [Message]) {
    for message in messages {
        if let Message::System(system) = message
            && let Some(tools) = &mut system.tools_added
        {
            sort_tools_deterministically(tools);
        }
    }
}

pub(crate) fn tools_for_request(messages: &[Message]) -> Vec<Tool> {
    let mut tools = crate::utils::transcript::get_current_tools(messages);
    sort_tools_deterministically(&mut tools);
    tools
}

pub(crate) fn same_reasoning_model(assistant: &AssistantMessage, model: &Model) -> bool {
    assistant.model == model.id
        && assistant.provider == model.provider
        && assistant.api == model.api
}

/// Preserve reasoning only in the contiguous tail produced by the current model.
/// Text, tool calls, and tool results remain in their original order.
pub fn normalize_reasoning_for_model_switch(messages: &mut [Message], model: &Model) {
    let cutoff = messages.iter().rposition(|message| {
        matches!(message, Message::Assistant(assistant)
            if !matches!(assistant.stop_reason, StopReason::Error | StopReason::Aborted)
                && !same_reasoning_model(assistant, model))
    });
    let Some(cutoff) = cutoff else { return };
    for message in &mut messages[..=cutoff] {
        let Message::Assistant(assistant) = message else {
            continue;
        };
        let drop_text_signature = !same_reasoning_model(assistant, model)
            || matches!(
                assistant.api.as_str(),
                "google-generative-ai" | "google-vertex"
            );
        assistant.content.retain_mut(|block| match block {
            AssistantContentBlock::Thinking(_) => false,
            AssistantContentBlock::Text(text) => {
                if drop_text_signature {
                    text.text_signature = None;
                }
                true
            }
            AssistantContentBlock::ToolCall(call) => {
                if call
                    .thought_signature
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
                {
                    call.thought_signature = None;
                }
                true
            }
            _ => true,
        });
    }
}

/// The request budget for warming an existing prompt cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheWarmerPolicy {
    pub max_output_tokens: u64,
    pub max_per_run: usize,
}

impl Default for CacheWarmerPolicy {
    fn default() -> Self {
        Self {
            max_output_tokens: 16,
            max_per_run: 3,
        }
    }
}

impl CacheWarmerPolicy {
    /// Manual Extended Thinking requires a warm request to allow at least `budget + 1`
    /// output tokens. Warm only if the cached prefix is at least five times that cost.
    /// Use zero for adaptive thinking or a request without a manual budget.
    pub fn should_warm_with_thinking(&self, prefix_tokens: u64, thinking_budget: u64) -> bool {
        thinking_budget == 0
            || thinking_budget
                .checked_add(1)
                .and_then(|output| output.checked_mul(5))
                .is_some_and(|break_even| prefix_tokens >= break_even)
    }
}

/// AKV operations attached alongside an unchanged logical message history.
/// All message indices are zero-based. At a shared boundary, drop precedes reposition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AkvCacheOpLog {
    /// After a given message, drop the keys and values associated with these messages.
    pub drop: BTreeMap<usize, Vec<usize>>,
    /// Message indices after which the server repositions the remaining cached keys.
    pub reposition: Vec<usize>,
}

impl AkvCacheOpLog {
    /// Encode the optional AKV `cache` field with Kiana's deterministic JSON writer.
    pub fn to_json(&self) -> String {
        kiana_json::stringify(&serde_json::json!(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{SystemContent, SystemMessage, TextContent, ThinkingContent, ToolCall};
    use crate::utils::transcript::{TranscriptToolSupport, resolve_transcript_tools};

    #[test]
    fn sorts_tool_names_stably() {
        let mut tools = [("zeta", "first z"), ("alpha", "a"), ("zeta", "second z")].map(
            |(name, description)| Tool {
                name: name.into(),
                description: description.into(),
                parameters: serde_json::Value::Null,
                constrained_sampling: None,
            },
        );
        sort_tools_deterministically(&mut tools);
        assert_eq!(
            tools.each_ref().map(|tool| tool.description.as_str()),
            ["a", "first z", "second z"]
        );
    }

    #[test]
    fn sorts_the_combined_tool_list_after_replaying_batches() {
        let system = |name: &str| {
            Message::System(SystemMessage {
                role: Default::default(),
                content: SystemContent::Text(String::new()),
                sections: None,
                tools_added: Some(vec![Tool {
                    name: name.into(),
                    description: String::new(),
                    parameters: serde_json::Value::Null,
                    constrained_sampling: None,
                }]),
                tools_removed: None,
                timestamp: 0,
            })
        };
        let messages = [system("zeta"), system("alpha")];
        let request_tools = resolve_transcript_tools(&messages, TranscriptToolSupport::None);
        let names: Vec<_> = request_tools
            .request_tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        assert_eq!(names, ["alpha", "zeta"]);
        assert_eq!(request_tools.folded_system_messages, 2);
    }

    #[test]
    fn keeps_only_the_current_model_reasoning_tail() {
        let model = Model {
            id: "current".into(),
            ..Default::default()
        };
        let assistant = |id: &str| {
            Message::Assistant(AssistantMessage {
                model: id.into(),
                content: vec![
                    AssistantContentBlock::Thinking(ThinkingContent {
                        thinking_signature: Some("signed".into()),
                        ..Default::default()
                    }),
                    AssistantContentBlock::Text(TextContent {
                        text: "visible".into(),
                        ..Default::default()
                    }),
                    AssistantContentBlock::ToolCall(ToolCall {
                        id: "call".into(),
                        thought_signature: Some("signed".into()),
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            })
        };
        let mut messages = [
            assistant("current"),
            assistant("other"),
            assistant("current"),
        ];
        let tail = messages[2].clone();
        normalize_reasoning_for_model_switch(&mut messages, &model);
        assert_eq!(messages[2], tail);
        for message in &messages[..2] {
            let Message::Assistant(assistant) = message else {
                panic!("assistant")
            };
            assert!(matches!(&assistant.content[..],
                [AssistantContentBlock::Text(text), AssistantContentBlock::ToolCall(call)]
                    if text.text == "visible" && call.id == "call" && call.thought_signature.is_none()));
        }
    }

    #[test]
    fn applies_the_manual_thinking_break_even_and_default_limits() {
        let policy = CacheWarmerPolicy::default();
        assert_eq!((policy.max_output_tokens, policy.max_per_run), (16, 3));
        assert!(policy.should_warm_with_thinking(0, 0));
        assert!(!policy.should_warm_with_thinking(504, 100));
        assert!(policy.should_warm_with_thinking(505, 100));
        assert!(!policy.should_warm_with_thinking(u64::MAX, u64::MAX));
    }

    #[test]
    fn serializes_akv_operation_boundaries_deterministically() {
        let log = AkvCacheOpLog {
            drop: BTreeMap::from([(12, vec![2, 7]), (4, vec![1])]),
            reposition: vec![4, 12],
        };
        let json = log.to_json();
        assert_eq!(json, r#"{"drop":{"4":[1],"12":[2,7]},"reposition":[4,12]}"#);
        assert_eq!(serde_json::from_str::<AkvCacheOpLog>(&json).unwrap(), log);
    }
}
