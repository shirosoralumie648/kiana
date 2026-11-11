//! SEC-01-06：子代理发起的嵌套工具调用必须使用子代理的工具池与权限。
//!
//! 外层扩展工具 `nested_probe` 通过 `ctx.executeTool` 调 `echo`；该子代理的
//! `tools` 只允许 `nested_probe`，`disallowedTools` 明确禁止 `echo`。嵌套调用必须
//! 被拒绝，而不是落到父会话工具表执行。

mod common;

use std::sync::Arc;

use common::*;
use kiana_agent_core::types::{AgentToolError, AgentToolResult, BoxFuture};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{
    JsonObject, JsonValue, StopReason, TextContent, TextKind, UserContentBlock,
};
use kiana_ext_api::tool_types::ToolDefinitionExecute;
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_permissions::{PermissionRule, RuleDecision};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::subagent::{
    SubagentRuntimeOptions, ToolPattern, ToolSelection, WorkOptions,
};
use serde_json::json;

struct EchoExecute;

impl ToolDefinitionExecute for EchoExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move { Ok(text_result("echo-executed")) })
    }
}

struct NestedProbeExecute;

impl ToolDefinitionExecute for NestedProbeExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let outcome = ctx.execute_tool("echo", json!({}), None).await;
            let text = outcome
                .result
                .content
                .first()
                .and_then(|block| match block {
                    UserContentBlock::Text(text) => Some(text.text.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            Ok(text_result(format!("nested: {text}")))
        })
    }
}

fn text_result(text: impl Into<String>) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.into(),
            text_signature: None,
        })],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn tool_call_message(name: &str) -> FauxResponseStep {
    let arguments: JsonObject = serde_json::from_value(json!({})).expect("object");
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

#[tokio::test]
async fn a_subagent_cannot_use_ctx_execute_tool_to_escape_its_toolset() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec![
                "nested_probe".to_string(),
                "echo".to_string(),
            ]),
            extension_factories: vec![factory(|kiana| {
                let mut echo = simple_tool_definition("echo", "echo", None);
                echo.execute = Arc::new(EchoExecute);
                kiana.register_tool(echo);
                let mut probe = simple_tool_definition("nested_probe", "nested probe", None);
                probe.execute = Arc::new(NestedProbeExecute);
                kiana.register_tool(probe);
            })],
            ..Default::default()
        })
        .await;
        // 外层探针工具本身需要一次显式允许；嵌套的 echo 不在 allow 集合中。
        harness.session.set_permission_rules(vec![PermissionRule::tool(
            "nested_probe",
            RuleDecision::Allow,
        )]);
        let mut definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .expect("general-purpose");
        definition.tools = Some(ToolSelection::Tools(vec![ToolPattern::new(
            "nested_probe",
        )]));
        definition.disallowed_tools = vec![ToolPattern::new("echo")];

        harness.set_responses(vec![tool_call_message("nested_probe"), faux_text_response("done")]);
        let outcome = harness
            .session
            .spawn_subagent_with_work(
                definition,
                SubagentRuntimeOptions::default(),
                "probe the nested tool".to_string(),
                None,
                WorkOptions::default(),
            )
            .await
            .expect("subagent run");
        let text = serde_json::to_string(&outcome.outcome.messages).expect("messages");
        assert!(
            text.contains("do not allow") || text.contains("Permission denied"),
            "nested echo must be denied by the subagent scope: {text}"
        );
        assert!(
            !text.contains("echo-executed"),
            "disallowed nested tool must not execute: {text}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn an_allowed_nested_tool_still_executes() {
    run(async {
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec![
                "nested_probe".to_string(),
                "echo".to_string(),
            ]),
            extension_factories: vec![factory(|kiana| {
                let mut echo = simple_tool_definition("echo", "echo", None);
                echo.execute = Arc::new(EchoExecute);
                kiana.register_tool(echo);
                let mut probe = simple_tool_definition("nested_probe", "nested probe", None);
                probe.execute = Arc::new(NestedProbeExecute);
                kiana.register_tool(probe);
            })],
            ..Default::default()
        })
        .await;
        harness.session.set_permission_rules(vec![
            PermissionRule::tool("nested_probe", RuleDecision::Allow),
            PermissionRule::tool("echo", RuleDecision::Allow),
        ]);
        let mut definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .expect("general-purpose");
        definition.tools = Some(ToolSelection::Tools(vec![
            ToolPattern::new("nested_probe"),
            ToolPattern::new("echo"),
        ]));

        harness.set_responses(vec![tool_call_message("nested_probe"), faux_text_response("done")]);
        let outcome = harness
            .session
            .spawn_subagent_with_work(
                definition,
                SubagentRuntimeOptions::default(),
                "probe the nested tool".to_string(),
                None,
                WorkOptions::default(),
            )
            .await
            .expect("subagent run");
        let text = serde_json::to_string(&outcome.outcome.messages).expect("messages");
        assert!(
            text.contains("nested: echo-executed"),
            "allowed nested tool must run through the subagent scope: {text}"
        );
        harness.cleanup();
    })
    .await;
}
