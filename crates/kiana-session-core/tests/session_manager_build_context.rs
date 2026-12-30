//! TS: `test/session-manager/build-context.test.ts`（15 例）。
//!
//! 每个 `it` 的标题原样保留在测试函数文档注释里。

use crate::common;

use common::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{Message, UserContent};
use kiana_session_core::session_manager::{
    FileEntry, LeafId, ModelRef, SessionContext, SessionEntry, build_context_entries,
    build_session_context, parse_session_entries,
};

fn msg(id: &str, parent_id: Option<&str>, role: &str, text: &str) -> SessionEntry {
    let message = if role == "user" {
        user_message(text, 1)
    } else {
        assistant_message_full(text, 1)
    };
    message_entry(id, parent_id, "2025-01-01T00:00:00Z", message)
}

fn context(entries: &[SessionEntry], leaf_id: LeafId<'_>) -> SessionContext {
    build_session_context(entries, leaf_id, None)
}

fn roles(context: &SessionContext) -> Vec<&str> {
    context.messages.iter().map(AgentMessage::role).collect()
}

fn user_text(message: &AgentMessage) -> &str {
    match message {
        AgentMessage::Standard(Message::User(user)) => match &user.content {
            UserContent::Text(text) => text,
            UserContent::Blocks(_) => panic!("expected string user content"),
        },
        other => panic!("expected user message, got {other:?}"),
    }
}

fn assistant_text(message: &AgentMessage) -> &str {
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => match assistant.content.first() {
            Some(kiana_ai::types::AssistantContentBlock::Text(text)) => &text.text,
            _ => panic!("expected text block"),
        },
        other => panic!("expected assistant message, got {other:?}"),
    }
}

fn summary_field(message: &AgentMessage, field: &str) -> String {
    let value = message_json(message);
    value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("missing field {field} in {value}"))
        .to_string()
}

mod trivial_cases {
    use super::*;

    /// TS: "empty entries returns empty context"
    #[test]
    fn empty_entries_returns_empty_context() {
        let ctx = context(&[], LeafId::Unspecified);
        assert!(ctx.messages.is_empty());
        assert_eq!(ctx.thinking_level, "off");
        assert!(ctx.model.is_none());
    }

    /// TS: "single user message"
    #[test]
    fn single_user_message() {
        let entries = vec![msg("1", None, "user", "hello")];
        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(ctx.messages.len(), 1);
        assert_eq!(ctx.messages[0].role(), "user");
    }

    /// TS: "simple conversation"
    #[test]
    fn simple_conversation() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            msg("2", Some("1"), "assistant", "hi there"),
            msg("3", Some("2"), "user", "how are you"),
            msg("4", Some("3"), "assistant", "great"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(ctx.messages.len(), 4);
        assert_eq!(roles(&ctx), ["user", "assistant", "user", "assistant"]);
    }

    /// TS: "tracks thinking level changes"
    #[test]
    fn tracks_thinking_level_changes() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            thinking_level_entry("2", Some("1"), "high"),
            msg("3", Some("2"), "assistant", "thinking hard"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(ctx.thinking_level, "high");
        assert_eq!(ctx.messages.len(), 2);
    }

    /// TS: "tracks model from assistant message"
    #[test]
    fn tracks_model_from_assistant_message() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            msg("2", Some("1"), "assistant", "hi"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(
            ctx.model,
            Some(ModelRef {
                provider: "anthropic".to_string(),
                model_id: "claude-test".to_string(),
            })
        );
    }

    /// TS: "tracks model from model change entry"
    #[test]
    fn tracks_model_from_model_change_entry() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            model_change_entry("2", Some("1"), "openai", "gpt-4"),
            msg("3", Some("2"), "assistant", "hi"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);
        // assistant 消息覆盖 model_change。
        assert_eq!(
            ctx.model,
            Some(ModelRef {
                provider: "anthropic".to_string(),
                model_id: "claude-test".to_string(),
            })
        );
    }
}

mod with_compaction {
    use super::*;

