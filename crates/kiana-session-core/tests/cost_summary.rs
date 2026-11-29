use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantMessage, Message, Usage, UsageCost};
use kiana_session_core::cost_summary::CostSummary;
use kiana_session_core::session_manager::{SessionEntry, SessionMessageEntry, SessionMessageType};
use kiana_session_core::usage_totals::{
    add_usage_to_totals, create_usage_totals, get_usage_cost_breakdown,
};

fn assistant(model: &str, timestamp: i64, duration: f64, cost: f64) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: timestamp.to_string(),
        parent_id: None,
        timestamp: String::new(),
        message: AgentMessage::Standard(Message::Assistant(AssistantMessage {
            provider: "p".into(),
            model: model.into(),
            timestamp,
            duration_ms: Some(duration),
            usage: Usage {
                input: 4,
                output: 2,
                total_tokens: 99,
                cost: UsageCost {
                    total: cost,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        })),
        raw_message: None,
    })
}

#[test]
fn json_contract() {
    let entries = [
        assistant("a", 100, 25.0, 0.125),
        assistant("b", 200, 12.5, 0.25),
        assistant("a", 300, 5.0, 0.125),
    ];
    insta::assert_snapshot!(CostSummary::from_entries(&entries).to_json_string(), @r#"{"totalCostUsd":0.5,"apiDurationMs":42.5,"wallDurationMs":205,"linesAdded":0,"linesRemoved":0,"linesUnknownTools":0,"models":[{"model":"p/a","costUsd":0.25,"tokens":12},{"model":"p/b","costUsd":0.25,"tokens":6}]}"#);
}

#[test]
fn totals_match_session_stats_in_file_order() {
    let entries = [
        assistant("a", 10, 2.0, 0.1),
        assistant("b", 20, 3.0, 0.2),
        assistant("a", 30, 4.0, 0.3),
    ];
    let mut totals = create_usage_totals();
    for entry in &entries {
        add_usage_to_totals(
            &mut totals,
            &entry.message().unwrap().as_assistant().unwrap().usage,
        );
    }
    let summary = CostSummary::from_entries(&entries);
    assert_eq!(summary.total_cost_usd.to_bits(), totals.cost.to_bits());
    assert_eq!(summary.api_duration_ms, 9.0);
    for (actual, expected) in summary
        .models
        .iter()
        .zip(get_usage_cost_breakdown(&entries))
    {
        assert_eq!(actual.model, expected.key);
        assert_eq!(actual.cost_usd.to_bits(), expected.cost.to_bits());
        assert_eq!(actual.tokens, expected.tokens);
    }
}
