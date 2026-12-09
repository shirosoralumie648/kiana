//! Decodes host tool definitions and maps tool replies to headless stream results.

use std::sync::Arc;

use kiana_agent_core::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_protocol::control::{
    ControlRequestPayload, ControlResponse, HostToolCall, HostToolDefinition,
};
use kiana_protocol::{ErrorInfo, ProtocolErrorCode};
use kiana_session::agent_session::validate_structured_output_schema;
use kiana_session_core::work_protocol::sanitize::sanitize_text;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::stdio_control::StdioControl;

pub(super) fn invalid_request(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ProtocolErrorCode::InvalidRequest, message, false)
}

pub(super) fn definitions(
    definitions: &[HostToolDefinition],
    control: &StdioControl,
    input_closed: &CancellationToken,
    max_line_bytes: usize,
) -> Result<Vec<ToolDefinition>, ErrorInfo> {
    definitions
        .iter()
        .map(|definition| {
            let name = &definition.name;
            if name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err(invalid_request(format!("Invalid host tool name {name:?}")));
            }
            let schema = &definition.input_schema;
            validate_structured_output_schema(schema).map_err(|error| {
                invalid_request(format!("Invalid schema for host tool {name:?}: {error}"))
            })?;
            Ok(ToolDefinition {
                name: name.clone(),
                label: name.clone(),
                description: definition.description.clone(),
                parameters: schema.clone(),
                prompt_snippet: None,
                prompt_guidelines: None,
                constrained_sampling: None,
                prepare_arguments: None,
                output_schema: None,
                exposure: None,
                namespace: None,
                reaches_tools: None,
                annotations: None,
                default_active: None,
                prepare_loadout: None,
                execution_mode: None,
                execute: Arc::new(HostTool {
                    name: name.clone(),
                    control: control.clone(),
                    input_closed: input_closed.clone(),
                    max_line_bytes,
                }),
                #[cfg(feature = "tui")]
                render_shell: None,
                #[cfg(feature = "tui")]
                render_call: None,
                #[cfg(feature = "tui")]
                render_result: None,
            })
        })
        .collect()
}

struct HostTool {
    name: String,
    control: StdioControl,
    input_closed: CancellationToken,
    max_line_bytes: usize,
}

impl ToolDefinitionExecute for HostTool {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            if self.input_closed.is_cancelled() {
                return Err(tool_error("Host tool input is closed"));
            }
            let request = ControlRequestPayload::CallHostTool(HostToolCall {
                name: self.name.clone(),
                input: params,
                tool_use_id: Some(tool_call_id.to_owned()),
            });
            let response = tokio::select! {
                biased;
                response = self.control.request(request, signal.cloned().unwrap_or_default(), Some(self.max_line_bytes)) => {
                    response.map_err(|error| tool_error(error.to_string()))?
                }
                () = self.input_closed.cancelled() => return Err(tool_error("Host tool input is closed")),
            };
            match response {
                ControlResponse::Success { response, .. } => decode_result(response, tool_call_id),
                ControlResponse::Error { error, .. } => Err(host_response_error(&error)),
            }
        })
    }
}

fn host_response_error(error: &str) -> AgentToolError {
    const ERROR_LIMIT_BYTES: usize = 4 * 1024;
    let sanitized = sanitize_text(error, &[]);
    let message = sanitized.trim();
    if message.is_empty() {
        return tool_error("Host tool execution failed");
    }
    tool_error(&message[..message.floor_char_boundary(ERROR_LIMIT_BYTES)])
}

fn decode_result(
    response: Option<Value>,
    tool_call_id: &str,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    let response = response
        .and_then(|value| value.as_object().cloned())
        .ok_or_else(|| tool_error("Invalid host tool response: expected an object"))?;
    if let Some(id) = response.get("tool_use_id").filter(|id| !id.is_null())
        && id.as_str() != Some(tool_call_id)
    {
        return Err(tool_error(
            "Invalid host tool response: tool_use_id does not match",
        ));
    }
    let content = response
        .get("content")
        .ok_or_else(|| tool_error("Invalid host tool response: missing content"))?;
    let is_error = response
        .get("is_error")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| tool_error("Invalid host tool response: is_error must be boolean"))
        })
        .transpose()?;
    let text = match content {
        Value::String(text) => text.clone(),
        value => kiana_json::stringify_native(value),
    };
    Ok(AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details: Value::Null,
        structured_content: None,
        usage: None,
        is_error,
        terminate: None,
    })
}

fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_error_is_sanitized_and_bounded_on_a_utf8_boundary() {
        let message = format!(
            "\x1b[31mTicket API failed\x1b[0m password=top-secret {}",
            "海".repeat(4096)
        );
        let error = host_response_error(&message);
        assert!(error.message.starts_with("Ticket API failed [redacted] 海"));
        assert!(!error.message.contains("top-secret"));
        assert!((4094..=4096).contains(&error.message.len()));
        assert_eq!(
            host_response_error("\x1b[0m  ").message,
            "Host tool execution failed"
        );
    }
}