    /// TS: "includes summary before kept messages"
    #[test]
    fn includes_summary_before_kept_messages() {
        let entries = vec![
            msg("1", None, "user", "first"),
            msg("2", Some("1"), "assistant", "response1"),
            msg("3", Some("2"), "user", "second"),
            msg("4", Some("3"), "assistant", "response2"),
            compaction_entry("5", Some("4"), "Summary of first two turns", "3"),
            msg("6", Some("5"), "user", "third"),
            msg("7", Some("6"), "assistant", "response3"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);

        // summary + 保留的 (3,4) + 之后的 (6,7) = 5 条消息。
        assert_eq!(ctx.messages.len(), 5);
        assert!(summary_field(&ctx.messages[0], "summary").contains("Summary of first two turns"));
        assert_eq!(user_text(&ctx.messages[1]), "second");
        assert_eq!(assistant_text(&ctx.messages[2]), "response2");
        assert_eq!(user_text(&ctx.messages[3]), "third");
        assert_eq!(assistant_text(&ctx.messages[4]), "response3");
    }

    /// TS: "handles compaction keeping from first message"
    #[test]
    fn handles_compaction_keeping_from_first_message() {
        let entries = vec![
            msg("1", None, "user", "first"),
            msg("2", Some("1"), "assistant", "response"),
            compaction_entry("3", Some("2"), "Empty summary", "1"),
            msg("4", Some("3"), "user", "second"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);

        // summary + 全部消息 (1,2,4)。
        assert_eq!(ctx.messages.len(), 4);
        assert!(summary_field(&ctx.messages[0], "summary").contains("Empty summary"));
    }

    /// TS: "multiple compactions uses latest"
    #[test]
    fn multiple_compactions_uses_latest() {
        let entries = vec![
            msg("1", None, "user", "a"),
            msg("2", Some("1"), "assistant", "b"),
            compaction_entry("3", Some("2"), "First summary", "1"),
            msg("4", Some("3"), "user", "c"),
            msg("5", Some("4"), "assistant", "d"),
            compaction_entry("6", Some("5"), "Second summary", "4"),
            msg("7", Some("6"), "user", "e"),
        ];
        let ctx = context(&entries, LeafId::Unspecified);

        // 使用第二个 summary，从 4 开始保留。
        assert_eq!(ctx.messages.len(), 4);
        assert!(summary_field(&ctx.messages[0], "summary").contains("Second summary"));
    }

    /// TS: "buildContextEntries returns compaction-aware entries including custom entries"
    #[test]
    fn build_context_entries_returns_compaction_aware_entries_including_custom_entries() {
        let entries = vec![
            msg("1", None, "user", "first"),
            custom_entry(
                "2",
                Some("1"),
                "old-state",
                Some(serde_json::json!({"hidden": true})),
            ),
            msg("3", Some("2"), "assistant", "response1"),
            custom_entry(
                "4",
                Some("3"),
                "kept-card",
                Some(serde_json::json!({"title": "Kept"})),
            ),
            msg("5", Some("4"), "user", "second"),
            compaction_entry("6", Some("5"), "Summary", "4"),
            custom_entry(
                "7",
                Some("6"),
                "after-card",
                Some(serde_json::json!({"title": "After"})),
            ),
            msg("8", Some("7"), "assistant", "response2"),
        ];

        let ids: Vec<String> = build_context_entries(&entries, LeafId::Unspecified, None)
            .iter()
            .map(|entry| entry.id().to_string())
            .collect();
        assert_eq!(ids, ["6", "4", "5", "7", "8"]);

        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(roles(&ctx), ["compactionSummary", "user", "assistant"]);
    }

    /// TS: "keeps settings from the full path after compaction"
    #[test]
    fn keeps_settings_from_the_full_path_after_compaction() {
        let entries = vec![
            msg("1", None, "user", "first"),
            thinking_level_entry("2", Some("1"), "high"),
            msg("3", Some("2"), "assistant", "response1"),
            msg("4", Some("3"), "user", "second"),
            compaction_entry("5", Some("4"), "Summary", "4"),
        ];

        let ctx = context(&entries, LeafId::Unspecified);
        assert_eq!(ctx.thinking_level, "high");
        assert_eq!(roles(&ctx), ["compactionSummary", "user"]);
    }
}

mod with_branches {
    use super::*;

    /// TS: "follows path to specified leaf"
    #[test]
    fn follows_path_to_specified_leaf() {
        let entries = vec![
            msg("1", None, "user", "start"),
            msg("2", Some("1"), "assistant", "response"),
            msg("3", Some("2"), "user", "branch A"),
            msg("4", Some("2"), "user", "branch B"),
        ];

        let ctx_a = context(&entries, LeafId::Id("3"));
        assert_eq!(ctx_a.messages.len(), 3);
        assert_eq!(user_text(&ctx_a.messages[2]), "branch A");

        let ctx_b = context(&entries, LeafId::Id("4"));
        assert_eq!(ctx_b.messages.len(), 3);
        assert_eq!(user_text(&ctx_b.messages[2]), "branch B");
    }

    /// TS: "includes branch summary in path"
    #[test]
    fn includes_branch_summary_in_path() {
        let entries = vec![
            msg("1", None, "user", "start"),
            msg("2", Some("1"), "assistant", "response"),
            msg("3", Some("2"), "user", "abandoned path"),
            branch_summary_entry("4", Some("2"), "Summary of abandoned work", "3"),
            msg("5", Some("4"), "user", "new direction"),
        ];
        let ctx = context(&entries, LeafId::Id("5"));

        assert_eq!(ctx.messages.len(), 4);
        assert!(summary_field(&ctx.messages[2], "summary").contains("Summary of abandoned work"));
        assert_eq!(user_text(&ctx.messages[3]), "new direction");
    }

    /// TS: "complex tree with multiple branches and compaction"
    #[test]
    fn complex_tree_with_multiple_branches_and_compaction() {
        let entries = vec![
            msg("1", None, "user", "start"),
            msg("2", Some("1"), "assistant", "r1"),
            msg("3", Some("2"), "user", "q2"),
            msg("4", Some("3"), "assistant", "r2"),
            compaction_entry("5", Some("4"), "Compacted history", "3"),
            msg("6", Some("5"), "user", "q3"),
            msg("7", Some("6"), "assistant", "r3"),
            msg("8", Some("3"), "user", "wrong path"),
            msg("9", Some("8"), "assistant", "wrong response"),
            branch_summary_entry("10", Some("3"), "Tried wrong approach", "9"),
            msg("11", Some("10"), "user", "better approach"),
        ];

        // 到 7 的主路径：summary + 保留的 (3,4) + 之后的 (6,7)。
        let ctx_main = context(&entries, LeafId::Id("7"));
        assert_eq!(ctx_main.messages.len(), 5);
        assert!(summary_field(&ctx_main.messages[0], "summary").contains("Compacted history"));
        assert_eq!(user_text(&ctx_main.messages[1]), "q2");
        assert_eq!(assistant_text(&ctx_main.messages[2]), "r2");
        assert_eq!(user_text(&ctx_main.messages[3]), "q3");
        assert_eq!(assistant_text(&ctx_main.messages[4]), "r3");

        // 到 11 的分支路径：1,2,3 + branch_summary + 11。
        let ctx_branch = context(&entries, LeafId::Id("11"));
        assert_eq!(ctx_branch.messages.len(), 5);
        assert_eq!(user_text(&ctx_branch.messages[0]), "start");
        assert_eq!(assistant_text(&ctx_branch.messages[1]), "r1");
        assert_eq!(user_text(&ctx_branch.messages[2]), "q2");
        assert!(summary_field(&ctx_branch.messages[3], "summary").contains("Tried wrong approach"));
        assert_eq!(user_text(&ctx_branch.messages[4]), "better approach");
    }
}

mod edge_cases {
    use super::*;

    /// TS: "uses last entry when leafId not found"
    #[test]
    fn uses_last_entry_when_leaf_id_not_found() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            msg("2", Some("1"), "assistant", "hi"),
        ];
        let ctx = context(&entries, LeafId::Id("nonexistent"));
        assert_eq!(ctx.messages.len(), 2);
    }

