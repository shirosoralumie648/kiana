//! 通过宿主执行 MCP 权限工具并解析审批结果。

use std::sync::Arc;

pub use kiana_ai::types::UserContentBlock as McpResultBlock;
use kiana_ext_api::BoxFuture;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

const INVALID_RESULT: &str = "Permission prompt tool returned an invalid result. Expected a single text block param with type=\"text\" and a string text value.";

/// Classification of the tool configured to handle permission requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpToolLookup {
    FoundMcp,
    FoundNonMcp,
    NotFound { available_mcp_tools: Vec<String> },
}

/// Provides tool lookup and execution for an MCP-backed permission handler.
pub trait McpPermissionHost: Send + Sync {
    /// Determines whether the supplied name resolves to an MCP-backed tool.
    fn resolve_tool_kind(&self, name: &str) -> McpToolLookup;

    /// Invokes the selected MCP tool with the permission payload.
    fn execute_mcp_tool(
        &self,
        name: String,
        args: Value,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Vec<McpResultBlock>, String>>;
}

/// Configuration failure detected before the permission handler is used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpPermissionStartupError {
    #[error("Error: tool {name} (passed via --permission-prompt-tool) must be an MCP tool")]
    NotMcp { name: String },
    #[error(
        "Error: MCP tool {name} (passed via --permission-prompt-tool) not found. Available MCP tools: {available}"
    )]
    NotFound { name: String, available: String },
}

/// Asks a configured MCP tool to decide whether another tool call may run.
pub struct McpPermissionHandler {
    name: String,
    host: Arc<dyn McpPermissionHost>,
}

impl McpPermissionHandler {
    /// 构造时不查找工具，以便宿主先完成 MCP 注册。
    pub fn new(name: impl Into<String>, host: Arc<dyn McpPermissionHost>) -> Self {
        Self {
            name: name.into(),
            host,
        }
    }

    /// Checks that the configured permission target resolves to an MCP tool.
    pub fn validate_tool_target(&self) -> Result<(), McpPermissionStartupError> {
        match self.host.resolve_tool_kind(&self.name) {
            McpToolLookup::FoundMcp => Ok(()),
            McpToolLookup::FoundNonMcp => Err(McpPermissionStartupError::NotMcp {
                name: self.name.clone(),
            }),
            McpToolLookup::NotFound {
                available_mcp_tools,
            } => {
                let available = if available_mcp_tools.is_empty() {
                    "none".into()
                } else {
                    available_mcp_tools.join(", ")
                };
                Err(McpPermissionStartupError::NotFound {
                    name: self.name.clone(),
                    available,
                })
            }
        }
    }
}

impl ExternalPermissionHandler for McpPermissionHandler {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            let execute = async {
                // 按名称执行前使用宿主当前的工具定义。
                self.validate_tool_target()
                    .map_err(|error| ExternalPermissionError::InvalidResult(error.to_string()))?;
                let mut input = Map::new();
                input.insert("tool_name".into(), request.tool_name.into());
                input.insert("input".into(), request.input);
                if let Some(tool_use_id) = request.tool_use_id {
                    input.insert("tool_use_id".into(), tool_use_id.into());
                }

                self.host
                    .execute_mcp_tool(self.name.clone(), Value::Object(input), cancel.clone())
                    .await
                    .map_err(ExternalPermissionError::RequestFailed)
            };
            let blocks = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ExternalPermissionError::Aborted),
                result = execute => result?,
            };

            let [McpResultBlock::Text(text)] = blocks.as_slice() else {
                return Err(ExternalPermissionError::InvalidResult(
                    INVALID_RESULT.into(),
                ));
            };
            let result = kiana_json::js_parse::parse(&text.text)
                .map_err(|error| ExternalPermissionError::RequestFailed(error.message))?;
            PermissionPromptOutcome::from_json_value(&result)
                .map_err(|error| ExternalPermissionError::RequestFailed(error.to_string()))
        })
    }
}
