//! 上下文 token 估算与压缩阈值。

use crate::session_manager::{SessionEntry, SessionProjection};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{JsonValue, Message, StopReason, SystemMessage, Usage, UsageCost};
use kiana_ai::utils::transcript::get_current_system_message;

use crate::compaction::utils::json_object_to_value;

use super::estimate::{estimate_tokens, js_number_value, js_truthy};
use super::projection::{recover_unknown_message_entry, recovered_projection};
use super::{CompactionSettings, ContextUsageEstimate};

/// 从 usage 计算上下文 token 总数：`totalTokens` 优先，否则分量求和。
///
/// `total_tokens == 0` 被当作“provider 没给”的哨兵（反序列化缺 `totalTokens` 时正是
/// 填 0），回退到 input + output + cacheRead + cacheWrite 的饱和求和；负值在 `u64` 中
/// 不可表示。该函数的结果决定 usage 是否有效（`> 0`），也是自动压缩阈值的输入。
///
/// TS: `compaction.ts#calculateContextTokens`
pub fn calculate_context_tokens(usage: &Usage) -> u64 {
    if usage.total_tokens != 0 {
        usage.total_tokens
    } else {
        usage
            .input
            .saturating_add(usage.output)
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write)
    }
}

/// 从消息中取有效 usage（跳过 aborted / error / 全零）。
///
/// TS: `compaction.ts#getAssistantUsage`
fn get_assistant_usage(message: &AgentMessage) -> Option<Usage> {
    if message.role() != "assistant" {
        return None;
    }
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            if assistant.stop_reason == StopReason::Aborted
                || assistant.stop_reason == StopReason::Error
            {
                return None;
            }
            if calculate_context_tokens(&assistant.usage) > 0 {
                Some(assistant.usage.clone())
            } else {
                None
            }
        }
        AgentMessage::Custom(object) => {
            // 原始对象回放（带额外键的标准消息）：按 TS 的运行期字段读取。
            let stop_reason = object
                .get("stopReason")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            if stop_reason == "aborted" || stop_reason == "error" {
                return None;
            }
            let usage_value = object.get("usage")?;
            if !js_truthy(usage_value) {
                return None;
            }
            let usage = usage_from_json_lenient(usage_value)?;
            if calculate_context_tokens(&usage) > 0 {
                Some(usage)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 读取 JSON 数值为 token 计数（忽略缺省、非数值、负数与非有限值）。
fn json_token_count(value: Option<&JsonValue>) -> Option<u64> {
    value
        .and_then(JsonValue::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value as u64)
}

/// 读取 JSON 值为 token 计数（JS `Number(value)` 后取整；缺省/非有限/负数按 0）。
///
/// `Usage` 的冻结字段是 `u64`，无法表达 JS 的 `undefined`/`NaN`；只有已经通过
/// `calculateContextTokens > 0` 校验的 usage 才会走到这里。
fn json_token_value(value: Option<&JsonValue>) -> u64 {
    let number = value.map(js_number_value).unwrap_or(0.0);
    if number.is_finite() && number >= 0.0 {
        number as u64
    } else {
        0
    }
}

/// 读取 JSON 数值为 cost（TS 不校验；缺省 / 非数值按 0）。
fn json_cost_number(value: Option<&JsonValue>) -> f64 {
    value.and_then(JsonValue::as_f64).unwrap_or(0.0)
}

/// 从原始 JSON 宽松解析 usage（TS 不校验字段；provider 常常省略 `totalTokens`）。
///
/// TS 的 `getAssistantUsage` 用 `calculateContextTokens(usage) > 0` 判断有效性：
/// `usage.totalTokens || usage.input + usage.output + usage.cacheRead + usage.cacheWrite`。
/// 真值 `totalTokens` 直接参与数值比较；否则四个分量求和，**缺任何一个都是 `undefined`，
/// 求和为 `NaN`，比较恒为 false**（该 usage 被忽略，估算回退到 chars/4）。
/// 负的 `totalTokens`（真值但 `> 0` 为 false）与非数值 `totalTokens` 同样无效。
///
/// TS 的 `getAssistantUsage` 原样返回会话文件里的 usage 对象：`cost`、`reasoning`、
/// `cacheWrite1h` 都必须保留。源对象省略 `totalTokens` 时用 `0` 表示缺省（`Usage` 的
/// 冻结字段是 `u64`，无法表达“键不存在”；`calculateContextTokens` 的 `0 → 分量求和`
/// 回退与 JS 的 `undefined || sum` 等价）。
///
/// 表示能力边界：JS 里字符串分量参与 `+` 会做字符串拼接（`"500" + 0` 得到 `"5000"`），
/// `Usage` 的 `u64` 字段只能按数值保存；这里对每个字段做 `Number()` 转换。
fn usage_from_json_lenient(value: &JsonValue) -> Option<Usage> {
    let object = value.as_object()?;
    let total_value = object.get("totalTokens");
    let input_value = object.get("input");
    let output_value = object.get("output");
    let cache_read_value = object.get("cacheRead");
    let cache_write_value = object.get("cacheWrite");

    // TS 的 `totalTokens || sum` 后接 `> 0`。
    let context_tokens = match total_value {
        Some(total) if js_truthy(total) => js_number_value(total),
        _ => match (
            input_value,
            output_value,
            cache_read_value,
            cache_write_value,
        ) {
            (Some(input), Some(output), Some(cache_read), Some(cache_write)) => {
                js_number_value(input)
                    + js_number_value(output)
                    + js_number_value(cache_read)
                    + js_number_value(cache_write)
            }
            // 缺分量 → `undefined`，JS 求和为 NaN。
            _ => f64::NAN,
        },
    };
    if context_tokens.is_nan() || context_tokens <= 0.0 {
        return None;
    }

    let total_tokens = match total_value {
        Some(total) if js_truthy(total) => json_token_value(Some(total)),
        _ => 0,
    };
    let cost = object.get("cost").and_then(JsonValue::as_object);
    let read_cost = |key: &str| json_cost_number(cost.and_then(|cost| cost.get(key)));
    Some(Usage {
        input: json_token_value(input_value),
        output: json_token_value(output_value),
        cache_read: json_token_value(cache_read_value),
        cache_write: json_token_value(cache_write_value),
        cache_write1h: json_token_count(object.get("cacheWrite1h")),
        reasoning: json_token_count(object.get("reasoning")),
        total_tokens,
        cost: UsageCost {
            input: read_cost("input"),
            output: read_cost("output"),
            cache_read: read_cost("cacheRead"),
            cache_write: read_cost("cacheWrite"),
            total: read_cost("total"),
            total_from_provider: cost
                .and_then(|cost| cost.get("totalFromProvider"))
                .and_then(JsonValue::as_bool),
        },
        cache_read_evidence: object
            .get("cacheReadEvidence")
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        web_search_requests: json_token_count(object.get("webSearchRequests"))
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32,
    })
}

/// 从会话条目中找到最后一个有效的 assistant usage。
///
/// 从后向前扫描，跳过非 `message` 条目；每条消息经 `get_assistant_usage` 过滤
/// （aborted/error stop 与全零 usage 都无效），返回第一条有效 usage 的克隆。该函数也是
/// `kiana-coding-agent` SDK 导出面的一部分。
///
/// TS 只判断 `entry.type === "message"`，不校验结构字段；kiana-session-core 降级成
/// [`SessionEntry::Unknown`] 的 message 条目同样参与（见 `recover_unknown_message_entry`）。
///
/// TS: `compaction.ts#getLastAssistantUsage`
pub fn get_last_assistant_usage(entries: &[SessionEntry]) -> Option<Usage> {
    for entry in entries.iter().rev() {
        if entry.kind() != "message" {
            continue;
        }
        let recovered = recover_unknown_message_entry(entry);
        let message = match recovered.as_ref() {
            Some(SessionEntry::Message(message_entry)) => Some(&message_entry.message),
            _ => match entry {
                SessionEntry::Message(message_entry) => Some(&message_entry.message),
                _ => None,
            },
        };
        if let Some(message) = message
            && let Some(usage) = get_assistant_usage(message)
        {
            return Some(usage);
        }
    }
    None
}

/// 找到最后一个有效 usage 及其消息下标。
///
/// TS: `compaction.ts#getLastAssistantUsageInfo`
fn get_last_assistant_usage_info(messages: &[AgentMessage]) -> Option<(Usage, usize)> {
    for index in (0..messages.len()).rev() {
        if let Some(usage) = get_assistant_usage(&messages[index]) {
            return Some((usage, index));
        }
    }
    None
}

/// 从消息估算上下文 token：有 usage 时以它为锚，之后的消息单独估算。
///
/// usage 记录的是“产生它的那次请求所看到的上下文”，因此覆盖了该消息之前的全部历史；
/// 只有 `index + 1..` 的尾随消息需要逐条估算。返回的 `last_usage_index` 是 `messages`
/// 的下标（不是会话条目下标），调用方可用它把锚点映射回来源条目。
///
/// TS: `compaction.ts#estimateContextTokens`
pub fn estimate_context_tokens(messages: &[AgentMessage]) -> ContextUsageEstimate {
    let Some((usage, index)) = get_last_assistant_usage_info(messages) else {
        let estimated: u64 = messages
            .iter()
            .map(estimate_tokens)
            .fold(0, u64::saturating_add);
        return ContextUsageEstimate {
            tokens: estimated,
            usage_tokens: 0,
            trailing_tokens: estimated,
            last_usage_index: None,
        };
    };

    let usage_tokens = calculate_context_tokens(&usage);
    let mut trailing_tokens = 0u64;
    for message in &messages[index + 1..] {
        trailing_tokens = trailing_tokens.saturating_add(estimate_tokens(message));
    }

    if trailing_tokens > 0 && usage_tokens >= 512 {
        let prefix = messages[..=index]
            .iter()
            .map(estimate_tokens)
            .fold(0, u64::saturating_add);
        trailing_tokens = calibrated_tokens(trailing_tokens, prefix, usage_tokens);
    }
    ContextUsageEstimate {
        tokens: usage_tokens.saturating_add(trailing_tokens),
        usage_tokens,
        trailing_tokens,
        last_usage_index: Some(index),
    }
}

/// `getCurrentSystemMessage(messages)` 的 AgentMessage 版本：只回放 system 消息。
///
/// 所有 system 消息会被回放成一条“当前系统提示”（正文按顺序拼接，sections 依次应用
/// 补丁），而不是只取最后一条。
///
/// 原始对象回放（带额外键的标准消息）会先按 [`SystemMessage`] 宽松解析。
fn current_system_message(messages: &[AgentMessage]) -> Option<SystemMessage> {
    let system_messages: Vec<Message> = messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::System(system)) => {
                Some(Message::System(system.clone()))
            }
            AgentMessage::Custom(object) => {
                if object.get("role").and_then(JsonValue::as_str) != Some("system") {
                    return None;
                }
                serde_json::from_value::<SystemMessage>(json_object_to_value(object))
                    .ok()
                    .map(Message::System)
            }
            _ => None,
        })
        .collect();
    if system_messages.is_empty() {
        return None;
    }
    get_current_system_message(&system_messages)
}