    /// TS: "handles orphaned entries gracefully"
    #[test]
    fn handles_orphaned_entries_gracefully() {
        let entries = vec![
            msg("1", None, "user", "hello"),
            msg("2", Some("missing"), "assistant", "orphan"),
        ];
        let ctx = context(&entries, LeafId::Id("2"));
        // parent 链断裂时只得到孤儿条目。
        assert_eq!(ctx.messages.len(), 1);
    }
}

/// 回归（评审 round 2 #5）：`getSessionContextSettings` 直接读取原始条目的
/// `thinkingLevel` / `provider` / `modelId`，不做类型校验。非字符串值在 Rust 的 `String`
/// 字段里按 JS `String(value)` 承载（`5` → `"5"`），不再因为类型不符被当成 Unknown 忽略。
///
/// 期望语义由 TS 参考实现确认（原始值为 `5` / `{provider: 7, modelId: true}`）。
#[test]
fn context_settings_read_non_string_thinking_level_and_model_change() {
    let lines = [
        r#"{"type":"session","version":3,"id":"s","timestamp":"2025-01-01T00:00:00.000Z","cwd":"/tmp"}"#,
        r#"{"type":"thinking_level_change","id":"t1","parentId":null,"timestamp":"2025-01-01T00:00:01.000Z","thinkingLevel":5}"#,
        r#"{"type":"model_change","id":"mc1","parentId":"t1","timestamp":"2025-01-01T00:00:02.000Z","provider":7,"modelId":true}"#,
        r#"{"type":"message","id":"m1","parentId":"mc1","timestamp":"2025-01-01T00:00:03.000Z","message":{"role":"user","content":"hi","timestamp":1}}"#,
    ];
    let entries: Vec<SessionEntry> = parse_session_entries(&lines.join("\n"))
        .into_iter()
        .filter_map(|entry| match entry {
            FileEntry::Entry(entry) => Some(entry),
            FileEntry::Header(_) | FileEntry::Raw(_) => None,
        })
        .collect();
    let ctx = context(&entries, LeafId::Unspecified);
    assert_eq!(ctx.thinking_level, "5");
    assert_eq!(
        ctx.model,
        Some(ModelRef {
            provider: "7".to_string(),
            model_id: "true".to_string(),
        })
    );
}

