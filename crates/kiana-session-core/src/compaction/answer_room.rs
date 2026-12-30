//! 发请求前的回答空间估算。
//!
//! 上下文接近窗口上限时，适配器 [`kiana_ai::api::simple_options::clamp_max_tokens_to_context`]
//! 会把 `max_tokens` 压到 `window - estimated_input - 4096`。如果只剩几十个甚至 1 个 token，
//! 模型只能吐出半个词，随后再触发压缩和重试，既多付一次输入费用又白等一轮。这里在发送前
//! 先估算剩余回答空间，空间低于最低值时由会话层先压缩；压缩后仍放不下就给出占用构成，
//! 不再发送小到无法完成回答的请求。
//!
//! # 口径
//! - 输入估算复用 [`kiana_ai::utils::estimate::estimate_context_tokens`]，与适配器
//!   `clamp_max_tokens_to_context` 使用同一套估算和 4096 输出安全余量；
//! - 最低回答空间按窗口比例并封顶 4096 token（常见一次改文件的量）；模型声明的
//!   `max_tokens` 更小时以模型上限为准；
//! - 系统提示词与工具说明从首条 system 消息的 `toolsAdded`/`toolsRemoved` 拆出，用来解释
//!   小窗口里是什么占满了空间；
//! - 纯函数，无 I/O、无锁，可并发调用。

use kiana_ai::types::{Message, SystemMessage, TranscriptContext};
use kiana_ai::utils::estimate::{estimate_context_tokens, estimate_text_tokens};
use kiana_ai::utils::text::get_system_message_text;
use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};

/// 适配器在上下文窗口里预留的输出安全余量。
///
/// 必须与 `kiana_ai::api::simple_options` 的 `CONTEXT_SAFETY_TOKENS` 保持一致；那边是私有
/// 常量，且行为由黄金 fixture 锁定，因此这里单独保留同值常量。
const ANSWER_ROOM_SAFETY_TOKENS: u64 = 4096;
/// 正常回答一次改文件大致需要的 token 数（最低值上限）。
const PREFERRED_MIN_ANSWER_TOKENS: u64 = 4096;
/// 小窗口按窗口的八分之一留回答空间。
const MIN_ANSWER_WINDOW_DIVISOR: u64 = 8;

/// 发请求前的回答空间估算与占用构成。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerRoomEstimate {
    /// 模型上下文窗口；0 表示未知。
    pub context_window: u64,
    /// 输入估算 token（含系统提示词、工具说明与历史消息）。
    pub estimated_input_tokens: u64,
    /// 适配器会扣掉的输出安全余量。
    pub safety_reserve_tokens: u64,
    /// 扣掉输入估算与安全余量后还能用于回答的 token。
    pub available_answer_tokens: u64,
    /// 本次窗口下希望至少留出的回答 token。
    pub minimum_answer_tokens: u64,
    /// 系统提示词（含命名 sections）的估算 token。
    pub system_prompt_tokens: u64,
    /// 工具定义（`toolsAdded`/`toolsRemoved`）的估算 token。
    pub tool_definition_tokens: u64,
    /// 历史消息的估算 token（输入估算减去系统提示词与工具说明）。
    pub history_tokens: u64,
}

impl AnswerRoomEstimate {
    /// 回答空间是否足够。窗口未知或最低要求为 0 时不做限制。
    pub fn fits(&self) -> bool {
        self.context_window == 0
            || self.minimum_answer_tokens == 0
            || self.available_answer_tokens >= self.minimum_answer_tokens
    }

    /// 系统提示词加工具说明是否已经占掉窗口一半以上。
    fn prompt_and_tools_dominate(&self) -> bool {
        self.context_window > 0
            && self
                .system_prompt_tokens
                .saturating_add(self.tool_definition_tokens)
                .saturating_mul(2)
                > self.context_window
    }

    /// 距离最低回答空间还差多少 token。
    fn shortfall_tokens(&self) -> u64 {
        self.minimum_answer_tokens
            .saturating_sub(self.available_answer_tokens)
    }

    /// 面向用户的拒绝原因：窗口、占用构成、是否尝试过压缩以及可执行的调整建议。
    ///
    /// `compaction_enabled` 为 false 表示自动压缩关闭；`compaction_attempted` 表示本次发送前
    /// 已经调用过自动压缩。两者一起决定状态说明，不改变数字口径。
    pub fn explanation(&self, compaction_enabled: bool, compaction_attempted: bool) -> String {
        let body = format!(
            "上下文窗口（context window）{} token，输入估算 {} token（系统提示词 {}、工具说明 {}、\
             历史消息 {}），扣除输出安全余量 {} 后仅剩 {} token 可用于回答，\
             最低需要 {} token（还差 {} token）",
            self.context_window,
            self.estimated_input_tokens,
            self.system_prompt_tokens,
            self.tool_definition_tokens,
            self.history_tokens,
            self.safety_reserve_tokens,
            self.available_answer_tokens,
            self.minimum_answer_tokens,
            self.shortfall_tokens()
        );
        let status = match (compaction_enabled, compaction_attempted) {
            (false, _) => "自动压缩已关闭，未尝试压缩。",
            (true, true) => "已尝试自动压缩，仍放不下。",
            (true, false) => "自动压缩未能腾出足够空间。",
        };
        let advice = if self.prompt_and_tools_dominate() {
            "系统提示词和工具说明已占窗口一半以上，建议减少启用的工具（精简模式）、\
             换更大窗口的模型，或新开会话。"
        } else if compaction_attempted {
            "请换更大窗口的模型，或新开会话。"
        } else {
            "请开启自动压缩后重试、手动执行 /compact、换更大窗口的模型，或新开会话。"
        };
        format!("无法发送请求：{body}。{status}{advice}")
    }
}