/// 估算投影后的上下文：usage 若早于最近一次 context_edit/compaction 则不再可信。
///
/// 处理顺序：
/// 1. 先补回 session-core 丢失的 Unknown `message` 条目（`recovered_projection`）；
/// 2. 用 [`estimate_context_tokens`] 正常估算。随后把最后一条 usage 所在的消息下标映射到
///    投影条目、再到 `branch_entries`；如果该条目的位置不晚于最近一条
///    `context_edit`/`compaction`（或映射不到），说明 usage 之后上下文被改写/压缩过，
///    锚点作废；
/// 3. 作废时从头估算：把全部 system 消息回放成一条“当前系统提示”计入一次，其余消息
///    逐条计入，避免历史 system 快照被重复计数。
///
/// 该函数是自动压缩阈值判断的输入，只读会话，不产生副作用。
///
/// TS: `compaction.ts#estimateProjectedContextTokens`
pub fn estimate_projected_context_tokens(
    projection: &SessionProjection,
    branch_entries: &[SessionEntry],
) -> ContextUsageEstimate {
    // kiana-session-core 的投影会丢掉 Unknown message 条目的消息；估算前补回（TS 不校验字段）。
    let recovered = recovered_projection(projection, branch_entries);
    let projection = recovered.as_ref();

    let estimate = estimate_context_tokens(&projection.messages);
    if let Some(last_usage_index) = estimate.last_usage_index {
        // 把投影消息下标映射回来源条目：累计每条目的消息数，第一个覆盖该下标的条目即锚点。
        let mut projected_message_index = 0usize;
        let mut usage_entry_id: Option<String> = None;
        for entry in &projection.entries {
            let next_message_index = projected_message_index + entry.messages.len();
            if last_usage_index < next_message_index {
                usage_entry_id = Some(entry.source_entry.id().to_string());
                break;
            }
            projected_message_index = next_message_index;
        }

        // 把 usage 锚点映射回 branch_entries 下标，再与最近一次 context_edit/compaction
        // 的位置比较：锚点更早说明它记录的上下文已被改写。
        let usage_entry_index = usage_entry_id
            .as_deref()
            .and_then(|id| branch_entries.iter().position(|entry| entry.id() == id));
        let latest_invalidating_entry_index = branch_entries
            .iter()
            .rposition(|entry| entry.kind() == "context_edit" || entry.kind() == "compaction");

        let usage_index = usage_entry_index.map_or(-1, |index| index as i64);
        let invalidating_index = latest_invalidating_entry_index.map_or(-1, |index| index as i64);
        if usage_index > invalidating_index {
            return estimate;
        }
    }

    estimate_messages_without_usage(&projection.messages)
}