#[test]
fn current_branch_custom_entries_borrow_only_selected_markers_in_order() {
    use kiana_session_core::session_manager::SessionManager;

    fn check(manager: &SessionManager, expected: &[&str]) {
        let markers = manager.current_branch_custom_entries().collect::<Vec<_>>();
        assert_eq!(
            markers.iter().map(|entry| entry.id()).collect::<Vec<_>>(),
            expected
        );
        for marker in markers {
            assert!(std::ptr::eq(
                marker,
                manager.get_entry(marker.id()).unwrap()
            ));
        }
        let reverse = manager
            .current_branch_custom_entries()
            .rev()
            .map(SessionEntry::id);
        assert!(reverse.eq(expected.iter().rev().copied()));
    }

    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    check(&manager, &[]);
    let first = manager.append_custom_entry("first", None).unwrap();
    let fork = manager.append_message(user_message("hello", 1)).unwrap();
    check(&manager, &[&first]);
    let last = manager.append_custom_entry("last", None).unwrap();
    check(&manager, &[&first, &last]);
    manager.branch(&fork).unwrap();
    check(&manager, &[&first]);
    let sibling = manager.append_custom_entry("sibling", None).unwrap();
    check(&manager, &[&first, &sibling]);
    let mut other = manager.clone();
    other.branch(&last).unwrap();
    check(&other, &[&first, &last]);
    manager.reset_leaf();
    check(&manager, &[]);
    check(&other, &[&first, &last]);
}

/// 投影缓存：正常 append 与结构变化（branch/reset/replace/clone）后都必须返回
/// 与自由函数重建一致的内容，且共享接口返回同一个 Arc。
#[test]
fn session_projection_cache_tracks_mutations_and_clone() {
    use kiana_session_core::session_manager::{ReadonlySessionManager, SessionManager};
    use std::sync::Arc;

    let mut manager = SessionManager::in_memory("/tmp/kiana-projection-cache", None, None)
        .expect("in-memory session");
    let initial = manager.build_session_projection_shared();
    let initial_branch = manager.current_branch_shared();
    assert!(Arc::ptr_eq(
        &initial_branch,
        &manager.current_branch_shared()
    ));
    assert!(Arc::ptr_eq(
        &initial,
        &manager.build_session_projection_shared()
    ));
    let first_id = manager.append_message(user_message("hello", 1)).unwrap();
    let after_first = manager.build_session_projection_shared();
    assert!(!Arc::ptr_eq(&initial, &after_first));
    assert_eq!(after_first.messages.len(), 1);
    assert_eq!(user_text(&after_first.messages[0]), "hello");

    let second_id = manager
        .append_message(assistant_message_full("hi", 2))
        .unwrap();
    let after_second = manager.build_session_projection_shared();
    assert_eq!(after_second.messages.len(), 2);
    assert_eq!(assistant_text(&after_second.messages[1]), "hi");
    let full_branch = manager.current_branch_shared();
    assert_eq!(full_branch.as_ref(), manager.get_branch(None).as_slice());

    manager.branch(&first_id).unwrap();
    let after_branch = manager.build_session_projection_shared();
    assert_eq!(after_branch.messages.len(), 1);
    assert!(!Arc::ptr_eq(&after_second, &after_branch));
    assert_eq!(manager.current_branch_shared().len(), 1);
    assert!(!Arc::ptr_eq(&full_branch, &manager.current_branch_shared()));

    manager.branch(&second_id).unwrap();
    let before_replace = manager.build_session_projection_shared();
    manager
        .replace_message(&second_id, assistant_message_full("changed", 3))
        .unwrap();
    let after_replace = manager.build_session_projection_shared();
    assert!(!Arc::ptr_eq(&before_replace, &after_replace));
    assert_eq!(assistant_text(&after_replace.messages[1]), "changed");
    assert_eq!(
        manager.current_branch_shared().as_ref(),
        manager.get_branch(None).as_slice()
    );

    manager.reset_leaf();
    assert!(manager.current_branch_shared().is_empty());
    assert!(
        manager
            .build_session_projection_shared()
            .messages
            .is_empty()
    );

    manager.branch(&second_id).unwrap();
    // 克隆共享已经构建的缓存；空缓存仍按需构建，避免 clone 增加投影计算。
    let before_clone = manager.build_session_projection_shared();
    let mut cloned = manager.clone();
    assert!(Arc::ptr_eq(
        &cloned.build_session_projection_shared(),
        &before_clone
    ));
    assert!(Arc::ptr_eq(
        &manager.build_session_projection_shared(),
        &before_clone
    ));
    cloned.append_message(user_message("branch", 4)).unwrap();
    assert_ne!(
        cloned.build_session_projection_shared().messages.len(),
        manager.build_session_projection_shared().messages.len()
    );
    assert_eq!(manager.build_session_projection_shared().messages.len(), 2);
    assert_eq!(cloned.current_branch_shared().len(), 3);
    assert_eq!(manager.current_branch_shared().len(), 2);

    let readonly: &dyn ReadonlySessionManager = &manager;
    let shared = readonly.build_session_projection_shared();
    assert_eq!(*shared, readonly.build_session_projection());
}

