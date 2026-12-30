//! 上下文 token 估算。
//!
//! 优先用最近一次适用的 assistant 消息的 `usage`，再叠加其后的消息。估算文本时按 Unicode
//! 码位加权，图片仍使用固定预算。
//!
//! # 为什么需要估算
//!
//! 真实 token 数只有 provider 返回的 `usage` 才知道；但在**发请求之前**就要决定还能留多少输出
//! 预算（`api::simple_options::clamp_max_tokens_to_context` 用
//! `contextWindow - estimate.tokens - 4096`）。权重采用保守的启发式，只用于预算夹取与压缩
//! 阈值，精确计量以服务端分词为准。
//!
//! # 两种数据来源
//!
//! - 存在「适用」的 assistant `usage` 时：直接采用 provider 上报的总量，只对**其后**的消息
//!   做字符估算（`trailing`）。
//! - 没有时（首轮、或上下文刚被压缩/改写）：逐条全量估算。
//!
//! # 调用方
//!
//! - `api::simple_options::clamp_max_tokens_to_context`：用 `tokens` 夹取输出预算。
//!
//! 「适用」的判定见 [`estimate_context_tokens_for_messages`] 与内部
//! `get_last_assistant_usage_info`：timestamp 不早于它之前的任何消息、`stop_reason` 不是
//! aborted/error、且 usage 总量 > 0。压缩摘要插入到旧 assistant 消息之后会让旧 usage 失效，
//! 正是靠 timestamp 比较实现的。
//!
//! # 重要约束
//!
//! - 只有**已归一化**的 [`TranscriptContext`] 才保证 system prompt 与 tools 已并入首条
//!   system 消息。按 [`Context`] 重载的 [`estimate_context_tokens_for_context`] 只读
//!   `messages`，未归一化的 `system_prompt`/`tools` 会被漏计；调用前先走
//!   `utils::transcript::normalize_context`。
//! - [`ContextUsageEstimate`] 的不变量：`tokens == usage_tokens + trailing_tokens`
//!   （无 usage 时 `usage_tokens = 0`，有 usage 时 `trailing_tokens` 是其后消息之和）。
//! - 全部是纯函数，无 I/O、无锁，可并发调用。

use crate::types::{
    AssistantContentBlock, Context, Message, SystemMessage, TranscriptContext, Usage, UserContent,
    UserContentBlock,
};
use crate::utils::text::{TextBlock, get_system_message_text};
use kiana_json::js_object::stringify;

/// `ContextUsageEstimate`。
///
/// 不变量：`tokens == usage_tokens + trailing_tokens`。`last_usage_index` 是相对于传入的
/// 消息切片的下标（不是消息在完整会话中的绝对位置），调用方若对切片做过裁剪需要自行换算。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContextUsageEstimate {
    /// 估算的上下文总 token 数。
    pub tokens: u64,
    /// 最近一次适用的 assistant `usage` 报告的 token 数。
    pub usage_tokens: u64,
    /// 该 `usage` 之后的消息估算出的 token 数。
    pub trailing_tokens: u64,
    /// 提供 `usage` 的那条消息在 `messages` 里的下标；没有时为 `None`。
    pub last_usage_index: Option<usize>,
}

// Fixed-point units keep the ASCII baseline exact and allow one rounding step per message.
const TOKEN_UNITS: u64 = 70;
const ASCII_TEXT_UNITS: u64 = 20;
const HALF_TOKEN_UNITS: u64 = TOKEN_UNITS / 2;

/// 每个 token 的普通 ASCII 字符数，供预算作保守估算。
pub const CHARS_PER_TOKEN: f64 = TOKEN_UNITS as f64 / ASCII_TEXT_UNITS as f64;
/// 图片对应的普通 ASCII 字符数。
///
/// 图片块不读取实际内容（尺寸、格式、编码都不看），统一按 4800 字符折算。
pub const ESTIMATED_IMAGE_CHARS: usize = 4800;

