//! 高低水位清理的跨轮回归测试。

use std::collections::HashMap;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    JsonValue, Message, TextContent, TextKind, ToolResultMessage, UserContentBlock,
};
use kiana_core::artifact_store::ArtifactStore;
use kiana_session_core::compaction::pruning::{
    CLEARED_NOTICE, PruneConfig, plan_aggregate_tool_result_budget_with_replacements,
};
use kiana_session_core::compaction::{
    DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS, DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
    plan_aggregate_tool_result_budget_hysteresis,
};
use kiana_session_core::session_manager::{SessionEntry, SessionMessageEntry, SessionMessageType};
use serde_json::json;

const ROUND_TOKENS: u64 = 30_000;

fn append_result(entries: &mut Vec<SessionEntry>, tokens: u64) {
    let index = entries.len();
    entries.push(SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: format!("result-{index}"),
        parent_id: entries.last().map(|entry| entry.id().to_owned()),
        timestamp: String::new(),
        message: AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
            role: Default::default(),
            tool_call_id: format!("call-{index}"),
            tool_name: "bash".to_owned(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: "x".repeat(usize::try_from(tokens * 4).unwrap()),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        })),
        raw_message: None,
    }));
}

fn over_high_water_entries() -> Vec<SessionEntry> {
    let mut entries = Vec::new();
    for _ in 0..5 {
        append_result(&mut entries, ROUND_TOKENS);
    }
    entries
}

#[test]
fn increasing_rounds_through_high_water_leave_prefix_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(temp.path(), "hysteresis").unwrap();
    let replacements = HashMap::new();
    let config = PruneConfig::default();
    let mut entries = Vec::new();
    append_result(&mut entries, ROUND_TOKENS);
    let snapshot =
        |entries: &[SessionEntry]| kiana_json::stringify_native(&serde_json::json!(entries));

    for expected_total in [60_000, 90_000, 120_000] {
        append_result(&mut entries, ROUND_TOKENS);
        let before = snapshot(&entries);
        let plan = plan_aggregate_tool_result_budget_hysteresis(
            &entries,
            &replacements,
            DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS,
            DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
            Some(&store),
            &config,
        );

        assert!(plan.cleared.is_empty(), "{plan:?}");
        assert_eq!(plan.tokens_after, expected_total);
        assert_eq!(plan.cleared_without_artifact, 0);
        assert_eq!(snapshot(&entries), before);
        assert!(store.list().unwrap().is_empty());
    }
}

#[test]
fn crossing_high_water_clears_oldest_results_down_to_low_water() {
    let entries = over_high_water_entries();
    let plan = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &HashMap::new(),
        DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS,
        DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
        None,
        &PruneConfig::default(),
    );

    let cleared_ids: Vec<_> = plan
        .cleared
        .iter()
        .map(|record| record.entry_id.as_str())
        .collect();
    assert_eq!(
        cleared_ids,
        ["result-0", "result-1", "result-2", "result-3"]
    );
    assert!(
        plan.cleared
            .iter()
            .all(|record| record.notice == CLEARED_NOTICE)
    );
    assert_eq!(plan.cleared_without_artifact, 4);
    assert_eq!(plan.tokens_after, ROUND_TOKENS + 4 * 9);
    assert!(plan.tokens_after <= DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS);
}

#[test]
fn persisted_replacements_leave_room_for_more_rounds_without_edits() {
    let mut entries = over_high_water_entries();
    let config = PruneConfig::default();
    let high_water = DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS;
    let low_water = DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS;
    let initial = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &HashMap::new(),
        high_water,
        low_water,
        None,
        &config,
    );
    assert!(!initial.cleared.is_empty());
    // 与 SessionManager 持久化的 tool-result context edit 形状一致。
    let replacements: HashMap<_, _> = initial
        .cleared
        .iter()
        .map(|record| {
            (
                record.entry_id.clone(),
                json!([{"type": "text", "text": record.notice}]),
            )
        })
        .collect();

    let new_round_tokens = 20_000;
    for round in 0..=3 {
        let plan = plan_aggregate_tool_result_budget_hysteresis(
            &entries,
            &replacements,
            high_water,
            low_water,
            None,
            &config,
        );
        assert!(plan.cleared.is_empty(), "round {round}: {plan:?}");
        assert_eq!(
            plan.tokens_after,
            initial.tokens_after + round * new_round_tokens
        );
        if round < 3 {
            append_result(&mut entries, new_round_tokens);
        }
    }
}

#[test]
fn inverted_watermarks_match_the_legacy_single_threshold() {
    let mut entries = Vec::new();
    for _ in 0..4 {
        append_result(&mut entries, 1_000);
    }
    let replacements = HashMap::from([("result-0".to_owned(), JsonValue::String("p".repeat(400)))]);
    let config = PruneConfig::default();
    let high_water = 1_700;
    let inverted = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &replacements,
        high_water,
        3_000,
        None,
        &config,
    );
    let equal = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &replacements,
        high_water,
        high_water,
        None,
        &config,
    );
    let legacy = plan_aggregate_tool_result_budget_with_replacements(
        &entries,
        &replacements,
        high_water,
        None,
        &config,
    );

    assert_eq!(inverted, equal);
    assert_eq!(equal, legacy);
    let cleared_ids: Vec<_> = legacy
        .cleared
        .iter()
        .map(|record| record.entry_id.as_str())
        .collect();
    assert_eq!(cleared_ids, ["result-1", "result-2"]);
    assert_eq!(legacy.tokens_after, 1_118);
    assert!(legacy.tokens_after <= high_water);
}

#[test]
fn tight_low_water_can_be_met_by_clearing_the_only_result() {
    let mut entries = Vec::new();
    append_result(&mut entries, 600);
    let replacements = HashMap::new();
    let config = PruneConfig::default();
    let plan = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &replacements,
        500,
        100,
        None,
        &config,
    );

    assert_eq!(plan.cleared.len(), 1);
    assert_eq!(plan.cleared[0].entry_id, "result-0");
    assert_eq!(plan.tokens_after, 9);

    let legacy = plan_aggregate_tool_result_budget_with_replacements(
        &entries,
        &replacements,
        100,
        None,
        &config,
    );
    assert!(legacy.cleared.is_empty());
    assert_eq!(legacy.tokens_after, 600);
}

#[test]
fn keeps_results_that_are_shorter_than_the_clear_notice() {
    let mut entries = Vec::new();
    append_result(&mut entries, 1);
    append_result(&mut entries, 600);
    let plan = plan_aggregate_tool_result_budget_hysteresis(
        &entries,
        &HashMap::new(),
        500,
        10,
        None,
        &PruneConfig::default(),
    );

    assert_eq!(plan.cleared.len(), 1);
    assert_eq!(plan.cleared[0].entry_id, "result-1");
    assert_eq!(plan.tokens_after, 10);
}
