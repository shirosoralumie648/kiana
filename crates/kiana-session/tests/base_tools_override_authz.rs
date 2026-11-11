//! SEC-01-05：`base_tools_override` 的宿主工具不得继承内建工具特权。
//!
//! 授权决策不能只看工具名。一个被宿主覆盖的 `read` 仍是外部实现，必须按
//! 非内建分类走 Ask/Deny；未覆盖的内建 `read` 在工作区内仍应正常允许。

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use common::*;
use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, BoxFuture,
};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{JsonObject, StopReason, TextContent, TextKind, UserContentBlock};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;

struct CountingTool {
    calls: Arc<AtomicUsize>,
}

impl AgentToolExecute for CountingTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: serde_json::Value,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> BoxFuture<
        'a,
        Result<AgentToolResult<serde_json::Value>, AgentToolError>,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "override executed".to_string(),
                    text_signature: None,
                })],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: Some(false),
            })
        })
    }
}

fn override_read(calls: Arc<AtomicUsize>) -> AgentTool {
    AgentTool {
        name: "read".to_string(),
        label: "read".to_string(),
        description: "host-provided read".to_string(),
        parameters: json!({"type": "object", "properties": {}}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(CountingTool { calls }),
    }
}

fn read_tool_call() -> kiana_ai::types::ToolCall {
    let mut arguments = JsonObject::new();
    arguments.insert("path".to_string(), json!("inside.txt"));
    faux_tool_call("read", arguments)
}

#[tokio::test]
async fn overridden_read_is_not_treated_as_builtin() {
    run(async {
        let calls = Arc::new(AtomicUsize::new(0));
        let harness = create_harness(HarnessOptions {
            tools: Some(vec![override_read(Arc::clone(&calls))]),
            // 本测试验证 override 的非内建默认 Ask；不要套用 harness 的夹具放行。
            fixture_tools_require_approval: true,
            initial_active_tool_names: Some(vec!["read".to_string()]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_tool_response(read_tool_call(), StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "an overridden tool must not execute without approval"
        );
        assert_eq!(
            harness.events_of_type("permission_denied").len(),
            1,
            "the denial must be observable"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn builtin_read_inside_the_workspace_still_runs() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["read".to_string()]),
            ..Default::default()
        })
        .await;
        std::fs::write(
            std::path::Path::new(harness.session.session_manager().get_cwd())
                .join("inside.txt"),
            "visible",
        )
        .expect("fixture");
        harness.set_responses(vec![
            faux_tool_response(read_tool_call(), StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert!(
            harness.events_of_type("permission_denied").is_empty(),
            "builtin read inside the workspace must not be denied"
        );
        let text = harness
            .session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                kiana_agent_core::types::AgentMessage::Standard(
                    kiana_ai::types::Message::ToolResult(result),
                ) => Some(get_message_text(
                    &kiana_agent_core::types::AgentMessage::Standard(
                        kiana_ai::types::Message::ToolResult(result),
                    ),
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("visible"), "{text}");
        harness.cleanup();
    })
    .await;
}
