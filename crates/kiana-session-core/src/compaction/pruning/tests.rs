use std::collections::HashMap;

use crate::session_manager::{SessionEntry, SessionMessageEntry};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, Message, TextContent, TextKind, ToolCall, ToolResultMessage,
    UserContentBlock,
};

use super::{
    ProtectedToolMatcher, PruneConfig, UselessKind, classify_useless, cleared_with_artifact_notice,
    enforce_aggregate_tool_result_budget, is_complete_read_result,
    plan_aggregate_tool_result_budget, plan_aggregate_tool_result_budget_with_replacements,
    prune_tool_outputs, read_supersede_key, tool_result_message, tool_result_text,
    truncated_notice,
};

#[test]
fn notice_is_precise() {
    assert_eq!(truncated_notice(1234), "[Output truncated - 1234 tokens]");
    assert_eq!(
        cleared_with_artifact_notice("/tmp/a.log"),
        "[Old tool result content cleared; artifact: /tmp/a.log]"
    );
}

#[test]
fn aggregate_budget_keeps_the_newest_result_when_clearing_it_cannot_help() {
    let entries = vec![
        tool_result("old", "bash", &"a".repeat(40_000)),
        tool_result("new", "bash", "fresh output"),
    ];
    let plan = plan_aggregate_tool_result_budget(&entries, 1, None, &PruneConfig::default());
    assert_eq!(plan.cleared.len(), 1, "{plan:?}");
    assert_eq!(plan.cleared[0].entry_id, "old");

    let outcome = enforce_aggregate_tool_result_budget(&entries, 1, None, &PruneConfig::default());
    assert_eq!(outcome.cleared, plan.cleared);
    assert_eq!(
        tool_result_text(tool_result_message(&outcome.entries[1]).unwrap()),
        "fresh output",
        "the newest result must survive the aggregate budget"
    );

    // 不可清除的结果自己就超预算：清掉最新结果也达不到预算，保留它。
    let blocked = vec![
        error_tool_result("err", &"x".repeat(400_000)),
        tool_result("new", "bash", "fresh output"),
    ];
    let plan = plan_aggregate_tool_result_budget(&blocked, 1, None, &PruneConfig::default());
    assert!(plan.cleared.is_empty(), "{plan:?}");

    // 对照：只有一条可清除结果、且清除后（含占位符成本）能达标时必须清除
    // （`skill_paths_plan_wiring` 的 control 用例锁定同一行为）。
    let only = vec![tool_result("only", "bash", &"b".repeat(40_000))];
    let plan = plan_aggregate_tool_result_budget(&only, 1_000, None, &PruneConfig::default());
    assert_eq!(plan.cleared.len(), 1, "{plan:?}");
    assert_eq!(plan.cleared[0].entry_id, "only");

    // 预算小到连占位符都放不下：清掉也超预算，保留。
    let plan = plan_aggregate_tool_result_budget(&only, 1, None, &PruneConfig::default());
    assert!(plan.cleared.is_empty(), "{plan:?}");
}

#[test]
fn edited_results_are_not_cleared_again() {
    let entries = vec![tool_result("old", "bash", &"a".repeat(40_000))];
    let mut replacements = HashMap::new();
    replacements.insert(
        "old".to_string(),
        serde_json::json!("[Old tool result content cleared]"),
    );
    let plan = plan_aggregate_tool_result_budget_with_replacements(
        &entries,
        &replacements,
        1,
        None,
        &PruneConfig::default(),
    );
    assert!(
        plan.cleared.is_empty(),
        "an already-edited result must not be selected again: {plan:?}"
    );
    assert!(
        plan.tokens_after < 50,
        "the projection counts the replacement, not the original: {}",
        plan.tokens_after
    );

    // 对照：没有替换内容时同一条目仍会被清除（占位符成本计入后仍达标）。
    let plan = plan_aggregate_tool_result_budget(&entries, 1_000, None, &PruneConfig::default());
    assert_eq!(plan.cleared.len(), 1);
}