#[test]
fn prompt_note_keeps_model_message_and_is_not_a_user_entry() {
    use kiana_session_core::session_manager::SessionManager;

    let mut manager =
        SessionManager::in_memory("/tmp/kiana-prompt-note", None, None).expect("in-memory session");
    let original = user_message("Session context changed: user text", 123);
    let content = serde_json::json!("Session context changed: user text");
    manager.append_message(original.clone()).unwrap();
    manager
        .append_custom_message_entry(
            "kiana.prompt.note.v1",
            content,
            false,
            Some(serde_json::json!({"schemaVersion": 1, "message": original})),
        )
        .unwrap();
    let branch = manager.get_branch(None);
    assert!(matches!(&branch[0], SessionEntry::Message(_)));
    assert!(matches!(&branch[1], SessionEntry::CustomMessage(entry) if !entry.display));
    let projected = manager.build_session_context();
    assert_eq!(projected.messages, vec![original.clone(), original]);
}

#[test]
fn prompt_note_survives_file_reopen_without_changing_model_message() {
    use kiana_session_core::session_manager::SessionManager;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    let mut manager = SessionManager::create(path, Some(path), None).unwrap();
    let original = user_message("changed context", 456);
    manager
        .append_message(user_message("real user", 123))
        .unwrap();
    manager
        .append_custom_message_entry(
            "kiana.prompt.note.v1",
            serde_json::json!("changed context"),
            false,
            Some(serde_json::json!({"schemaVersion": 1, "message": original})),
        )
        .unwrap();
    let file = manager.get_session_file().unwrap().to_owned();
    drop(manager);
    let reopened = SessionManager::open(&file, Some(path), None).unwrap();
    assert_eq!(
        reopened.build_session_context().messages,
        vec![user_message("real user", 123), original]
    );
    assert!(
        matches!(&reopened.get_branch(None)[1], SessionEntry::CustomMessage(note) if !note.display)
    );
}

#[test]
fn old_custom_message_conversion_keeps_prompt_note_text() {
    use kiana_session_core::messages::{convert_to_llm, create_custom_message};

    let note = create_custom_message(
        "kiana.prompt.note.v1",
        serde_json::json!([{"type": "text", "text": "changed context"}]),
        false,
        None,
        "2026-12-29T00:00:00.000Z",
    )
    .to_agent_message();
    let converted = convert_to_llm(&[note]);
    assert!(
        matches!(&converted[..], [Message::User(user)] if matches!(&user.content,
        UserContent::Blocks(blocks) if matches!(&blocks[..], [kiana_ai::types::UserContentBlock::Text(text)] if text.text == "changed context")))
    );
}
