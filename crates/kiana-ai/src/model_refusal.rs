//! Recognition of explicit refusals carried in the existing message diagnostics.

use crate::types::AssistantMessage;

/// Diagnostic type for an explicit Chat Completions refusal.
pub const MODEL_REFUSAL_DIAGNOSTIC: &str = "model_refusal";

impl AssistantMessage {
    /// Whether the provider explicitly refused, independently of its finish reason.
    pub fn is_model_refusal(&self) -> bool {
        self.diagnostics.as_ref().is_some_and(|diagnostics| {
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind == MODEL_REFUSAL_DIAGNOSTIC)
        })
    }
}
