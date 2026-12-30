//! First-turn preflight for fixed instructions and tool declarations.
use super::*;

// This message survives the stream boundary; avoid overflow keywords so it is not
// mistaken for a recoverable conversation overflow on the post-run path.
pub(in crate::agent_session) const FIXED_CONTEXT_TOO_LARGE: &str = "这个模型装不下 Kiana 的固定指令和工具声明，请换一个窗口更大的模型。 / This model cannot fit Kiana’s fixed instructions and tool declarations; choose a model with a larger window.";

pub(super) fn fixed_context_too_large(model: &Model, context: &AgentContext) -> bool {
    // Only diagnose the first user turn: historical system entries can contain
    // tool-state changes, and must not be mistaken for immutable instructions.
    if context
        .messages
        .iter()
        .filter(|message| message.role() == "user")
        .count()
        > 1
        || context
            .messages
            .iter()
            .any(|message| !matches!(message.role(), "system" | "user"))
    {
        return false;
    }
    let mut fixed = context.clone();
    fixed.messages.retain(|message| message.role() == "system");
    let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
        model,
        transcript_for_context(&fixed),
    );
    kiana_ai::request_policy::precheck_input(&transcript, model, 0).is_err()
}

pub(super) fn fixed_context_error() -> kiana_ai::AiError {
    kiana_ai::AiError::new(kiana_ai::AiErrorKind::Request, FIXED_CONTEXT_TOO_LARGE)
        .with_name("FixedContextTooLarge")
}

impl Core {
    pub(super) fn route_needs_compaction(
        &self,
        model: &Model,
        context: &AgentContext,
        projection: &SessionProjection,
        scoped: &crate::work_context::ScopedProjection,
    ) -> bool {
        !fixed_context_too_large(model, context)
            && self.exceeds_compaction_threshold_with_scoped(model, projection, scoped)
    }
}

#[cfg(test)]
mod tests;