#[test]
fn supersede_key_accepts_string_encoded_numbers() {
    // 持久化的原始参数可能把数字写成字符串（执行前才强转，且不回写消息）。
    // 若按“无 offset/limit”处理，范围读取会被当成整文件读取。
    let bare = serde_json::json!({"path": "src/lib.rs"});
    let string_range = serde_json::json!({"path": "src/lib.rs", "offset": "10", "limit": "20"});
    let numeric_range = serde_json::json!({"path": "src/lib.rs", "offset": 10, "limit": 20});
    assert_eq!(
        read_supersede_key("read", &string_range),
        read_supersede_key("read", &numeric_range)
    );
    assert_ne!(
        read_supersede_key("read", &string_range).unwrap(),
        read_supersede_key("read", &bare).unwrap()
    );
}

#[test]
fn spilled_and_pruned_results_are_not_complete_reads() {
    let complete = tool_result("a", "read", "line 1\nline 2");
    assert!(is_complete_read_result(
        tool_result_message(&complete).unwrap()
    ));

    let spilled = tool_result(
        "b",
        "read",
        "<persisted-output>\nOutput too large (45000 chars).\nPreview (middle elided, up to 40000 chars):\nhead\n… [middle elided: 5000 chars] …\ntail\n</persisted-output>",
    );
    assert!(!is_complete_read_result(
        tool_result_message(&spilled).unwrap()
    ));

    let age_pruned = tool_result("c", "read", "[Output truncated - 7500 tokens]");
    assert!(!is_complete_read_result(
        tool_result_message(&age_pruned).unwrap()
    ));

    let hard_truncated = tool_result(
        "d",
        "read",
        "head\n[output truncated: original 90000 chars]",
    );
    assert!(!is_complete_read_result(
        tool_result_message(&hard_truncated).unwrap()
    ));

    // 完整读取的文件正文里**恰好**包含这些标记（例如本模块自己的源码）不能误判。
    let mentions_markers = tool_result(
        "e",
        "read",
        "docs:\n<persisted-output> is a wrapper\nthe preview says middle elided\n[output truncated: original 1 chars] appears in prose\nlast line",
    );
    assert!(
        is_complete_read_result(tool_result_message(&mentions_markers).unwrap()),
        "markers inside ordinary file content must not be treated as truncation"
    );
}

#[test]
fn supersede_key_distinguishes_ranges() {
    let bare = serde_json::json!({"path": "src/lib.rs"});
    let range = serde_json::json!({"path": "src/lib.rs", "offset": 10, "limit": 20});
    assert_eq!(read_supersede_key("read", &bare).unwrap(), "src/lib.rs");
    assert_ne!(
        read_supersede_key("read", &range).unwrap(),
        read_supersede_key("read", &bare).unwrap()
    );
    assert!(read_supersede_key("read", &serde_json::json!({"path": "skill://x"})).is_none());
}

#[test]
fn useless_classification() {
    assert_eq!(
        classify_useless("grep", "No matches found", None),
        Some(UselessKind::ZeroResultGrep)
    );
    assert_eq!(
        classify_useless("grep", "No matches found in src", None),
        Some(UselessKind::ZeroResultGrep)
    );
    assert_eq!(
        classify_useless("grep", "No matches found in .", None),
        Some(UselessKind::ZeroResultGrep)
    );
    assert_eq!(classify_useless("bash", "No matches found", None), None);
    assert_eq!(
        classify_useless("wait", "Waited 2s, process finished", None),
        Some(UselessKind::Wait)
    );
    assert_eq!(classify_useless("grep", "src/a.rs:1:match", None), None);
    let flagged = serde_json::json!({"useless": true});
    assert_eq!(
        classify_useless("anything", "x", Some(&flagged)),
        Some(UselessKind::Flagged)
    );
}

fn message_entry(id: &str, message: AgentMessage) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: crate::session_manager::SessionMessageType::Marker,
        id: id.to_string(),
        parent_id: None,
        timestamp: String::new(),
        message,
        raw_message: None,
    })
}

