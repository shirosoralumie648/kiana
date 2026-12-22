//! Compare retail estimates with replayed turn-boundary observations.

use super::*;
use kiana_ai::types::{Model, ModelCost};
use kiana_session_core::cache_stats::{
    QuoteCache, QuoteModel, QuoteRange, SwitchUsage, switch_quote,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Replay {
    prices: Prices,
    tasks: Vec<Task>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Task {
    id: String,
    turns: u64,
    prefix: u64,
    added_input: u64,
    output: u64,
    cache_read: u64,
    candidate_supports_tools: Option<bool>,
    requires_tools: bool,
    stay: Observation,
    switch: Observation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    success: bool,
    latency_ms: u64,
    requests: u64,
    replayed_token_price_usd: Option<f64>,
    provider_invoice_usd: Option<f64>,
}

fn read_model(prices: &Prices, id: &str) -> Model {
    let rates = prices.get("fixture", id).cloned().unwrap_or_default();
    Model {
        provider: "fixture".into(),
        id: id.into(),
        context_window: Some(190_000),
        cost: ModelCost {
            input: rates.input,
            output: rates.output,
            cache_read: rates.cache_read,
            cache_write: rates.cache_write,
            tiers: None,
        },
        ..Default::default()
    }
}

pub(super) fn replay(input: Replay) -> Result<Value, String> {
    let original = read_model(&input.prices, "current");
    let candidate = read_model(&input.prices, "candidate");
    let model = |model: &Model| input.prices.get("fixture", &model.id).is_some();
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    for task in &input.tasks {
        if task.id.is_empty()
            || !ids.insert(&task.id)
            || ![1, 3, 5].contains(&task.turns)
            || task.stay.requests < task.turns
            || task.switch.requests < task.turns
        {
            return Err("invalid quote replay task".into());
        }
        let quote = switch_quote(
            Some(SwitchUsage {
                prefix: task.prefix,
                added_input: task.added_input,
                output: task.output,
                cache_read: task.cache_read,
                last_request_ms: 1,
                last_cache_write: 0,
                long_cache_writes: false,
            }),
            QuoteModel {
                model: &original,
                price_known: model(&original),
                cache: QuoteCache::Available,
            },
            QuoteModel {
                model: &candidate,
                price_known: model(&candidate),
                cache: QuoteCache::Available,
            },
        );
        let row = quote
            .rows
            .iter()
            .find(|row| row.turns == task.turns)
            .unwrap();
        let capability_blocks = task.requires_tools && task.candidate_supports_tools != Some(true);
        let by_price =
            model(&original) && model(&candidate) && candidate.cost.input < original.cost.input;
        let by_preview = !capability_blocks
            && row
                .current_usd
                .zip(row.next_usd)
                .is_some_and(|(stay, next)| next.min < stay.min);
        for (strategy, switched) in [
            ("stay", false),
            ("input-price", by_price),
            ("boundary-preview", by_preview),
        ] {
            let (observed, expected) = if switched {
                (&task.switch, row.next_usd)
            } else {
                (&task.stay, row.current_usd)
            };
            rows.push(
                json!({"task": task.id, "strategy": strategy, "switched": switched,
                "success": observed.success, "latencyMs": observed.latency_ms,
                "toolCapabilityBlocksSwitch": capability_blocks,
                "extraRequests": observed.requests - task.turns,
                "providerInvoiceUsd": observed.provider_invoice_usd,
                "replayedTokenPriceUsd": observed.replayed_token_price_usd,
                "outsideQuoteUsd": deviation(expected, observed.replayed_token_price_usd)}),
            );
        }
    }
    Ok(json!({"mode": "synthetic_receipt_replay", "rows": rows}))
}

fn deviation(range: Option<QuoteRange>, observed: Option<f64>) -> Option<f64> {
    let (range, observed) = range.zip(observed)?;
    if !observed.is_finite() || observed < 0.0 {
        return None;
    }
    Some(if observed < range.min {
        observed - range.min
    } else if observed > range.max {
        observed - range.max
    } else {
        0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_compares_the_same_tasks_and_keeps_invoices_unknown() {
        let fixture = serde_json::from_str(include_str!("quote_fixture.json")).unwrap();
        let result = replay(fixture).unwrap();
        let rows = result["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 9);
        assert!(rows.iter().all(|row| row["providerInvoiceUsd"].is_null()));
        assert_eq!(rows[1]["switched"], true);
        assert_eq!(rows[2]["switched"], false);
        assert_eq!(rows[5]["switched"], true);
        assert_eq!(rows[5]["extraRequests"], 2);
        assert_eq!(rows[7]["success"], false);
        assert_eq!(rows[8]["toolCapabilityBlocksSwitch"], true);
        assert_eq!(rows[8]["success"], true);
        assert!(rows.iter().all(|row| row["outsideQuoteUsd"].is_number()));
    }
}
