//! Immutable tool views over evidence supplied by the orchestrator.

use std::sync::Arc;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture, ReplayPolicy,
};
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::critic::CriticInput;

pub(super) fn evidence_tools(input: &CriticInput) -> Vec<AgentTool> {
    [
        (
            "view_diff",
            "View the submitted Git diff",
            input.git_diff.clone(),
        ),
        (
            "list_touched_files",
            "List the changed paths in the submitted evidence",
            kiana_json::stringify_native(&json!(input.touched_files)),
        ),
        (
            "view_test_summary",
            "View the submitted test output summary",
            input.test_output_summary.clone(),
        ),
    ]
    .into_iter()
    .map(|(name, description, content)| AgentTool {
        name: name.to_owned(),
        label: name.to_owned(),
        description: description.to_owned(),
        parameters: json!({"type": "object", "additionalProperties": false}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: Some(ReplayPolicy::Safe),
        execute: Arc::new(EvidenceView(content)),
    })
    .collect()
}

struct EvidenceView(String);

impl AgentToolExecute for EvidenceView {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            if !params.as_object().is_some_and(serde_json::Map::is_empty) {
                return Err(AgentToolError {
                    message: "evidence views do not accept arguments".to_owned(),
                    name: None,
                    stack: None,
                });
            }
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: self.0.clone(),
                    text_signature: None,
                })],
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}