fn tool_result(id: &str, tool: &str, text: &str) -> SessionEntry {
    message_entry(
        id,
        AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
            role: kiana_ai::types::ToolResultRole::ToolResult,
            tool_call_id: format!("call-{id}"),
            tool_name: tool.to_string(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: text.to_string(),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        })),
    )
}

fn error_tool_result(id: &str, text: &str) -> SessionEntry {
    let mut entry = tool_result(id, "bash", text);
    if let SessionEntry::Message(message) = &mut entry
        && let AgentMessage::Standard(Message::ToolResult(result)) = &mut message.message
    {
        result.is_error = true;
    }
    entry
}

fn read_call_entry(id: &str, call_id: &str, path: &str) -> SessionEntry {
    message_entry(
        id,
        AgentMessage::Standard(Message::Assistant(kiana_ai::types::AssistantMessage {
            content: vec![AssistantContentBlock::ToolCall(ToolCall {
                kind_tool_call: Default::default(),
                id: call_id.to_string(),
                name: "read".to_string(),
                arguments: serde_json::json!({ "path": path })
                    .as_object()
                    .map(|object| {
                        object
                            .iter()
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect()
                    })
                    .unwrap_or_default(),
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            })],
            ..Default::default()
        })),
    )
}

#[test]
fn small_superseded_and_useless_results_are_not_blanked() {
    // 小结果的占位符比原文更长：即使 protect_tokens / minimum_savings 都是 0，
    // superseded 与 useless 分支也必须保持原样。
    let useless = tool_result("u", "grep", "No matches found");
    let config = PruneConfig {
        protect_tokens: 0,
        minimum_savings: 0,
        ..PruneConfig::default()
    };
    let outcome = prune_tool_outputs(std::slice::from_ref(&useless), &config);
    assert!(!outcome.applied);
    assert_eq!(outcome.entries, vec![useless]);

    let entries = vec![
        read_call_entry("a1", "call-a1", "src/lib.rs"),
        tool_result("r1", "read", "x"),
        read_call_entry("a2", "call-a2", "src/lib.rs"),
        tool_result("r2", "read", "x"),
    ];
    let outcome = prune_tool_outputs(&entries, &config);
    // 不能因为“后面有更新的读取”就把 <50 token 的结果换成占位符。
    assert!(!outcome.applied, "{outcome:?}");
    assert_eq!(outcome.entries, entries);
}

#[test]
fn skill_tool_results_are_protected_from_age_pruning() {
    let big = "skill body ".repeat(10_000);
    let entries = vec![tool_result("s", "skill", &big)];
    let config = PruneConfig {
        protect_tokens: 0,
        minimum_savings: 0,
        ..PruneConfig::default()
    };
    assert!(
        PruneConfig::default()
            .protected_tools
            .iter()
            .any(|matcher| matcher == &ProtectedToolMatcher::ToolName("skill".to_string()))
    );
    let outcome = prune_tool_outputs(&entries, &config);
    assert!(!outcome.applied, "skill result must never be pruned");
    assert_eq!(outcome.entries, entries);
}

fn multimodal_history_entry() -> SessionEntry {
    let mut entry = tool_result("multimodal", "example", "");
    if let SessionEntry::Message(message) = &mut entry
        && let AgentMessage::Standard(Message::ToolResult(result)) = &mut message.message
    {
        let image = |data: &str| {
            UserContentBlock::Image(kiana_ai::types::ImageContent {
                data: data.into(),
                mime_type: "image/png".into(),
                ..Default::default()
            })
        };
        let text = |text: String| {
            UserContentBlock::Text(TextContent {
                text,
                ..Default::default()
            })
        };
        result.content = vec![
            image("image-A"),
            text(format!("caption-one {}\nTOKEN=example_", "a".repeat(9000))),
            image("image-B"),
            text(format!("secret_value caption-two {}", "b".repeat(9000))),
        ];
    }
    entry
}

