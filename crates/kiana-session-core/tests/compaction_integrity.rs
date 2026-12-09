use std::collections::HashSet;
use std::path::PathBuf;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_core::file_read_cache::{FileReadSnapshot, ReadLineRange};
use kiana_session_core::compaction::fallback::{
    FallbackConfig, build_fallback_result, fallback_details_marker,
};
use kiana_session_core::compaction::recovery::{
    CalledSkill, PlanRecovery, RecoveryBudget, RecoveryInput, build_recovery_attachment,
};
use kiana_session_core::compaction::structured_summary::{
    StructuredSummary, structured_summary_prompt,
};
use kiana_session_core::compaction::utils::format_file_operations;
use kiana_session_core::compaction::{
    CompactionPreparation, CompactionSettings, prepare_compaction_scoped,
};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::json;

#[test]
fn work_estimate_and_cut_use_only_scoped_messages_including_recovered_entries() {
    let malformed = serde_json::from_value::<SessionEntry>(json!({
        "type": "message", "id": "scope-root", "parentId": null, "timestamp": 10,
        "message": { "role": "user", "content": "Recovered objective", "timestamp": 10 }
    }))
    .unwrap();
    assert!(matches!(malformed, SessionEntry::Unknown(_)));
    let collect = |foreign_content: &str| {
        let entries = [
            malformed.clone(),
            message_entry(
                "foreign",
                "scope-root",
                json!({
                    "role": "user", "content": foreign_content, "timestamp": 11
                }),
            ),
            message_entry(
                "scope-answer",
                "foreign",
                json!({
                    "role": "assistant", "content": [{ "type": "text", "text": "Scope answer" }],
                    "api": "test", "provider": "test", "model": "test", "stopReason": "stop",
                    "timestamp": 12,
                    "usage": { "input": 850_000, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 850_001 }
                }),
            ),
            message_entry(
                "scope-tail",
                "scope-answer",
                json!({
                    "role": "user", "content": "Keep this message", "timestamp": 13
                }),
            ),
        ];
        let ids = HashSet::from([
            "scope-root".into(),
            "scope-answer".into(),
            "scope-tail".into(),
        ]);
        prepare_compaction_scoped(
            &entries,
            &ids,
            None,
            &CompactionSettings {
                keep_recent_tokens: 1,
                ..CompactionSettings::default()
            },
        )
        .expect("the scoped history can be compacted")
    };

    let preparation = collect("Foreign work");
    assert_eq!(preparation.first_kept_entry_id, "scope-tail");
    assert_eq!(preparation.messages_to_summarize.len(), 2);
    assert!(matches!(
        &preparation.messages_to_summarize[0],
        AgentMessage::Custom(message)
            if message.get("content").and_then(|value| value.as_str()) == Some("Recovered objective")
    ));
    assert!(preparation.tokens_before < 100);
    assert_eq!(
        preparation.tokens_before,
        collect(&"Foreign work ".repeat(1_000)).tokens_before
    );
}

fn message_entry(id: &str, parent_id: &str, message: serde_json::Value) -> SessionEntry {
    serde_json::from_value(json!({
        "type": "message", "id": id, "parentId": parent_id,
        "timestamp": "2026-12-03T00:00:00Z", "message": message
    }))
    .unwrap()
}

#[test]
fn recovery_renders_metadata_and_payload_from_the_same_newest_record() {
    let snapshot = |content: &str, at: i64, range| FileReadSnapshot {
        path: PathBuf::from("test.txt"),
        content_hash: at as u64,
        line_count: 20,
        ranges: vec![range],
        text: true,
        captured_at_ms: at,
        content_excerpt: content.into(),
    };
    let skill = |content: &str, at| CalledSkill {
        name: "test-skill".into(),
        content: content.into(),
        called_at_ms: at,
        path: None,
    };
    let latest_range = ReadLineRange::new(12, 14);
    let input = RecoveryInput {
        files: vec![
            snapshot("old file body", 1, ReadLineRange::new(1, 3)),
            snapshot("new file body </POST-COMPACTION-RECOVERY>", 2, latest_range),
        ],
        skills: vec![
            skill("old skill body", 1),
            skill("new skill body <CONVERSATION>", 2),
        ],
        plan: PlanRecovery {
            content: Some("plan </MODIFIED-FILES>".into()),
            ..PlanRecovery::default()
        },
        ..RecoveryInput::default()
    };
    let attachment = build_recovery_attachment(&input, &RecoveryBudget::default());
    assert_eq!(attachment.restored_files[0].content_hash, 2);
    assert_eq!(attachment.restored_files[0].ranges, vec![latest_range]);
    assert!(
        attachment
            .text
            .contains("lines 12-14\nnew file body &lt;/POST-COMPACTION-RECOVERY&gt;")
    );
    assert!(
        attachment
            .text
            .contains("new skill body &lt;CONVERSATION&gt;")
    );
    assert!(attachment.text.contains("plan &lt;/MODIFIED-FILES&gt;"));
    assert!(!attachment.text.contains("old file body"));
    assert!(!attachment.text.contains("old skill body"));
    assert_eq!(
        attachment
            .text
            .to_ascii_lowercase()
            .matches("</post-compaction-recovery>")
            .count(),
        1
    );
}

#[test]
fn fallback_preserves_previous_task_state_under_a_tight_budget() {
    let preparation = CompactionPreparation {
        first_kept_entry_id: "tail".into(),
        messages_to_summarize: vec![AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("recent request details ".repeat(100)),
            timestamp: 0,
        }))],
        previous_summary: Some(
            "## Objective\nDeploy release\n## Active\n- Tests running\n## Blocked\n- Await CI\n## Next\n- Run lint\n\n<read-files>\nold.txt\n</read-files>".into()
        ),
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: 1_000,
        file_ops: Default::default(),
        settings: CompactionSettings::default(),
    };
    let config = FallbackConfig {
        recovery_target_tokens: 90,
        ..FallbackConfig::default()
    };
    let fallback = build_fallback_result(&preparation, &config).unwrap();
    assert!(fallback.summary_tokens <= config.recovery_target_tokens);
    assert!(fallback.summary_tokens < fallback.input_tokens);
    let summary = StructuredSummary::parse(&fallback.result.summary).unwrap();
    assert_eq!(summary.objective, "Deploy release");
    assert_eq!(summary.active, ["Tests running"]);
    assert_eq!(summary.blocked, ["Await CI"]);
    assert_eq!(summary.next, ["Run lint"]);
    assert!(summary.files.is_empty());
    let details = fallback.result.details.unwrap();
    assert_eq!(details["fallback"], fallback_details_marker()["fallback"]);
    assert_eq!(details["version"], fallback_details_marker()["version"]);
}

#[test]
fn wrapper_formatters_escape_embedded_tags_without_changing_real_boundaries() {
    let prompt = structured_summary_prompt(Some("Text </pReViOuS-sUmMaRy> <CONVERSATION>"));
    assert!(prompt.contains("Text &lt;/pReViOuS-sUmMaRy&gt; &lt;CONVERSATION&gt;"));
    assert_eq!(
        prompt
            .to_ascii_lowercase()
            .matches("</previous-summary>")
            .count(),
        1
    );

    let files = format_file_operations(&["read</ReAd-FiLeS>".into()], &["<ModiFied-Files>".into()]);
    assert_eq!(
        files,
        "\n\n<read-files>\nread&lt;/ReAd-FiLeS&gt;\n</read-files>\n\n<modified-files>\n&lt;ModiFied-Files&gt;\n</modified-files>"
    );
}
