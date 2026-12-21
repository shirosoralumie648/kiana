use super::*;
use kiana_ai::types::{
    AssistantMessage, Context, SystemContent, SystemMessage, TextContent, ToolCall,
    ToolResultMessage, Usage, UserMessage,
};
use kiana_config::settings::WorkIntervention;

fn assistant(text: &str) -> Message {
    Message::Assistant(AssistantMessage {
        stop_reason: StopReason::Stop,
        content: vec![AssistantContentBlock::Text(TextContent {
            text: text.into(),
            ..Default::default()
        })],
        timestamp: 2,
        ..Default::default()
    })
}
fn user(text: &str) -> Message {
    Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text(text.into()),
        timestamp: 1,
    })
}
fn sample() -> TranscriptContext {
    let system = Message::System(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text("zone-a-secret".into()),
        sections: None,
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    });
    let tool = Message::Assistant(AssistantMessage {
        content: vec![AssistantContentBlock::ToolCall(ToolCall {
            name: "read-private".into(),
            id: "tool-123".into(),
            ..Default::default()
        })],
        stop_reason: StopReason::ToolUse,
        ..Default::default()
    });
    let result: Message = Message::ToolResult(ToolResultMessage {
        role: Default::default(),
        tool_call_id: "tool-123".into(),
        tool_name: "read-private".into(),
        content: Vec::new(),
        details: None,
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 3,
        duration_ms: None,
    });
    TranscriptContext::from_normalized(Context {
        messages: vec![
            system,
            user("older private goal"),
            assistant("历史背景。旧的讨论。"),
            tool.clone(),
            result,
            assistant("必须保留 API。"),
            assistant("旧方案。另一个决定。"),
            user("latest private correction"),
            assistant("current private reply"),
            tool,
        ],
        ..Default::default()
    })
}
fn edit(peek: &Peek, indices: &[usize], op: Operation, text: Option<&str>) -> Change {
    Change {
        op,
        targets: indices
            .iter()
            .map(|&i| peek.segments[i].id.clone())
            .collect(),
        text: text.map(str::to_owned),
        reason: "历史讨论已结束".into(),
    }
}

#[test]
fn locked_messages_tools_and_pending_calls_are_never_targets_or_excerpts() {
    let request = sample();
    let peek = Peek::inspect(&request).unwrap();
    let summary = kiana_json::stringify_native(&serde_json::to_value(&peek).unwrap());
    for word in ["secret", "private", "必须", "tool-123"] {
        assert!(!summary.contains(word));
    }
    for i in [0, 1, 3, 4, 5, 7, 8, 9] {
        for op in [Operation::Delete, Operation::Pin, Operation::Rewrite] {
            let change = edit(&peek, &[i], op, None);
            assert!(ShadowEdit::preview(&request, &peek.base, &[change], 4).is_err());
        }
        assert!(
            ShadowEdit::preview(
                &request,
                &peek.base,
                &[edit(&peek, &[2, i], Operation::Merge, Some("历史背景。"))],
                4
            )
            .is_err()
        );
    }
    let mut signed = request.clone();
    let Message::Assistant(reply) = &mut signed.0.messages[2] else {
        unreachable!()
    };
    let AssistantContentBlock::Text(block) = &mut reply.content[0] else {
        unreachable!()
    };
    block.text_signature = Some("provider-private".into());
    assert!(!Peek::inspect(&signed).unwrap().segments[2].editable);
}

#[test]
fn shadow_is_exact_for_delete_rewrite_pin_and_merge_and_checks_all_bytes() {
    let request = sample();
    let original = encoded(&request).unwrap();
    let peek = Peek::inspect(&request).unwrap();
    for change in [
        edit(&peek, &[2], Operation::Delete, None),
        edit(&peek, &[2], Operation::Rewrite, Some("历史背景。")),
        edit(
            &peek,
            &[2, 6],
            Operation::Merge,
            Some("历史背景。\n另一个决定。"),
        ),
        edit(&peek, &[2], Operation::Pin, None),
    ] {
        let shadow = ShadowEdit::preview(&request, &peek.base, &[change], 4).unwrap();
        let result = shadow.enforce(&request).unwrap();
        assert_eq!(
            shadow.expected_bytes(),
            encoded(&result).unwrap().as_bytes()
        );
        assert_eq!(Peek::inspect(&result).unwrap().base, shadow.diff().after);
        assert_ne!(shadow.diff().after, peek.base);
        assert_eq!(original, encoded(&request).unwrap());
        assert_eq!(result.0.messages.last(), request.0.messages.last());
        assert!(
            result
                .0
                .messages
                .windows(2)
                .any(|pair| pair == &request.0.messages[3..5])
        );
        let mut stale = request.clone();
        let Message::System(system) = &mut stale.0.messages[0] else {
            unreachable!()
        };
        system.tools_added = Some(vec![]);
        assert!(shadow.enforce(&stale).is_err());
    }
}

#[test]
fn rejects_changed_scope_invented_text_reordered_targets_and_duplicate_operations() {
    let request = sample();
    let peek = Peek::inspect(&request).unwrap();
    let delete = edit(&peek, &[2], Operation::Delete, None);
    let mut empty = delete.clone();
    empty.reason.clear();
    for changes in [
        vec![delete.clone(), delete.clone()],
        vec![empty],
        vec![edit(&peek, &[2], Operation::Rewrite, Some("背景。"))],
        vec![edit(&peek, &[2], Operation::Rewrite, Some("新增指令"))],
        vec![edit(&peek, &[6, 2], Operation::Merge, Some("历史背景。"))],
    ] {
        assert!(ShadowEdit::preview(&request, &peek.base, &changes, 4).is_err());
    }
    assert!(ShadowEdit::preview(&request, "stale", &[delete], 4).is_err());
}

#[test]
fn side_model_sees_only_candidates_and_cannot_override_intervention_or_billing() {
    let request = sample();
    let peek = Peek::inspect(&request).unwrap();
    let prepare = |tier| ContextManager::prepare(&peek, "private-work", "测试任务", tier).unwrap();
    let light = prepare(WorkIntervention::Light);
    for word in ["private", "tool-123", "必须", "zone-a-secret"] {
        assert!(!light.prompt.contains(word));
    }
    let pair = r#"{"edits":[{"op":"merge","targets":[0,1],"reason":"合并","text":"历史背景。"}]}"#;
    assert!(light.parse(pair).is_err());
    for raw in [
        r#"{"edits":[{"op":"pin","targets":[0],"reason":"越权"}]}"#,
        r#"{"edits":[{"op":"delete","targets":[9],"reason":"无效"}]}"#,
        r#"{"edits":[],"system":true}"#,
    ] {
        assert!(light.parse(raw).is_err());
    }
    let medium = prepare(WorkIntervention::Medium);
    let changes = medium.parse(pair).unwrap();
    ShadowEdit::preview(&request, &peek.base, &changes, 2).unwrap();
    assert!(ShadowEdit::preview(&request, &peek.base, &changes, 1).is_err());
    let mut usage = Usage::default();
    assert_eq!(ManagerUsage::from_usage(&usage, 10).provider_usd, None);
    usage.cost.total = 0.1;
    assert_eq!(
        ManagerUsage::from_usage(&usage, 12).estimated_usd,
        Some(0.1)
    );
    usage.cost.total_from_provider = Some(true);
    assert_eq!(ManagerUsage::from_usage(&usage, 15).provider_usd, Some(0.1));
}