/// 回放当前 system 提示一次，其余消息逐条估算。
pub(super) fn estimate_messages_without_usage(messages: &[AgentMessage]) -> ContextUsageEstimate {
    let current_system = current_system_message(messages);
    let mut tokens = current_system
        .map(|system| estimate_tokens(&AgentMessage::Standard(Message::System(system))))
        .unwrap_or(0);
    for message in messages {
        if message.role() != "system" {
            tokens = tokens.saturating_add(estimate_tokens(message));
        }
    }
    ContextUsageEstimate {
        tokens,
        usage_tokens: 0,
        trailing_tokens: tokens,
        last_usage_index: None,
    }
}

/// 是否应触发压缩：`contextTokens > contextWindow - reserveTokens`。
///
/// `context_tokens` 通常来自 [`estimate_context_tokens`] 或
/// [`estimate_projected_context_tokens`]，单位 token。返回 `true` 只表示“达到阈值”；
/// 是否真正执行由会话层决定（还受模型可用性、扩展取消等影响）。
///
/// Rust 侧用 `u128` 比较，避免 `reserveTokens > contextWindow` 时无符号下溢
/// （JS 会得到负数，比较结果等价）。
///
/// TS: `compaction.ts#shouldCompact`
pub fn should_compact(
    context_tokens: u64,
    context_window: u64,
    settings: &CompactionSettings,
) -> bool {
    if !settings.enabled {
        return false;
    }
    u128::from(context_tokens) + u128::from(settings.reserve_tokens) > u128::from(context_window)
}

