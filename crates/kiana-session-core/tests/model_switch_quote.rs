use crate::common;

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{Message, Model, ModelCost, ModelCostTier, Usage};
use kiana_session_core::cache_stats::{
    QuoteCache, QuoteModel, SwitchUsage, recent_switch_usage, switch_quote,
};

fn model(id: &str, input: f64, output: f64, read: f64) -> Model {
    Model {
        id: id.into(),
        provider: "fixture".into(),
        context_window: Some(200_000),
        cost: ModelCost {
            input,
            output,
            cache_read: read,
            cache_write: input,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn response(id: &str, input: u64, output: u64, cache_read: u64) -> AgentMessage {
    let AgentMessage::Standard(Message::Assistant(mut reply)) =
        common::assistant_message("PRIVATE FIXTURE", 2)
    else {
        unreachable!()
    };
    reply.model = id.into();
    reply.provider = "fixture".into();
    reply.usage = Usage {
        input,
        output,
        cache_read,
        ..Default::default()
    };
    AgentMessage::Standard(Message::Assistant(reply))
}

fn usage() -> SwitchUsage {
    SwitchUsage {
        prefix: 10_000,
        added_input: 500,
        output: 200,
        cache_read: 9_500,
        last_request_ms: 2,
        last_cache_write: 0,
        long_cache_writes: false,
    }
}

fn price(model: &Model, cache: QuoteCache) -> QuoteModel<'_> {
    QuoteModel {
        model,
        price_known: true,
        cache,
    }
}

#[test]
fn billing_basis_comes_from_the_latest_two_completed_user_turns() {
    let current = model("current", 5.0, 10.0, 0.1);
    let history = vec![
        common::user_message("first", 1),
        response("current", 9_500, 300, 0),
        common::user_message("second", 2),
        response("current", 500, 200, 9_500),
    ];
    assert_eq!(recent_switch_usage(&history, &current), Some(usage()));
    assert!(recent_switch_usage(&history[2..], &current).is_none());
    let different = model("candidate", 1.0, 3.0, 0.2);
    assert!(recent_switch_usage(&history, &different).is_none());
    let mut missing_usage = history.clone();
    missing_usage[3] = response("current", 0, 0, 0);
    assert!(recent_switch_usage(&missing_usage, &current).is_none());
    let mut shrink = history;
    shrink[3] = response("current", 500, 200, 8_500);
    assert!(recent_switch_usage(&shrink, &current).is_none());
}

#[test]
fn quotes_cold_start_and_uses_the_existing_request_price_tiers() {
    let current = model("current", 5.0, 10.0, 0.1);
    let mut next = model("candidate", 2.0, 1.0, 0.2);
    let quote = switch_quote(
        Some(usage()),
        price(&current, QuoteCache::Available),
        price(&next, QuoteCache::Available),
    );
    assert_eq!(quote.rows.map(|row| row.turns), [1, 3, 5]);
    let current_first = quote.rows[0].current_usd.unwrap();
    let next_first = quote.rows[0].next_usd.unwrap();
    assert!(current_first.min < next_first.min && next_first.max < current_first.max);
    assert!((next_first.min - 0.0212).abs() < 1e-12);
    assert!(quote.possible_savings_after.is_some());

    next.cost.tiers = Some(vec![ModelCostTier {
        input_tokens_above: 10_000.0,
        input: 8.0,
        output: 2.0,
        cache_read: 0.5,
        cache_write: 8.0,
    }]);
    let quote = switch_quote(
        Some(usage()),
        price(&current, QuoteCache::Available),
        price(&next, QuoteCache::Available),
    );
    assert!((quote.rows[0].next_usd.unwrap().min - 0.0844).abs() < 1e-12);
}

#[test]
fn absent_rates_cache_or_context_do_not_become_free_usage() {
    let current = model("current", 5.0, 10.0, 0.1);
    let mut next = model("candidate", 3.0, 1.0, 0.0);
    let quote = switch_quote(
        Some(usage()),
        price(&current, QuoteCache::Unknown),
        price(&next, QuoteCache::Available),
    );
    assert!(quote.rows.iter().all(|row| row.current_usd.is_none()));
    assert!(quote.rows[0].next_usd.is_some());
    assert!(quote.rows[1].next_usd.is_none());
    assert_eq!(quote.possible_savings_after, None);
    next.context_window = Some(10_900);
    let quote = switch_quote(
        Some(usage()),
        price(&current, QuoteCache::Available),
        price(&next, QuoteCache::Uncached),
    );
    assert!(quote.rows[0].next_usd.is_some());
    assert!(quote.rows[1].next_usd.is_none());
    let unknown = QuoteModel {
        model: &next,
        price_known: false,
        cache: QuoteCache::Uncached,
    };
    let quote = switch_quote(
        Some(usage()),
        price(&current, QuoteCache::Available),
        unknown,
    );
    assert!(quote.rows.iter().all(|row| row.next_usd.is_none()));
}
