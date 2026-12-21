//! Build the schema exposed to providers and scripts for an MCP tool.

use serde_json::Value;

use super::McpTool;

pub(in crate::builtins::mcp) fn normalized_tool_output_schema(tool: &McpTool) -> Value {
    let raw = tool.output_schema.clone().map_or_else(
        || tool.extra.get("outputSchema").cloned(),
        |schema| Some(Value::Object(schema)),
    );
    super::create_mcp_result_schema_from_raw(raw)
}