/// The last valid provider usage already covers the prefix. Scale only
/// newly estimated tokens. Short samples and a small drift should not
/// change the next cut. Bound corrections for missing tool schemas or
/// providers reporting only one component of the total.
pub(super) fn calibrated_tokens(tokens: u64, estimate: u64, measured: u64) -> u64 {
    if estimate < 512
        || measured < 512
        || u128::from(measured.abs_diff(estimate)) * 10 <= u128::from(measured) * 3
    {
        return tokens;
    }
    let ratio = (measured as f64 / estimate as f64).clamp(0.25, 4.0);
    (tokens as f64 * ratio).ceil() as u64
}

#[cfg(test)]
mod tests {
    use super::{super::estimate::text_units, calibrated_tokens};

    #[test]
    fn trailing_estimates_follow_measured_provider_usage_across_languages() {
        // Reference counts obtained with tiktoken 0.14.0, cl100k_base and o200k_base.
        // Each prefix is encoded as a single string, including its last newline.
        // Estimate a separate continuation twice as long as the billed prefix.
        for (sample, measured) in [
            (
                "把上一次的修改整理成一份报告，保留项目名称和最近三条用户消息。",
                [1120u64, 880],
            ),
            (
                "Please keep the latest three messages and confirm that the project passed all checks.\n",
                [600, 600],
            ),
            (
                "fn collect(ids: &[u64]) -> Vec<u64> { ids.iter().copied().filter(|id| *id > 2).collect() }\n",
                [1320, 1320],
            ),
        ] {
            let local = text_units(&sample.repeat(40)).div_ceil(4);
            for usage in measured {
                let predicted =
                    calibrated_tokens(text_units(&sample.repeat(80)).div_ceil(4), local, usage);
                assert!(
                    predicted.abs_diff(usage * 2) * 10 <= usage * 2 * 3,
                    "{predicted} for {sample}"
                );
            }
        }
    }

    #[test]
    fn anchors_do_not_amplify_noise_or_untrusted_usage() {
        assert_eq!(calibrated_tokens(300, 50, 3000), 300);
        assert_eq!(calibrated_tokens(300, 1300, 1000), 300);
        assert_eq!(calibrated_tokens(300, 1000, 2000), 600);
        assert_eq!(calibrated_tokens(300, 1000, u64::MAX), 1200);
    }

    #[test]
    fn lenient_usage_reads_web_search_requests() {
        let value = kiana_json::js_parse::parse(
            r#"{"totalTokens":120,"input":100,"output":20,"webSearchRequests":4}"#,
        )
        .expect("valid usage json");
        let usage = super::usage_from_json_lenient(&value).expect("valid usage");
        assert_eq!(usage.web_search_requests, 4);

        let legacy = kiana_json::js_parse::parse(r#"{"totalTokens":120,"input":100,"output":20}"#)
            .expect("valid legacy usage json");
        let usage = super::usage_from_json_lenient(&legacy).expect("valid legacy usage");
        assert_eq!(usage.web_search_requests, 0);
    }
}
