//! Invocation-scoped terminal message selection.

use super::PrintSession;
use kiana_ai::types::AssistantContentBlock;
use kiana_protocol::result::{ResultContentBlock, ResultContentKind};

/// Invocation boundary for legacy hosts without a completed-message accessor.
pub(in crate::print_mode) struct InvocationBoundary {
    session_id: String,
    messages: Option<Vec<kiana_agent_core::AgentMessage>>,
}

impl InvocationBoundary {
    pub(in crate::print_mode) fn capture(session: &dyn PrintSession) -> Self {
        Self {
            session_id: session.session_id(),
            messages: (!session.has_invocation_assistant_tracking()).then(|| session.messages()),
        }
    }

    pub(super) fn assistant(
        &self,
        session: &dyn PrintSession,
    ) -> Option<kiana_ai::types::AssistantMessage> {
        if session.session_id() != self.session_id {
            return None;
        }
        let prefix = self.messages.as_ref()?;
        let messages = session.messages();
        messages
            .strip_prefix(prefix.as_slice())?
            .iter()
            .rev()
            .find_map(kiana_agent_core::AgentMessage::as_assistant)
            .cloned()
    }
}

pub(super) fn refusal_content_blocks(
    assistant: &kiana_ai::types::AssistantMessage,
) -> Option<Vec<ResultContentBlock>> {
    let diagnostics = assistant.diagnostics.as_ref()?;
    Some(
        assistant
            .content
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                let AssistantContentBlock::Text(text) = block else {
                    return None;
                };
                let refused = diagnostics.iter().any(|diagnostic| {
                    diagnostic.kind == kiana_ai::model_refusal::MODEL_REFUSAL_DIAGNOSTIC
                        && diagnostic
                            .details
                            .as_ref()
                            .and_then(|details| details.get("contentIndex"))
                            .and_then(serde_json::Value::as_u64)
                            == Some(index as u64)
                });
                Some(ResultContentBlock {
                    kind: if refused {
                        ResultContentKind::Refusal
                    } else {
                        ResultContentKind::Text
                    },
                    text: text.text.clone(),
                })
            })
            .collect(),
    )
}

/// Read only the assistant completed during this invocation.
pub(super) fn current_assistant_text(
    assistant: &kiana_ai::types::AssistantMessage,
) -> Option<String> {
    if assistant.raw_stop_reason.as_deref() == Some("loopDetected") {
        return Some(
            assistant
                .error_message
                .clone()
                .unwrap_or_else(|| "Stopped by the loop guard (loopDetected).".to_owned()),
        );
    }
    let text: String = assistant
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    let trimmed = kiana_json::js_trim(&text);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
