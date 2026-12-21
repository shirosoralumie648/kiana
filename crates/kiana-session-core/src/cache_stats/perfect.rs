//! Estimates avoidable cache misses and their cost from request usage records.

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonValue, Message, ModelCostRates, StopReason};
use serde::Serialize;

use crate::session_manager::SessionEntry;

/// 按 CliffCompaction 的 perfect-caching 假设计算的会话归因。
///
/// 费用单位为美元。某一类有 token 但缺少对应费率时，该类费用为 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfectCacheAttribution {
    pub cache_read_tokens: u64,
    pub re_prefill_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_cost_usd: Option<f64>,
    pub re_prefill_cost_usd: Option<f64>,
    pub output_cost_usd: Option<f64>,
    /// 理想缓存读取量占所有 prompt token 的比例。无 prompt token 时返回 `None`。
    pub cache_hit_rate: Option<f64>,
}

/// 按单条会话分支的顺序归因 assistant 请求，费率由调用方按 provider、模型和 prompt
/// token 数提供（美元 / 百万 token）。工具、压缩摘要和保活等辅助请求不进入该序列。
///
/// 首次请求和 prompt 缩短的请求全量预填充。其余请求视为全量命中上一轮 prompt，
/// 对增量 token 预填充；缓存写入 token 计入 prompt 总长。忽略零用量的失败或中止占位消息。
/// 缺少完整 token 记录的 assistant 请求会切断估算基线。见
/// [CliffCompaction 附录 A.1](https://arxiv.org/html/2609.26779v1#A1.SS1)。
pub fn compute_perfect_cache_attribution(
    entries: &[SessionEntry],
    mut rates_for: impl FnMut(&str, &str, u64) -> Option<ModelCostRates>,
) -> PerfectCacheAttribution {
    let mut totals = PerfectCacheAttribution {
        cache_read_tokens: 0,
        re_prefill_tokens: 0,
        output_tokens: 0,
        cache_read_cost_usd: Some(0.0),
        re_prefill_cost_usd: Some(0.0),
        output_cost_usd: Some(0.0),
        cache_hit_rate: None,
    };
    let mut previous_prompt = 0;
    for message in entries
        .iter()
        .filter_map(SessionEntry::message)
        .filter(|message| message.role() == "assistant")
    {
        let Some(usage) = RequestUsage::from_message(message) else {
            previous_prompt = 0;
            continue;
        };
        if usage.prompt == 0 && usage.output == 0 && is_failed_response(message) {
            continue;
        }
        let cached = if usage.prompt >= previous_prompt {
            previous_prompt
        } else {
            0
        };
        let prefill = usage.prompt - cached;
        let rates = rates_for(usage.provider, usage.model, usage.prompt);
        let rates = rates.as_ref();
        totals.cache_read_tokens = totals.cache_read_tokens.saturating_add(cached);
        totals.re_prefill_tokens = totals.re_prefill_tokens.saturating_add(prefill);
        totals.output_tokens = totals.output_tokens.saturating_add(usage.output);
        add_cost(
            &mut totals.cache_read_cost_usd,
            cached,
            rates.map(|r| r.cache_read),
        );
        add_cost(
            &mut totals.re_prefill_cost_usd,
            prefill,
            rates.map(|r| r.input),
        );
        add_cost(
            &mut totals.output_cost_usd,
            usage.output,
            rates.map(|r| r.output),
        );
        previous_prompt = usage.prompt;
    }
    let prompt_tokens = totals.cache_read_tokens as f64 + totals.re_prefill_tokens as f64;
    totals.cache_hit_rate =
        (prompt_tokens > 0.0).then(|| totals.cache_read_tokens as f64 / prompt_tokens);
    totals
}

struct RequestUsage<'a> {
    provider: &'a str,
    model: &'a str,
    prompt: u64,
    output: u64,
}

impl<'a> RequestUsage<'a> {
    fn from_message(message: &'a AgentMessage) -> Option<Self> {
        match message {
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                let usage = &assistant.usage;
                Some(Self {
                    provider: &assistant.provider,
                    model: &assistant.model,
                    prompt: usage
                        .input
                        .saturating_add(usage.cache_read)
                        .saturating_add(usage.cache_write),
                    output: usage.output,
                })
            }
            AgentMessage::Custom(object) => {
                let usage = object.get("usage")?;
                let tokens = |name| usage.get(name).and_then(JsonValue::as_u64);
                let string = |key| {
                    object
                        .get(key)
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                };
                Some(Self {
                    provider: string("provider"),
                    model: string("model"),
                    prompt: tokens("input")?
                        .saturating_add(tokens("cacheRead")?)
                        .saturating_add(tokens("cacheWrite")?),
                    output: tokens("output")?,
                })
            }
            _ => None,
        }
    }
}

