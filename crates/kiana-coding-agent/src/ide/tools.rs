//! 通过宿主扩展注册 IDE 工具。

use std::sync::Arc;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::{
    ExtensionApi, ExtensionFactory, ExtensionToolContextApi, InlineExtension,
};
use kiana_session::integrations::ide::{IdeIntegrationError, IdeRuntimeHandle};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::diagnostics::{DiagnosticFile, format_diagnostics};

/// 按诊断设置决定是否注册 `ide_diagnostics`。
pub fn ide_tools_extension(
    runtime: IdeRuntimeHandle,
    diagnostics_enabled: bool,
    max_summary_chars: usize,
) -> InlineExtension {
    let factory: ExtensionFactory = Arc::new(move |api: Arc<dyn ExtensionApi>| {
        let runtime = Arc::clone(&runtime);
        Box::pin(async move {
            if diagnostics_enabled && runtime.status().await.connected {
                api.register_tool(ide_diagnostics_tool_definition(runtime, max_summary_chars));
            }
        })
    });
    InlineExtension::Named {
        name: "ide-tools".to_string(),
        factory,
        hidden: Some(true),
        replaceable: None,
        builtin: None,
    }
}

/// 构造诊断工具定义，供宿主扩展和嵌入方使用。
pub fn ide_diagnostics_tool_definition(
    runtime: IdeRuntimeHandle,
    max_summary_chars: usize,
) -> ToolDefinition {
    ToolDefinition {
        name: "ide_diagnostics".to_string(),
        label: "IDE Diagnostics".to_string(),
        description: "Get diagnostics from the connected IDE for one file URI or all files."
            .to_string(),
        prompt_snippet: Some("Get errors and warnings from the connected IDE".to_string()),
        prompt_guidelines: None,
        parameters: json!({
            "type": "object",
            "properties": {
                "uri": { "type": "string", "description": "Optional file URI" },
            },
            "additionalProperties": false,
        }),
        constrained_sampling: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: None,
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(DiagnosticsExecute {
            runtime,
            max_summary_chars,
        }),
        render_shell: None,
        prepare_arguments: None,
        render_call: None,
        render_result: None,
    }
}

struct DiagnosticsExecute {
    runtime: IdeRuntimeHandle,
    max_summary_chars: usize,
}

impl ToolDefinitionExecute for DiagnosticsExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let cancel = signal.cloned().unwrap_or_default();
            let params = params
                .get("uri")
                .map_or_else(|| json!({}), |uri| json!({ "uri": uri }));
            let result = self
                .runtime
                .request("ide/getDiagnostics", params, &cancel)
                .await;
            let (text, details, is_error) = match result {
                Ok(files) => match Vec::<DiagnosticFile>::deserialize(&files) {
                    Ok(parsed) => (
                        format_diagnostics(&parsed, self.max_summary_chars),
                        json!({ "files": files }),
                        None,
                    ),
                    Err(_) => invalid_diagnostics(),
                },
                Err(IdeIntegrationError::Protocol(_)) => invalid_diagnostics(),
                Err(IdeIntegrationError::NotConnected) => (
                    "IDE not connected. Launch an IDE with the Kiana/Claude extension.".to_string(),
                    Value::Null,
                    Some(true),
                ),
                Err(error) => (error.to_string(), Value::Null, Some(true)),
            };
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text,
                    text_signature: None,
                })],
                details,
                is_error,
                structured_content: None,
                usage: None,
                terminate: None,
            })
        })
    }
}

fn invalid_diagnostics() -> (String, Value, Option<bool>) {
    (
        "IDE returned invalid diagnostics".to_string(),
        Value::Null,
        Some(true),
    )
}