#[test]
fn historic_archives_keep_block_boundaries_and_redact_split_secrets() {
    use kiana_core::artifact_store::{ArtifactStore, ProjectionArchive};
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let config = PruneConfig {
        archive: Some(ProjectionArchive::new(store.clone(), "scope".into())),
        protect_tokens: 0,
        minimum_savings: 0,
        ..Default::default()
    };
    let entries = vec![multimodal_history_entry()];
    let aggregate = enforce_aggregate_tool_result_budget(&entries, 500, None, &config);
    assert_eq!(aggregate.cleared.len(), 1);
    let age = prune_tool_outputs(&entries, &config);
    assert!(age.applied);
    for entry in [&aggregate.entries[0], &age.entries[0]] {
        let notice = tool_result_text(tool_result_message(entry).unwrap());
        let uri = notice
            .strip_prefix("[archive ")
            .unwrap()
            .split_once(' ')
            .unwrap()
            .0;
        let record = store.read(&store.resolve(uri).unwrap().id).unwrap();
        let image_a = record.find("[image block 0: omitted]").unwrap();
        let text_a = record.find("[text block 1,").unwrap();
        let image_b = record.find("[image block 2: omitted]").unwrap();
        let text_b = record.find("[text block 3,").unwrap();
        assert!(image_a < text_a && text_a < image_b && image_b < text_b);
        assert!(record.contains("caption-one") && record.contains("caption-two"));
        assert!(!record.contains("image-A") && !record.contains("image-B"));
        assert!(!record.contains("example_") && !record.contains("secret_value"));
    }
}

#[test]
fn age_pruning_preserves_zero_budget_reference_as_unverified_data() {
    use kiana_core::artifact_store::{ArtifactStore, ProjectionArchive};
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(dir.path(), "session").unwrap());
    let handle = store
        .save_with_id(
            "scope-0123456789abcdef0123456789abcdef",
            "example",
            "original text",
        )
        .unwrap();
    let mut entry = multimodal_history_entry();
    if let SessionEntry::Message(message) = &mut entry
        && let AgentMessage::Standard(Message::ToolResult(result)) = &mut message.message
    {
        result
            .content
            .retain(|block| matches!(block, UserContentBlock::Image(_)));
        result
            .content
            .insert(1, UserContentBlock::Text(TextContent::default()));
        result.details = Some(
            serde_json::json!({"allTextOmitted": true, "outputArchive": {"uri": handle.uri()}}),
        );
    }
    let config = PruneConfig {
        archive: Some(ProjectionArchive::new(store.clone(), "scope".into())),
        protect_tokens: 0,
        minimum_savings: 0,
        ..Default::default()
    };
    let outcome = prune_tool_outputs(&[entry], &config);
    assert!(outcome.applied);
    let notice = tool_result_text(tool_result_message(&outcome.entries[0]).unwrap());
    let uri = notice
        .strip_prefix("[archive ")
        .unwrap()
        .split_once(' ')
        .unwrap()
        .0;
    let record = store.read(&store.resolve(uri).unwrap().id).unwrap();
    assert!(record.contains("original text reference (unverified)"));
    assert!(record.contains(&handle.uri()));
    assert_eq!(store.read(&handle.id).unwrap(), "original text");
}

#[test]
fn historic_archive_does_not_claim_or_echo_untrusted_malformed_reference() {
    let mut entry = multimodal_history_entry();
    if let SessionEntry::Message(message) = &mut entry
        && let AgentMessage::Standard(Message::ToolResult(result)) = &mut message.message
    {
        result.details = Some(
            serde_json::json!({"allTextOmitted": true, "outputArchive": {"uri": "artifact://not-valid\nTOKEN=unsafe_value"}}),
        );
        let record = super::archive_blocks::archive_text(result);
        assert!(record.contains("no valid reference supplied"));
        assert!(!record.contains("unsafe_value"));
        assert!(!record.contains("not-valid"));
    } else {
        panic!("expected tool result");
    }
}