fn is_failed_response(message: &AgentMessage) -> bool {
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            matches!(
                assistant.stop_reason,
                StopReason::Error | StopReason::Aborted
            )
        }
        AgentMessage::Custom(object) => matches!(
            object.get("stopReason").and_then(JsonValue::as_str),
            Some("error" | "aborted")
        ),
        _ => false,
    }
}

fn add_cost(cost: &mut Option<f64>, tokens: u64, rate: Option<f64>) {
    if tokens == 0 {
        return;
    }
    *cost = cost
        .zip(rate)
        .filter(|(_, rate)| rate.is_finite() && *rate >= 0.0)
        .map(|(cost, rate)| cost + (tokens as f64 / 1_000_000.0) * rate)
        .filter(|cost| cost.is_finite());
}

/// 相邻同模型按理想长度复用、首次切到其他模型视为冷启动的假设；不是实际缓存命中。
/// 回到曾使用的模型或基线缺失时无法知道缓存状态，对应字段为 None。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColdStartAttribution {
    pub turns: Vec<ColdStartTurn>,
    pub cache_read_tokens: Option<u64>,
    pub re_prefill_tokens: Option<u64>,
    pub cache_read_cost_usd: Option<f64>,
    pub re_prefill_cost_usd: Option<f64>,
    pub output_cost_usd: Option<f64>,
    /// 相对全部相邻长度都可复用的理想值，多出的首次换模输入成本。
    /// 任一轮次的缓存或费率未知时为 None。
    pub additional_switch_cost_usd: Option<f64>,
    /// 仅在每个 assistant 请求均有上游明确标注的账单时才给出；不含辅助请求。
    pub provider_billed_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColdStartTurn {
    pub provider: String,
    pub model: String,
    pub prompt_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub re_prefill_tokens: Option<u64>,
    pub model_changed: Option<bool>,
}

/// 冷启动估算与上游账单分别输出，价格单位为美元 / 百万 token。
/// 理想长度假设本身不证明前缀相同、实际命中或上游缓存策略。
pub fn compute_cold_start_attribution(
    entries: &[SessionEntry],
    mut rates_for: impl FnMut(&str, &str, u64) -> Option<ModelCostRates>,
) -> ColdStartAttribution {
    let mut out = ColdStartAttribution {
        turns: Vec::new(),
        cache_read_tokens: Some(0),
        re_prefill_tokens: Some(0),
        cache_read_cost_usd: Some(0.0),
        re_prefill_cost_usd: Some(0.0),
        output_cost_usd: Some(0.0),
        additional_switch_cost_usd: Some(0.0),
        provider_billed_cost_usd: Some(0.0),
    };
    let mut seen = std::collections::HashSet::<(String, String)>::new();
    let mut previous: Option<(String, String, u64)> = None;
    let mut gap = false;
    for message in entries
        .iter()
        .filter_map(SessionEntry::message)
        .filter(|m| m.role() == "assistant")
    {
        let usage = RequestUsage::from_message(message);
        if usage
            .as_ref()
            .is_some_and(|u| u.prompt == 0 && u.output == 0)
            && is_failed_response(message)
        {
            continue;
        }
        let Some(usage) = usage else {
            previous = None;
            gap = true;
            record_gap(&mut out, message);
            continue;
        };
        let key = (usage.provider.to_owned(), usage.model.to_owned());
        let identity_known = !key.0.is_empty() && !key.1.is_empty();
        let changed = previous
            .as_ref()
            .filter(|_| identity_known)
            .map(|p| (p.0.as_str(), p.1.as_str()) != (key.0.as_str(), key.1.as_str()));
        let ideal = previous
            .as_ref()
            .map(|p| if usage.prompt >= p.2 { p.2 } else { 0 })
            .unwrap_or(0);
        let cached = if !identity_known || gap || (changed == Some(true) && seen.contains(&key)) {
            None
        } else if changed == Some(true) || previous.is_none() {
            Some(0)
        } else {
            Some(ideal)
        };
        let prefill = cached.map(|cached| usage.prompt - cached);
        let rates = rates_for(usage.provider, usage.model, usage.prompt);
        add_optional_tokens(&mut out.cache_read_tokens, cached);
        add_optional_tokens(&mut out.re_prefill_tokens, prefill);
        add_optional_cost(
            &mut out.cache_read_cost_usd,
            cached,
            rates.as_ref().map(|r| r.cache_read),
        );
        add_optional_cost(
            &mut out.re_prefill_cost_usd,
            prefill,
            rates.as_ref().map(|r| r.input),
        );
        add_cost(
            &mut out.output_cost_usd,
            usage.output,
            rates.as_ref().map(|r| r.output),
        );
        let extra = if cached.is_none() {
            None
        } else if changed == Some(true) {
            Some(ideal)
        } else {
            Some(0)
        };
        let difference = rates.as_ref().and_then(|r| {
            (r.input.is_finite()
                && r.input >= 0.0
                && r.cache_read.is_finite()
                && r.cache_read >= 0.0)
                .then_some(r.input - r.cache_read)
        });
        add_signed_cost(&mut out.additional_switch_cost_usd, extra, difference);
        out.provider_billed_cost_usd = out
            .provider_billed_cost_usd
            .zip(provider_bill(message))
            .and_then(|(total, cost)| {
                let result = total + cost;
                result.is_finite().then_some(result)
            });
        out.turns.push(ColdStartTurn {
            provider: key.0.clone(),
            model: key.1.clone(),
            prompt_tokens: Some(usage.prompt),
            cache_read_tokens: cached,
            re_prefill_tokens: prefill,
            model_changed: changed,
        });
        if identity_known {
            seen.insert(key.clone());
            previous = Some((key.0, key.1, usage.prompt));
            gap = false;
        } else {
            previous = None;
            gap = true;
        }
    }
    if out.turns.is_empty() {
        out.provider_billed_cost_usd = None;
    }
    out
}