/// `calculateContextTokens(usage)`：`totalTokens` 为 0 时回退到各分项之和。
///
/// 先取 provider/适配器保证的 `total_tokens`（口径见 [`Usage`]：有的直接用上报值，有的由
/// 适配器重算），为 0 时才累加 `input + output + cache_read + cache_write`。`cache_write1h`
/// 是 `cache_write` 的子集、`reasoning` 是 `output` 的子集（见 [`Usage`] 的字段文档），
/// 因此都不能再加，否则重复计数。
pub fn calculate_context_tokens(usage: &Usage) -> u64 {
    if usage.total_tokens != 0 {
        return usage.total_tokens;
    }
    usage.input + usage.output + usage.cache_read + usage.cache_write
}

fn text_token_units(text: &str) -> u64 {
    text.chars()
        .map(|character| match character {
            // Word characters and whitespace keep the existing prose estimate. Dense code and
            // JSON punctuation cost about one token per two characters.
            _ if character.is_ascii_punctuation() => HALF_TOKEN_UNITS,
            _ if character.is_ascii() => ASCII_TEXT_UNITS,
            // Han ideographs average around 1.6 tokens each in the conservative budget.
            '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => 112,
            // Rare Han ideographs in the supplementary planes are more expensive to tokenize.
            '\u{20000}'..='\u{2ee5f}' | '\u{2f800}'..='\u{2fa1f}' | '\u{30000}'..='\u{33fff}' => {
                140
            }
            // Hiragana, katakana (including small and halfwidth forms), and CJK punctuation.
            '\u{3000}'..='\u{30ff}'
            | '\u{31f0}'..='\u{31ff}'
            | '\u{ff01}'..='\u{ff9f}'
            | '\u{1aff0}'..='\u{1b16f}' => TOKEN_UNITS,
            // Hangul syllables and jamo, including compatibility and halfwidth forms.
            '\u{1100}'..='\u{11ff}'
            | '\u{3130}'..='\u{318f}'
            | '\u{a960}'..='\u{a97f}'
            | '\u{ac00}'..='\u{d7ff}'
            | '\u{ffa0}'..='\u{ffdc}' => 84,
            // Emoji symbols can span multiple tokens. Keep a separate budget for joiners and
            // presentation selectors since an emoji sequence can be split by the tokenizer.
            '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}' => 140,
            '\u{200d}' | '\u{fe0e}'..='\u{fe0f}' => TOKEN_UNITS,
            _ => HALF_TOKEN_UNITS * character.len_utf8() as u64,
        })
        .sum()
}

fn user_block_token_units(blocks: &[UserContentBlock]) -> u64 {
    blocks
        .iter()
        .map(|block| match block {
            UserContentBlock::Text(text) => text_token_units(&text.text),
            UserContentBlock::Image(_) => ESTIMATED_IMAGE_CHARS as u64 * ASCII_TEXT_UNITS,
        })
        .sum()
}

/// 按 Unicode 码位加权估算文本的 token 数，结果向上取整。空串得到 0。
pub fn estimate_text_tokens(text: &str) -> u64 {
    text_token_units(text).div_ceil(TOKEN_UNITS)
}

/// 估算文本及图片内容，求和后统一取整，避免短文本块反复取整而抬高总量。
pub fn estimate_text_and_image_content_tokens(content: &UserContent) -> u64 {
    match content {
        UserContent::Text(text) => estimate_text_tokens(text),
        UserContent::Blocks(blocks) => user_block_token_units(blocks).div_ceil(TOKEN_UNITS),
    }
}

/// `estimateToolsTokens(tools)`。
///
/// 空数组与 `null` 为 0；其它值按其 JSON 文本估算。参数是 [`serde_json::Value`] 是因为
/// `tools_added`（`Vec<Tool>`）与 `tools_removed`（`Vec<ToolReference>`）的静态类型不同，
/// 调用点统一转成 `Value`（见 `estimate_system_tools`）。
fn estimate_tools_tokens(tools: &serde_json::Value) -> u64 {
    match tools {
        serde_json::Value::Array(items) if items.is_empty() => 0,
        serde_json::Value::Null => 0,
        other => estimate_text_tokens(&stringify(other)),
    }
}

/// `system` 消息的 `toolsAdded` / `toolsRemoved` 序列化成 JSON 后的 token 数。
///
/// 两次 `serde_json::to_value` 失败时 `unwrap_or_default()` 得到 `Value::Null`，该项按 0
/// 计——误差方向是**低估**。正常工具定义是可序列化的，失败只在字段含不可序列化值时发生。
fn estimate_system_tools(message: &SystemMessage) -> u64 {
    let mut total = 0;
    if let Some(tools) = &message.tools_added {
        total += estimate_tools_tokens(&serde_json::to_value(tools).unwrap_or_default());
    }
    if let Some(tools) = &message.tools_removed {
        total += estimate_tools_tokens(&serde_json::to_value(tools).unwrap_or_default());
    }
    total
}

