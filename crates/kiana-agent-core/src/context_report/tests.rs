use super::*;
use crate::types::JsonObject;
use kiana_ai::types::{
    AssistantMessage, AssistantRole, StopReason, SystemContent, SystemMessage, TextContent,
    TextKind, Tool,
};

fn model() -> Model {
    Model {
        id: "test-model".to_string(),
        provider: "test".to_string(),
        context_window: Some(100_000),
        ..Model::default()
    }
}

fn custom_message(role: &str, text: &str) -> AgentMessage {
    let object: JsonObject = serde_json::json!({ "role": role, "content": text })
        .as_object()
        .expect("object")
        .clone()
        .into_iter()
        .collect();
    AgentMessage::Custom(Box::new(object))
}

#[test]
fn archived_is_optional_and_not_in_request_totals() {
    let mut report = build_context_report(
        &AgentContext::default(),
        &model(),
        &ContextReportOptions::default(),
    );
    let request_total = report.total_tokens;
    let empty = serde_json::to_value(&report).unwrap();
    assert!(empty.get("archived").is_none());
    let old: ContextReport = serde_json::from_value(empty).unwrap();
    assert!(old.archived.is_empty());
    report.archived.push(ArchivedItem {
        uri: "artifact://1".into(),
        source: "bash".into(),
        tokens: 100,
    });
    let value = serde_json::to_value(&report).unwrap();
    let decoded: ContextReport = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.archived, report.archived);
    assert_eq!(decoded.archived_tokens(), 100);
    assert_eq!(decoded.total_tokens, request_total);
}

#[test]
fn projectable_custom_messages_are_counted_in_the_request() {
    let options = ContextReportOptions::default();
    let base = AgentContext {
        messages: Vec::new(),
        tools: None,
    };
    let with_custom = AgentContext {
        messages: vec![custom_message(
            "system",
            "a long custom system prompt that the real request includes",
        )],
        tools: None,
    };
    let without = build_context_report(&base, &model(), &options);
    let report = build_context_report(&with_custom, &model(), &options);
    assert!(
        report.total_tokens > without.total_tokens,
        "custom system prompt 会进入真实请求，total_tokens 不能漏算"
    );
    assert_eq!(
        report.request_message_count,
        without.request_message_count + 1
    );
    assert_eq!(report.turn_context.len(), 1);
    let turn_context_tokens: u64 = report
        .turn_context
        .iter()
        .map(|segment| segment.tokens)
        .sum();
    assert_eq!(report.turn_context_tokens, turn_context_tokens);
}

#[test]
fn caller_projection_controls_which_custom_messages_reach_the_request() {
    let options = ContextReportOptions::default();
    let context = AgentContext {
        messages: vec![custom_message("compactionSummary", "summary text")],
        tools: None,
    };
    let baseline = build_context_report(&context, &model(), &options);
    let projected =
        build_context_report_with(&context, &model(), &options, |message| match message {
            AgentMessage::Standard(message) => Some(message.clone()),
            AgentMessage::Custom(object) => {
                (object.get("role").and_then(serde_json::Value::as_str)
                    == Some("compactionSummary"))
                .then(|| {
                    Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text("summary text".to_string()),
                        timestamp: 0,
                    })
                })
            }
        });
    assert!(
        projected.total_tokens > baseline.total_tokens,
        "会话层投影会把 compactionSummary 变成 user 文本，报告必须跟随"
    );
    assert_eq!(
        projected.request_message_count,
        baseline.request_message_count + 1
    );
}

#[test]
fn tools_declared_in_system_messages_are_counted_once() {
    let tool = Tool {
        name: "bash".to_string(),
        description: "run commands".to_string(),
        parameters: serde_json::json!({ "type": "object" }),
        constrained_sampling: None,
    };
    let system = AgentMessage::Standard(Message::System(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text("system".to_string()),
        sections: None,
        tools_added: Some(vec![tool.clone()]),
        tools_removed: None,
        timestamp: 1,
    }));
    struct NoopTool;
    impl crate::types::AgentToolExecute for NoopTool {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: serde_json::Value,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<crate::types::AgentToolUpdateCallback>,
        ) -> crate::types::BoxFuture<
            'a,
            Result<crate::types::AgentToolResult<serde_json::Value>, crate::types::AgentToolError>,
        > {
            Box::pin(async {
                Err(crate::types::AgentToolError {
                    message: "unused".to_string(),
                    name: None,
                    stack: None,
                })
            })
        }
    }
    let agent_tool = crate::types::AgentTool {
        name: "bash".to_string(),
        label: "bash".to_string(),
        description: "run commands".to_string(),
        parameters: serde_json::json!({ "type": "object" }),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: std::sync::Arc::new(NoopTool),
    };
    let context = AgentContext {
        messages: vec![system],
        tools: Some(vec![agent_tool]),
    };
    let report = build_context_report(&context, &model(), &ContextReportOptions::default());
    assert!(
        report
            .tools
            .iter()
            .all(|segment| segment.label != "tool:bash"),
        "toolsAdded 已经统计过的工具不能重复计入顶层 tools"
    );
}

#[test]
fn pending_assistant_messages_live_in_turn_context() {
    let assistant = AssistantMessage {
        role: AssistantRole::Assistant,
        content: vec![AssistantContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: "streaming…".to_string(),
            text_signature: None,
        })],
        stop_reason: StopReason::Pending,
        ..AssistantMessage::default()
    };
    let context = AgentContext {
        messages: vec![AgentMessage::Standard(Message::Assistant(assistant))],
        tools: None,
    };
    let report = build_context_report(&context, &model(), &ContextReportOptions::default());
    assert!(
        report
            .turn_context
            .iter()
            .any(|segment| segment.role == "assistant"),
        "Pending assistant 应出现在 turn_context"
    );
    assert!(
        report
            .segments
            .iter()
            .all(|segment| segment.role != "assistant"),
        "segments 里不能出现 kind 为 TurnContext 的分段"
    );
}