fn add_signed_cost(total: &mut Option<f64>, count: Option<u64>, rate: Option<f64>) {
    *total = match count {
        Some(0) => *total,
        Some(n) => total
            .zip(rate)
            .filter(|(_, rate)| rate.is_finite())
            .map(|(value, rate)| value + n as f64 * rate / 1_000_000.0)
            .filter(|value| value.is_finite()),
        None => None,
    };
}

fn add_optional_tokens(total: &mut Option<u64>, count: Option<u64>) {
    *total = total.zip(count).map(|(a, b)| a.saturating_add(b));
}

fn add_optional_cost(total: &mut Option<f64>, count: Option<u64>, rate: Option<f64>) {
    match count {
        Some(n) => add_cost(total, n, rate),
        None => *total = None,
    }
}

fn provider_bill(message: &AgentMessage) -> Option<f64> {
    let cost = match message {
        AgentMessage::Standard(Message::Assistant(message))
            if message.usage.cost.total_from_provider == Some(true) =>
        {
            Some(message.usage.cost.total)
        }
        AgentMessage::Custom(message)
            if message
                .get("usage")?
                .get("cost")?
                .get("totalFromProvider")?
                .as_bool()
                == Some(true) =>
        {
            message.get("usage")?.get("cost")?.get("total")?.as_f64()
        }
        _ => None,
    }?;
    (cost.is_finite() && cost >= 0.0).then_some(cost)
}

fn record_gap(out: &mut ColdStartAttribution, message: &AgentMessage) {
    out.cache_read_tokens = None;
    out.re_prefill_tokens = None;
    out.cache_read_cost_usd = None;
    out.re_prefill_cost_usd = None;
    out.output_cost_usd = None;
    out.additional_switch_cost_usd = None;
    // An itemized bill can be observed even if the cache split is missing.
    out.provider_billed_cost_usd = out
        .provider_billed_cost_usd
        .zip(provider_bill(message))
        .map(|(total, cost)| total + cost)
        .filter(|t| t.is_finite());
    let field = |name: &str| match message {
        AgentMessage::Custom(obj) => obj
            .get(name)
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    };
    out.turns.push(ColdStartTurn {
        provider: field("provider"),
        model: field("model"),
        prompt_tokens: None,
        cache_read_tokens: None,
        re_prefill_tokens: None,
        model_changed: None,
    });
}