/// `estimateMessageTokens(message)`。
///
/// 按消息角色分派：
///
/// - `system`：`estimateTextTokens(getSystemMessageText(m))` 加上 `toolsAdded`/`toolsRemoved`
///   的 JSON 估算；system prompt 的 sections 已由 `get_system_message_text` 拼接在内。
/// - `user` / `toolResult`：加总文本及图片的估算权重后向上取整。
/// - `assistant`：加总 text、thinking、toolCall 名称及其参数 JSON 的估算权重后向上取整。
///
/// `assistant.usage` 不参与本函数：usage 的处理在
/// [`estimate_context_tokens_for_messages`] 里，避免同一份用量被重复计入。
pub fn estimate_message_tokens(message: &Message) -> u64 {
    match message {
        Message::System(system) => {
            estimate_text_tokens(&get_system_message_text(system)) + estimate_system_tools(system)
        }
        Message::User(user) => estimate_text_and_image_content_tokens(&user.content),
        Message::ToolResult(result) => {
            user_block_token_units(&result.content).div_ceil(TOKEN_UNITS)
        }
        Message::Assistant(assistant) => {
            let units: u64 = assistant
                .content
                .iter()
                .map(|block| match block {
                    AssistantContentBlock::Text(text) => text_token_units(&text.text),
                    AssistantContentBlock::Thinking(thinking) => {
                        text_token_units(&thinking.thinking)
                    }
                    AssistantContentBlock::ToolCall(call) => {
                        let arguments =
                            serde_json::Value::Object(call.arguments.clone().into_iter().collect());
                        text_token_units(&call.name) + text_token_units(&stringify(&arguments))
                    }
                    AssistantContentBlock::ServerToolUse(call) => {
                        let input =
                            serde_json::Value::Object(call.input.clone().into_iter().collect());
                        text_token_units(&call.name) + text_token_units(&stringify(&input))
                    }
                    AssistantContentBlock::WebSearchToolResult(result) => {
                        text_token_units(&stringify(&result.content))
                    }
                    AssistantContentBlock::WebSearchCall(call) => {
                        let action = call.action.clone().unwrap_or(serde_json::Value::Null);
                        text_token_units(&action.to_string())
                    }
                    AssistantContentBlock::Citation(citation) => {
                        text_token_units(&citation.url)
                            + citation.title.as_deref().map(text_token_units).unwrap_or(0)
                            + citation
                                .cited_text
                                .as_deref()
                                .map(text_token_units)
                                .unwrap_or(0)
                    }
                })
                .sum();
            units.div_ceil(TOKEN_UNITS)
        }
    }
}

/// `getLastAssistantUsageInfo(messages)`。
///
/// 找出「能描述当前前缀」的最后一条 assistant usage，返回 `(usage, index)`。
///
/// # 算法
///
/// 维护 `latest_prefix_timestamp`：到目前为止所有消息 timestamp 的最大值（每轮末尾更新，
/// 因此比较当前消息时它只含**之前**的消息）。对每条 assistant：
///
/// 1. `timestamp >= latest_prefix_timestamp` 才算「没有被更新的前缀消息插到它后面」。
///    压缩摘要插入到旧响应之后时，摘要的 timestamp 更大，旧 usage 因此被排除
///    （测试 `ignores_stale_assistant_usage_after_a_newer_message_is_inserted_before_it`）。
/// 2. `stop_reason` 不能是 [`crate::types::StopReason::Aborted`] 或
///    [`crate::types::StopReason::Error`]：失败调用的 usage 不能代表前缀。
/// 3. [`calculate_context_tokens`] 必须 > 0：空用量的响应等于没测到。
///
/// 满足条件的候选会**覆盖**前一个（不 break），所以最终取最后一条可用 assistant。
/// `>=` 允许相同 timestamp 的消息（并列时取后者）。
fn get_last_assistant_usage_info(messages: &[Message]) -> Option<(&Usage, usize)> {
    let mut latest_prefix_timestamp = f64::NEG_INFINITY;
    let mut usage_info: Option<(&Usage, usize)> = None;
    for (index, message) in messages.iter().enumerate() {
        if let Message::Assistant(assistant) = message {
            // 该响应之后插入了更新的「前缀」消息（例如压缩摘要）时，它的 usage 不能描述当前前缀。
            let usage_applies_to_prefix = assistant.timestamp as f64 >= latest_prefix_timestamp;
            if usage_applies_to_prefix
                && assistant.stop_reason != crate::types::StopReason::Aborted
                && assistant.stop_reason != crate::types::StopReason::Error
                && calculate_context_tokens(&assistant.usage) > 0
            {
                usage_info = Some((&assistant.usage, index));
            }
        }
        latest_prefix_timestamp = latest_prefix_timestamp.max(message_timestamp(message) as f64);
    }
    usage_info
}

