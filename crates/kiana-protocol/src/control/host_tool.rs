//! Wire definitions for tools provided by a headless stream client.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{ProtocolError, string_at};

/// A tool declared by the client during initialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostToolDefinition {
    /// Tool name supplied to the model.
    pub name: String,
    /// Tool description supplied to the model.
    pub description: String,
    /// JSON Schema for the tool arguments.
    #[serde(alias = "inputSchema")]
    pub input_schema: Value,
}

/// Ask the SDK client to execute a registered tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostToolCall {
    /// Registered tool name.
    #[serde(alias = "tool_name", alias = "toolName")]
    pub name: String,
    /// Model-supplied tool arguments.
    pub input: Value,
    /// Model tool-call identifier, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_use_id: Option<String>,
}

impl HostToolCall {
    pub(super) fn from_request_body(body: &Map<String, Value>) -> Result<Self, ProtocolError> {
        let name = body
            .get("name")
            .or_else(|| body.get("tool_name"))
            .or_else(|| body.get("toolName"));
        let tool_use_id = body
            .get("tool_use_id")
            .or_else(|| body.get("toolUseId"))
            .or_else(|| body.get("toolUseID"));
        Ok(Self {
            name: string_at(name, "request.name")?.into(),
            input: body
                .get("input")
                .or_else(|| body.get("args"))
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new())),
            tool_use_id: tool_use_id
                .filter(|value| !value.is_null())
                .map(|value| string_at(Some(value), "request.tool_use_id").map(str::to_owned))
                .transpose()?,
        })
    }
}
