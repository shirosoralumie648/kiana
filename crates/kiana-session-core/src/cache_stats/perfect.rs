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