/// 这条消息在下一次请求里占多少。失败的回答不会发出去，记 0。
fn request_message_tokens(message: &Message) -> u64 {
    match message {
        Message::Assistant(assistant)
            if crate::api::transform_messages::is_left_out_of_requests(assistant) =>
        {
            0
        }
        _ => estimate_message_tokens(message),
    }
}

/// 消息的 `timestamp` 字段（所有变体都有）。
///
/// 单位是 Unix 毫秒；仅用于比较消息先后（见 `get_last_assistant_usage_info`），不做时区换算。
fn message_timestamp(message: &Message) -> i64 {
    match message {
        Message::System(message) => message.timestamp,
        Message::User(message) => message.timestamp,
        Message::Assistant(message) => message.timestamp,
        Message::ToolResult(message) => message.timestamp,
    }
}

/// `estimateContextTokens(context)`。
///
/// 只读取归一化上下文的消息列表（system prompt 与 tools 此时已在首条 system 消息里），
/// 不统计顶层 `system_prompt`/`tools` 字段——对 [`TranscriptContext`] 而言它们应为 `None`。
pub fn estimate_context_tokens(context: &TranscriptContext) -> ContextUsageEstimate {
    estimate_context_tokens_for_messages(&context.as_context().messages)
}

/// `estimateContextTokens(messages)` 的按消息切片版本（TS 的联合入参的另一半）。
///
/// # 计算
///
/// - 找到可用的 assistant usage 时：`usage_tokens = calculate_context_tokens(usage)`，
///   `trailing_tokens = 其后所有消息的 estimate_message_tokens 之和`，
///   `tokens = usage_tokens + trailing_tokens`，`last_usage_index = Some(index)`。
///   「其后」严格从 `index + 1` 开始，usage 所在消息本身不再按字符估算。
/// - 找不到时：全量逐条累加，`usage_tokens = 0`、`trailing_tokens = tokens`、
///   `last_usage_index = None`。
///
/// `last_usage_index` 是相对本切片的下标；同一份消息用不同切片调用会得到不同下标。
pub fn estimate_context_tokens_for_messages(messages: &[Message]) -> ContextUsageEstimate {
    if let Some((usage, index)) = get_last_assistant_usage_info(messages) {
        // usage 已覆盖该 assistant 消息及其之前的前缀，只需补算其后的增量。
        let usage_tokens = calculate_context_tokens(usage);
        let mut trailing_tokens = 0;
        for message in &messages[index + 1..] {
            trailing_tokens += request_message_tokens(message);
        }
        return ContextUsageEstimate {
            tokens: usage_tokens + trailing_tokens,
            usage_tokens,
            trailing_tokens,
            last_usage_index: Some(index),
        };
    }
    // 没有可用 usage：全量估算，tokens 同时作为 trailing_tokens 返回。
    let mut tokens = 0;
    for message in messages {
        tokens += request_message_tokens(message);
    }
    ContextUsageEstimate {
        tokens,
        usage_tokens: 0,
        trailing_tokens: tokens,
        last_usage_index: None,
    }
}

/// `estimateContextTokens(context)`：`Context`（未归一化）版本。
///
/// 只使用 `context.messages`，**忽略**顶层 `system_prompt` 与 `tools`。对未归一化的输入这
/// 会低估上下文（system prompt 与工具定义都没计），因此只应在确认已归一化、或明确接受低估
/// 的内部路径使用；常规路径请用 [`estimate_context_tokens`]。
pub fn estimate_context_tokens_for_context(context: &Context) -> ContextUsageEstimate {
    estimate_context_tokens_for_messages(&context.messages)
}