/// 按窗口与模型输出上限计算最低回答空间。
///
/// 窗口未知（0）返回 0；已知时取 `min(4096, max(1, window / 8))`，若模型声明了正的
/// `max_tokens` 再取两者的较小值，避免要求超过模型自身能输出的 token。
fn minimum_answer_tokens(context_window: u64, model_max_tokens: Option<u64>) -> u64 {
    if context_window == 0 {
        return 0;
    }
    let proportional = (context_window / MIN_ANSWER_WINDOW_DIVISOR).max(1);
    let minimum = PREFERRED_MIN_ANSWER_TOKENS.min(proportional);
    match model_max_tokens.filter(|value| *value > 0) {
        Some(model_max) => minimum.min(model_max),
        None => minimum,
    }
}

/// 估算输入里系统提示词与工具说明各占多少 token。
fn estimate_prompt_components(transcript: &TranscriptContext) -> (u64, u64) {
    let mut system_prompt_tokens = 0;
    let mut tool_definition_tokens = 0;
    for message in &transcript.as_context().messages {
        if let Message::System(system) = message {
            system_prompt_tokens += estimate_text_tokens(&get_system_message_text(system));
            tool_definition_tokens += estimate_system_tool_tokens(system);
        }
    }
    (system_prompt_tokens, tool_definition_tokens)
}

/// 与 `kiana_ai::utils::estimate` 的内部口径一致：空数组与 null 为 0，其它值按 JSON 文本估算。
fn estimate_tools_tokens(tools: &serde_json::Value) -> u64 {
    match tools {
        serde_json::Value::Array(items) if items.is_empty() => 0,
        serde_json::Value::Null => 0,
        other => estimate_text_tokens(&stringify(other)),
    }
}

/// system 消息里 `toolsAdded`/`toolsRemoved` 序列化后的 token 估算。
fn estimate_system_tool_tokens(message: &SystemMessage) -> u64 {
    let mut total = 0;
    if let Some(tools) = &message.tools_added {
        total += estimate_tools_tokens(&serde_json::to_value(tools).unwrap_or_default());
    }
    if let Some(tools) = &message.tools_removed {
        total += estimate_tools_tokens(&serde_json::to_value(tools).unwrap_or_default());
    }
    total
}

fn answer_room_budget(
    estimated_input_tokens: u64,
    context_window: u64,
    model_max_tokens: Option<u64>,
) -> (u64, u64, u64) {
    let reserve = if context_window == 0 {
        0
    } else {
        ANSWER_ROOM_SAFETY_TOKENS
    };
    let available = context_window
        .saturating_sub(estimated_input_tokens)
        .saturating_sub(reserve);
    (
        reserve,
        available,
        minimum_answer_tokens(context_window, model_max_tokens),
    )
}

/// Check the answer budget using the input token estimate from request precheck.
pub fn answer_room_fits(
    estimated_input_tokens: u64,
    context_window: u64,
    model_max_tokens: Option<u64>,
) -> bool {
    let (_, available, minimum) =
        answer_room_budget(estimated_input_tokens, context_window, model_max_tokens);
    available >= minimum
}

