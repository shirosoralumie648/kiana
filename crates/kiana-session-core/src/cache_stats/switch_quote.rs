//! Conditional cost previews from recent usage counts and model prices.

use kiana_agent_core::AgentMessage;
use kiana_ai::models::cost::calculate_cost;
use kiana_ai::types::{AssistantMessage, Message, Model, StopReason, Usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchUsage {
    pub prefix: u64,
    pub added_input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub last_request_ms: i64,
    pub last_cache_write: u64,
    pub long_cache_writes: bool,
}

/// Use two completed user turns on the current model and visible branch.
/// Tool calls may add requests to a future turn beyond this one-request estimate.
pub fn recent_switch_usage(messages: &[AgentMessage], model: &Model) -> Option<SwitchUsage> {
    let mut latest: Option<(u64, &AssistantMessage)> = None;
    let mut crossed_user = false;
    for message in messages.iter().rev() {
        match message.role() {
            "compactionSummary" | "branchSummary" | "system" => return None,
            "user" if latest.is_some() => crossed_user = true,
            "assistant" if latest.is_none() || crossed_user => {
                let AgentMessage::Standard(Message::Assistant(response)) = message else {
                    return None;
                };
                if response.stop_reason == StopReason::ToolUse {
                    latest?;
                    continue;
                }
                let prompt = observed_prompt(response, model)?;
                if let Some((latest_prompt, last)) = latest {
                    let usage = &last.usage;
                    return Some(SwitchUsage {
                        prefix: latest_prompt,
                        added_input: latest_prompt.checked_sub(prompt)?,
                        output: usage.output,
                        cache_read: usage.cache_read,
                        last_request_ms: last.timestamp,
                        last_cache_write: usage.cache_write,
                        long_cache_writes: usage.cache_write1h.unwrap_or(0) > 0,
                    });
                }
                latest = Some((prompt, response));
            }
            _ => {}
        }
    }
    None
}

fn observed_prompt(response: &AssistantMessage, model: &Model) -> Option<u64> {
    let usage = &response.usage;
    let prompt = usage
        .input
        .checked_add(usage.cache_read)?
        .checked_add(usage.cache_write)?;
    (response.provider == model.provider
        && response.model == model.id
        && response.stop_reason == StopReason::Stop
        && prompt > 0
        && usage.output > 0
        && usage.cache_write1h.unwrap_or(0) <= usage.cache_write)
        .then_some(prompt)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteCache {
    Unknown,
    Uncached,
    Available,
}

#[derive(Clone, Copy)]
pub struct QuoteModel<'a> {
    pub model: &'a Model,
    pub price_known: bool,
    pub cache: QuoteCache,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct QuoteRange {
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuoteRow {
    pub turns: u64,
    pub current_usd: Option<QuoteRange>,
    pub next_usd: Option<QuoteRange>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SwitchQuote {
    pub usage: Option<SwitchUsage>,
    pub rows: [QuoteRow; 3],
    pub possible_savings_after: Option<u64>,
    pub savings_even_at_upper_bound_after: Option<u64>,
}

/// Continue on the observed model, or start by processing the prefix on a
/// cold candidate. Give ranges over the supported cache scenarios, not an invoice.
pub fn switch_quote(
    usage: Option<SwitchUsage>,
    current: QuoteModel<'_>,
    next: QuoteModel<'_>,
) -> SwitchQuote {
    let at = |turns| QuoteRow {
        turns,
        current_usd: usage.and_then(|usage| range(usage, current, turns, false)),
        next_usd: usage.and_then(|usage| range(usage, next, turns, true)),
    };
    let saving_after = |worst_case| {
        (1..=5).find(|&turns| {
            let row = at(turns);
            row.current_usd
                .zip(row.next_usd)
                .is_some_and(|(stay, switch)| {
                    if worst_case {
                        switch.max < stay.min
                    } else {
                        switch.min < stay.max
                    }
                })
        })
    };
    SwitchQuote {
        usage,
        rows: [1, 3, 5].map(at),
        possible_savings_after: saving_after(false),
        savings_even_at_upper_bound_after: saving_after(true),
    }
}

fn range(
    usage: SwitchUsage,
    price: QuoteModel<'_>,
    turns: u64,
    switching: bool,
) -> Option<QuoteRange> {
    if !price.price_known || price.cache == QuoteCache::Unknown || usage.added_input == 0 {
        return None;
    }
    let mut totals = QuoteRange::default();
    for turn in 0..turns {
        let prefix = usage
            .prefix
            .checked_add(usage.added_input.checked_mul(turn)?)?;
        let input = prefix.checked_add(usage.added_input)?;
        let limit = price.model.context_window.filter(|&limit| limit > 0)?;
        if input.checked_add(usage.output)? > limit {
            return None;
        }
        let cold = calculate_cost(
            price.model,
            &mut Usage {
                input,
                output: usage.output,
                ..Default::default()
            },
        );
        if !positive(cold.input) || !positive(cold.output) {
            return None;
        }
        let cache_read = match (price.cache, switching, turn) {
            (QuoteCache::Available, false, _) => usage.cache_read.min(prefix),
            (QuoteCache::Available, true, 1..) => prefix,
            _ => 0,
        };
        let mut warm = Usage {
            input: input - cache_read,
            output: usage.output,
            cache_read,
            ..Default::default()
        };
        let warm_cost = calculate_cost(price.model, &mut warm);
        if cache_read > 0 && !positive(warm_cost.cache_read) {
            return None;
        }
        let mut high = cold.total.max(warm_cost.total);
        if price.cache == QuoteCache::Available && prefix > 0 {
            let long = !switching && usage.long_cache_writes;
            let written = calculate_cost(
                price.model,
                &mut Usage {
                    input: usage.added_input,
                    output: usage.output,
                    cache_write: prefix,
                    cache_write1h: long.then_some(prefix),
                    ..Default::default()
                },
            );
            if positive(written.cache_write) {
                high = high.max(written.total);
            } else if switching || usage.last_cache_write > 0 {
                return None;
            }
        }
        totals.min += cold.total.min(warm_cost.total);
        totals.max += high;
    }
    (totals.min.is_finite() && totals.max.is_finite()).then_some(totals)
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}
