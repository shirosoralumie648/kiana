//! 内置 Kiana 用户文档查询工具（`internal_docs`）：离线读取编译进程序的用户文档。

use std::sync::Arc;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::{ExtensionFactory, ExtensionToolContextApi, InlineExtension};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TOOL_DESCRIPTION: &str = "Read Kiana's built-in user documentation offline (embedded in this binary, so it matches the running version). \
Use it before answering any question about how to use or configure Kiana itself (MCP servers, keybindings, permissions/read-only mode, settings, CLI, skills, etc.). \
Pass topic (a page slug such as \"mcp\", \"keybindings\", \"permissions\", with optional .md) to read that page, or query (a question or keywords, e.g. \"怎么添加 MCP 服务器\") to search pages. \
Omit both to list all available topics. Use offset and max_chars to page through long pages. Quote concrete commands and setting names from the result in your answer.";

pub fn internal_docs_extension() -> InlineExtension {
    let factory: ExtensionFactory = Arc::new(move |api| {
        Box::pin(async move {
            api.register_tool(internal_docs_tool_definition());
        })
    });
    InlineExtension::Named {
        name: "internal-docs".to_owned(),
        factory,
        hidden: Some(true),
        replaceable: None,
        builtin: None,
    }
}

fn internal_docs_tool_definition() -> ToolDefinition {
    ToolDefinition {
        name: "internal_docs".to_owned(),
        label: "Kiana Docs".to_owned(),
        description: TOOL_DESCRIPTION.to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "topic": {
                    "type": "string",
                    "description": "Document slug or file name, e.g. mcp, keybindings, permissions, or docs/wiki/user/mcp.md"
                },
                "query": {
                    "type": "string",
                    "description": "Keywords or question to search when topic is not given"
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Character offset into the page (default 0)"
                },
                "max_chars": {
                    "type": "integer",
                    "minimum": 200,
                    "description": "Maximum characters to return (default 16000, max 64000)"
                }
            },
            "additionalProperties": false,
        }),
        prompt_snippet: None,
        prompt_guidelines: None,
        constrained_sampling: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(InternalDocsTool),
        render_shell: None,
        prepare_arguments: None,
        render_call: None,
        render_result: None,
    }
}

struct InternalDocsTool;

fn run_internal_docs(params: &Value) -> String {
    let topic = params.get("topic").and_then(Value::as_str);
    let query = params.get("query").and_then(Value::as_str);
    let offset = params
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(usize::MAX as u64) as usize;
    let max_chars = params
        .get("max_chars")
        .and_then(Value::as_u64)
        .map(|v| usize::try_from(v).unwrap_or(usize::MAX));
    kiana_resources::internal_docs::query_internal_docs(topic, query, offset, max_chars).0
}

impl ToolDefinitionExecute for InternalDocsTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let cancelled = signal.is_some_and(CancellationToken::is_cancelled);
            let text = if cancelled {
                "internal_docs call cancelled".to_owned()
            } else {
                run_internal_docs(&params)
            };
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text,
                    text_signature: None,
                })],
                details: Value::Null,
                is_error: if cancelled { Some(true) } else { None },
                structured_content: None,
                usage: None,
                terminate: None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_is_default_active_and_uses_non_path_params() {
        let def = internal_docs_tool_definition();
        assert_eq!(def.name, "internal_docs");
        assert_eq!(def.default_active, Some(true));
        let props = def.parameters.get("properties").expect("properties");
        assert!(props.get("path").is_none());
        assert!(props.get("file_path").is_none());
        assert!(props.get("topic").is_some());
        assert!(props.get("query").is_some());
        for (name, property) in props.as_object().expect("properties object") {
            let description = property
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !description.trim().is_empty(),
                "internal_docs parameter {name} is missing a non-empty description"
            );
        }
    }

    #[test]
    fn run_internal_docs_finds_commands_for_acceptance_questions() {
        for (query, needle) in [
            ("怎么添加 MCP 服务器", "kiana mcp add"),
            ("怎么改快捷键", "keybindings.json"),
            ("怎么设成只读", "kiana --permission-mode read-only"),
        ] {
            let text = run_internal_docs(&json!({"query": query, "max_chars": 40_000}));
            assert!(text.contains(needle), "{query} missing {needle}");
        }
        let page = run_internal_docs(&json!({"topic": "permissions"}));
        assert!(page.contains("kiana --permission-mode read-only"));
        let catalog = run_internal_docs(&json!({}));
        assert!(catalog.contains("keybindings"));
    }
}