/// 供其他模块复用的 `TextBlock` 适配（`text.rs` 已有的联合视图）。
///
/// 只估算 [`TextBlock::Text`](crate::utils::text::TextBlock) 的文本，忽略 `Other`
/// （image/thinking/toolCall）。
pub fn estimate_text_blocks(blocks: &[TextBlock<'_>]) -> u64 {
    let units: u64 = blocks
        .iter()
        .map(|block| match block {
            TextBlock::Text(text) => text_token_units(text),
            TextBlock::Other => 0,
        })
        .sum();
    units.div_ceil(TOKEN_UNITS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        AssistantMessage, ImageContent, StopReason, TextContent, ThinkingContent, ToolCall,
    };

    #[test]
    fn estimates_english_and_mixed_chinese_text() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("OpenAI tokenizer test"), 6);
        assert_eq!(estimate_text_tokens("调用 API，然后检查结果。"), 16);
    }

    #[test]
    fn weights_kana_hangul_supplementary_han_and_emoji() {
        assert_eq!(estimate_text_tokens("普通中文"), 7);
        assert_eq!(estimate_text_tokens("かなカナ"), 4);
        assert_eq!(estimate_text_tokens("한글"), 3);
        assert_eq!(estimate_text_tokens("𠀀𠀁"), 4);
        assert_eq!(estimate_text_tokens("😀🧑‍💻"), 7);
    }

    #[test]
    fn estimates_punctuation_heavy_code_and_assistant_tool_arguments() {
        let code = r#"{"x":[1,2],"ok":true}"#;
        assert!(estimate_text_tokens(code) > estimate_text_tokens(&"a".repeat(code.len())));

        let assistant = Message::Assistant(AssistantMessage {
            content: vec![
                AssistantContentBlock::Text(TextContent {
                    text: "中".into(),
                    ..Default::default()
                }),
                AssistantContentBlock::Thinking(ThinkingContent {
                    thinking: "文".into(),
                    ..Default::default()
                }),
                AssistantContentBlock::ToolCall(ToolCall {
                    name: "find".into(),
                    arguments: [("q".into(), serde_json::Value::String("路径".into()))].into(),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        });
        assert_eq!(estimate_message_tokens(&assistant), 12);
    }

    #[test]
    fn rounds_text_blocks_together_and_keeps_the_image_budget() {
        let text = [
            TextBlock::Text("a"),
            TextBlock::Other,
            TextBlock::Text("中文"),
        ];
        assert_eq!(estimate_text_blocks(&text), estimate_text_tokens("a中文"));

        let content = UserContent::Blocks(vec![
            UserContentBlock::Text(TextContent {
                text: "中".into(),
                ..Default::default()
            }),
            UserContentBlock::Image(ImageContent::default()),
            UserContentBlock::Text(TextContent {
                text: "a".into(),
                ..Default::default()
            }),
        ]);
        assert_eq!(estimate_text_and_image_content_tokens(&content), 1374);
    }

    #[test]
    fn a_failed_reply_that_is_never_resent_takes_no_room() {
        let reply = |stop_reason, raw: Option<&str>, call: bool| {
            let mut content = vec![AssistantContentBlock::Text(TextContent {
                text: "重复的内容".repeat(500),
                ..Default::default()
            })];
            if call {
                content.push(AssistantContentBlock::ToolCall(ToolCall::default()));
            }
            Message::Assistant(AssistantMessage {
                content,
                stop_reason,
                raw_stop_reason: raw.map(str::to_owned),
                ..Default::default()
            })
        };
        let tokens = |message: Message| estimate_context_tokens_for_messages(&[message]).tokens;
        assert_eq!(
            tokens(reply(StopReason::Error, Some("loopDetected"), false)),
            0
        );
        assert_eq!(tokens(reply(StopReason::Error, None, false)), 0);
        // 带工具调用的硬停会原样重放，已停止的回答会留下可见文字，都要算。
        assert!(tokens(reply(StopReason::Error, Some("loopDetected"), true)) > 2000);
        assert!(tokens(reply(StopReason::Aborted, None, false)) > 2000);
    }
}