/// 估算当前上下文还能留多少回答空间。
///
/// 窗口为 0 表示未知，此时 `fits()` 恒为 true，不触发压缩或拒绝。
pub fn estimate_answer_room(
    transcript: &TranscriptContext,
    context_window: u64,
    model_max_tokens: Option<u64>,
) -> AnswerRoomEstimate {
    let estimated_input_tokens = estimate_context_tokens(transcript).tokens;
    let (safety_reserve_tokens, available_answer_tokens, minimum_answer_tokens) =
        answer_room_budget(estimated_input_tokens, context_window, model_max_tokens);
    let (system_prompt_tokens, tool_definition_tokens) = estimate_prompt_components(transcript);
    let history_tokens = estimated_input_tokens
        .saturating_sub(system_prompt_tokens)
        .saturating_sub(tool_definition_tokens);
    AnswerRoomEstimate {
        context_window,
        estimated_input_tokens,
        safety_reserve_tokens,
        available_answer_tokens,
        minimum_answer_tokens,
        system_prompt_tokens,
        tool_definition_tokens,
        history_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{Context, Tool, UserContent, UserMessage, UserRole};
    use kiana_ai::utils::transcript::normalize_context;

    fn user_message(text: &str) -> Message {
        Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_string()),
            timestamp: 0,
        })
    }

    fn transcript(system: &str, tools: Option<Vec<Tool>>, user: &str) -> TranscriptContext {
        normalize_context(&Context {
            system_prompt: Some(system.to_string()),
            messages: vec![user_message(user)],
            tools,
        })
    }

    #[test]
    fn prechecked_input_uses_the_same_answer_room_boundary() {
        let input = transcript("system", None, "request");
        let estimated = estimate_context_tokens(&input).tokens;
        for window in [0, 1, 4_096 + estimated + 64, 16_384] {
            for max_tokens in [None, Some(0), Some(64), Some(65)] {
                let room = estimate_answer_room(&input, window, max_tokens);
                assert_eq!(answer_room_fits(estimated, window, max_tokens), room.fits());
            }
        }
    }

    #[test]
    fn minimum_answer_tokens_scales_with_window_and_model_cap() {
        assert_eq!(minimum_answer_tokens(0, None), 0);
        assert_eq!(minimum_answer_tokens(10, None), 1);
        assert_eq!(minimum_answer_tokens(1_000, None), 125);
        assert_eq!(minimum_answer_tokens(4_096, None), 512);
        assert_eq!(minimum_answer_tokens(8_192, None), 1_024);
        assert_eq!(minimum_answer_tokens(16_000, None), 2_000);
        assert_eq!(minimum_answer_tokens(32_768, None), 4_096);
        assert_eq!(minimum_answer_tokens(128_000, None), 4_096);
        // 模型自身输出上限更小时以模型为准；0 视为未声明，不把最低值压成 0。
        assert_eq!(minimum_answer_tokens(16_000, Some(777)), 777);
        assert_eq!(minimum_answer_tokens(16_000, Some(0)), 2_000);
    }

    #[test]
    fn estimate_answer_room_splits_prompt_tools_and_history() {
        let tools = vec![Tool {
            name: "read".to_string(),
            description: "Read a file from disk".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}}
            }),
            constrained_sampling: None,
        }];
        let transcript = transcript(&"s".repeat(100), Some(tools), &"x".repeat(700));
        let estimate = estimate_answer_room(&transcript, 1_000, None);
        let expected_input = estimate_context_tokens(&transcript).tokens;

        assert_eq!(estimate.context_window, 1_000);
        assert_eq!(estimate.estimated_input_tokens, expected_input);
        assert_eq!(estimate.safety_reserve_tokens, ANSWER_ROOM_SAFETY_TOKENS);
        assert_eq!(estimate.available_answer_tokens, 0);
        assert_eq!(estimate.minimum_answer_tokens, 125);
        assert_eq!(estimate.system_prompt_tokens, 29);
        assert!(estimate.tool_definition_tokens > 0);
        assert_eq!(
            estimate.history_tokens,
            expected_input
                .saturating_sub(estimate.system_prompt_tokens)
                .saturating_sub(estimate.tool_definition_tokens)
        );
        assert!(!estimate.fits());
        assert!(!estimate.prompt_and_tools_dominate());

        let explanation = estimate.explanation(true, true);
        assert!(explanation.contains("context window"), "{explanation}");
        assert!(explanation.contains("系统提示词 29"), "{explanation}");
        assert!(explanation.contains("工具说明"), "{explanation}");
        assert!(explanation.contains("最低需要 125"), "{explanation}");
        assert!(explanation.contains("已尝试自动压缩"), "{explanation}");
    }

    #[test]
    fn enough_room_fits_and_unknown_window_is_unrestricted() {
        let transcript = transcript("system", None, &"x".repeat(700));
        let fits = estimate_answer_room(&transcript, 16_000, None);
        assert_eq!(
            fits.available_answer_tokens,
            16_000 - fits.estimated_input_tokens - 4096
        );
        assert_eq!(fits.minimum_answer_tokens, 2_000);
        assert!(fits.fits());

        let unknown = estimate_answer_room(&transcript, 0, None);
        assert_eq!(unknown.safety_reserve_tokens, 0);
        assert_eq!(unknown.minimum_answer_tokens, 0);
        assert!(unknown.fits());
    }

    #[test]
    fn fits_boundary_and_compaction_disabled_explanation() {
        let mut estimate = AnswerRoomEstimate {
            context_window: 8_000,
            estimated_input_tokens: 3_000,
            safety_reserve_tokens: 4_096,
            available_answer_tokens: 1_000,
            minimum_answer_tokens: 1_000,
            system_prompt_tokens: 3_000,
            tool_definition_tokens: 2_000,
            history_tokens: 0,
        };
        assert!(estimate.fits());
        estimate.available_answer_tokens = 999;
        assert!(!estimate.fits());
        assert_eq!(estimate.shortfall_tokens(), 1);
        assert!(estimate.prompt_and_tools_dominate());
        let explanation = estimate.explanation(false, false);
        assert!(explanation.contains("自动压缩已关闭"), "{explanation}");
        assert!(explanation.contains("精简模式"), "{explanation}");
    }
}
