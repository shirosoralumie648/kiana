//! Structured loop-stop display metadata.
use super::*;

impl Run<'_> {
    pub(super) async fn skip_loop_calls(
        &mut self,
        calls: &[AgentToolCall],
        explanation: &str,
        detection: &LoopDetection,
    ) -> Vec<ToolResultMessage> {
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            let details = serde_json::json!({"kianaLoopStop": {"count": detection.count, "tool": detection.tool_name}});
            let result = emit_skipped_tool_result_with_details(
                call.clone(),
                explanation.to_owned(),
                true,
                &self.emit.event,
                Some(details),
            )
            .await;
            self.append_result(&result);
            results.push(result);
        }
        results
    }
}

/// Diagnostic details survive replay and are never part of the model request.
pub(super) fn record_loop_diagnostic(message: &mut AssistantMessage, detection: &LoopDetection) {
    let mut details = kiana_ai::types::JsonObject::new();
    details.insert("count".into(), serde_json::json!(detection.count));
    details.insert("kind".into(), serde_json::json!(detection.kind.as_str()));
    details.insert("tool".into(), serde_json::json!(detection.tool_name));
    message.diagnostics.get_or_insert_with(Vec::new).push(
        kiana_ai::types::AssistantMessageDiagnostic {
            kind: "kiana_loop_stop".into(),
            timestamp: now_unix_ms(),
            error: None,
            details: Some(details),
        },
    );
}
