use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantMessage, Message, StopReason, Usage, UsageCost};
use kiana_session_core::cache_stats::{ModelPriceInfo, ModelPriceSource, compute_cache_waste};
use kiana_session_core::session_manager::{SessionEntry, SessionMessageEntry, SessionMessageType};
use kiana_session_core::usage_summary::UsageSummary;
use kiana_session_core::usage_totals::get_usage_cost_breakdown;

struct Prices;

impl ModelPriceSource for Prices {
    fn get_model(&self, _: &str, _: &str) -> Option<ModelPriceInfo> {
        Some(ModelPriceInfo { cache_read: 1.0 })
    }
}

fn assistant(timestamp: i64, input: u64, cached: u64, cost: f64) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: timestamp.to_string(),
        parent_id: None,
        timestamp: String::new(),
        message: AgentMessage::Standard(Message::Assistant(AssistantMessage {
            provider: "p".into(),
            model: "m".into(),
            stop_reason: StopReason::Stop,
            timestamp,
            usage: Usage {
                input,
                output: 8,
                cache_read: cached,
                cache_write: 4,
                cost: UsageCost {
                    input: cost,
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
fn matches_cost_helpers() {
    let entries = [
        assistant(1000, 1000, 3000, 0.125),
        assistant(2000, 4000, 0, 0.25),
    ];
    let summary = UsageSummary::from_entries(&entries, &Prices, Some(1.625));
    let waste = compute_cache_waste(&entries, &Prices);
    assert!(waste.missed_cost > 0.0);
    assert_eq!(
        summary.cache_waste_cost.to_bits(),
        waste.missed_cost.to_bits()
    );
    assert_eq!(summary.total_tokens, 8024);
    assert_eq!(summary.total_cost_usd, 0.375);
    assert_eq!(summary.budget_remaining, Some(1.625));
    let models = get_usage_cost_breakdown(&entries);
    assert_eq!(summary.models.len(), models.len());
    for (actual, expected) in summary.models.iter().zip(models) {
        assert_eq!(actual.model, expected.key);
        assert_eq!(actual.cost_usd.to_bits(), expected.cost.to_bits());
        assert_eq!(actual.tokens, expected.tokens);
    }
}

#[test]
fn json_contract() {
    let entries = [assistant(5, 4, 10, 0.000005)];
    let summary = UsageSummary::from_entries(&entries, &Prices, None);
    insta::assert_snapshot!(summary.to_json_string(), @r#"{"totalTokens":26,"inputTokens":4,"outputTokens":8,"cacheReadTokens":10,"cacheWriteTokens":4,"totalCostUsd":0.000005,"cacheWasteCost":0,"models":[{"model":"p/m","costUsd":0.000005,"tokens":26}],"budgetRemaining":null}"#);
}
