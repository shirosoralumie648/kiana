//! 单条消息和 tool result 的 token 估算。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, JsonValue, Message, SystemContent, SystemMessage, ToolResultMessage,
    UserContent, UserContentBlock,
};
use kiana_ai::utils::error_body::safe_json_stringify;

use crate::compaction::utils::json_object_to_value;

/// JS `Number(value)`：JSON 值 → `f64`（不可转换时为 `NaN`）。
///
/// `calculateContextTokens` 与 `estimateTokens` 都依赖 JS 的隐式数字转换：`null` → 0、
/// 布尔 → 0/1、字符串按 `StringNumericLiteral`、数组 → `Array.prototype.toString` 后再解析、
/// 对象 → `NaN`。与 `kiana-ai` 内部对同类字段使用的 `js_to_number` 保持一致。
pub(super) fn js_number_value(value: &JsonValue) -> f64 {
    match value {
        JsonValue::Null => 0.0,
        JsonValue::Bool(flag) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        JsonValue::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        JsonValue::String(text) => kiana_json::parse_js_number(text),
        JsonValue::Array(_) => {
            kiana_json::parse_js_number(&crate::compaction::utils::js_value_to_string(value))
        }
        JsonValue::Object(_) => f64::NAN,
    }
}

/// 一个图片块估算的字符数。
///
/// TS: `compaction.ts#ESTIMATED_IMAGE_CHARS`
const ESTIMATED_IMAGE_CHARS: u64 = 4800;

/// Plain text cost shared by tool admission and history compaction.
pub fn estimate_plain_text_tokens(text: &str) -> u64 {
    text_units(text).div_ceil(4)
}

/// Quarter-token units keep round-off at the message boundary. Keep the
/// legacy ASCII estimate, but use a typical CJK cost for retention
/// instead of the deliberately conservative transport safety margin.
pub(super) fn text_units(text: &str) -> u64 {
    if text.is_ascii() {
        return text.len() as u64;
    }
    text.chars()
        .map(|c| match c {
            '\u{1100}'..='\u{11ff}'
            | '\u{2e80}'..='\u{9fff}'
            | '\u{a960}'..='\u{a97f}'
            | '\u{ac00}'..='\u{d7ff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff01}'..='\u{ffdc}'
            | '\u{1aff0}'..='\u{1b16f}'
            | '\u{20000}'..='\u{33fff}' => 4,
            _ => c.len_utf16() as u64,
        })
        .sum()
}

/// JS 真值判断。
pub(super) fn js_truthy(value: &JsonValue) -> bool {
    match value {
        JsonValue::Null => false,
        JsonValue::Bool(value) => *value,
        JsonValue::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        JsonValue::String(text) => !text.is_empty(),
        JsonValue::Array(_) | JsonValue::Object(_) => true,
    }
}

/// 序列化后的四分之一 token 单位。
fn json_stringify_len(value: &JsonValue) -> u64 {
    text_units(&safe_json_stringify(value))
}

/// typed user 内容块的字符数（文本按字符加权、图片固定 4800）。
fn user_blocks_chars(blocks: &[UserContentBlock]) -> u64 {
    blocks
        .iter()
        .map(|block| match block {
            UserContentBlock::Text(text) => text_units(&text.text),
            UserContentBlock::Image(_) => ESTIMATED_IMAGE_CHARS,
        })
        .fold(0, u64::saturating_add)
}

/// typed `string | (Text|Image)[]` 内容的字符数。
fn user_content_chars(content: &UserContent) -> u64 {
    match content {
        UserContent::Text(text) => text_units(text),
        UserContent::Blocks(blocks) => user_blocks_chars(blocks),
    }
}

/// `Math.ceil(chars / 4)`（JS 数值版，保留 `NaN`）。
fn ceil_div4_f64(chars: f64) -> f64 {
    (chars / 4.0).ceil()
}

/// JS `value.length` 按 `ToNumber` 转换后的数值（`estimateTokens` 的 `chars = x.length`）。
///
/// 返回 `NaN` 表示 JS 会在 `null`/`undefined` 上读 `.length` 抛 `TypeError`，或属性值
/// 不可转数字（数字/布尔字面量没有 `length`，普通对象没有 `length` 键）。Rust 侧不复制
/// 崩溃，用 `NaN` 近似；预算比较在 TS 抛错前是 false，与此一致。
fn js_length_number(value: Option<&JsonValue>) -> f64 {
    match value {
        None | Some(JsonValue::Null) => f64::NAN,
        Some(JsonValue::String(text)) => text_units(text) as f64,
        Some(JsonValue::Array(items)) => items.len() as f64,
        Some(JsonValue::Object(object)) => match object.get("length") {
            Some(length) => js_number_value(length),
            None => f64::NAN,
        },
        Some(JsonValue::Number(_)) | Some(JsonValue::Bool(_)) => f64::NAN,
    }
}

/// JS `estimateTextAndImageContentChars(content)` 的数值版本（保留 `NaN`）。
///
/// - 字符串 → UTF-16 长度；
/// - 数组 → 每个块：`block.type === "text" && block.text` 时加 `block.text.length`，
///   `block.type === "image"` 时加 [`ESTIMATED_IMAGE_CHARS`]；
/// - 其余（缺省 / `null` / 数字 / 普通对象）→ `for...of` 抛 `TypeError`，这里用 `NaN` 近似。
pub(crate) fn json_content_chars_f64(content: Option<&JsonValue>) -> f64 {
    match content {
        Some(JsonValue::String(text)) => text_units(text) as f64,
        Some(JsonValue::Array(blocks)) => {
            let mut chars = 0.0;
            for block in blocks {
                match block {
                    JsonValue::Object(object) => {
                        let kind = object
                            .get("type")
                            .and_then(JsonValue::as_str)
                            .unwrap_or_default();
                        if kind == "text" {
                            if let Some(text) = object.get("text")
                                && js_truthy(text)
                            {
                                chars += js_length_number(Some(text));
                            }
                        } else if kind == "image" {
                            chars += ESTIMATED_IMAGE_CHARS as f64;
                        }
                    }
                    // 数字/字符串/布尔块：`.type` 是 `undefined`，不计数。
                    JsonValue::Null => return f64::NAN, // `block.type` 抛 TypeError
                    _ => {}
                }
            }
            chars
        }
        _ => f64::NAN,
    }
}

/// `system.sections` 的字符数（`if (system.sections) for (Object.values(...)) if (section) chars += section.length`）。
fn add_sections_chars(chars: &mut f64, sections: Option<&JsonValue>) {
    match sections {
        Some(JsonValue::Object(sections)) => {
            for section in sections.values() {
                add_section_chars(chars, section);
            }
        }
        Some(JsonValue::Array(items)) => {
            for section in items {
                add_section_chars(chars, section);
            }
        }
        // `Object.values(string)` 得到每个 UTF-16 code unit 的单字符元素。
        Some(JsonValue::String(text)) => *chars += text_units(text) as f64,
        // 真值数字/布尔：`Object.values` 为空；`null`/缺省被真值判断跳过。
        _ => {}
    }
}

/// `if (section) chars += section.length`（JS 数值版）。
fn add_section_chars(chars: &mut f64, section: &JsonValue) {
    if js_truthy(section) {
        *chars += js_length_number(Some(section));
    }
}

/// typed `string | TextContent[]` 的字符数。
fn system_content_chars(content: &SystemContent) -> u64 {
    match content {
        SystemContent::Text(text) => text_units(text),
        SystemContent::Blocks(blocks) => blocks
            .iter()
            .map(|block| text_units(&block.text))
            .fold(0, u64::saturating_add),
    }
}

/// system 消息的字符数（内容 + sections 的真值项 + `JSON.stringify(toolsAdded)`）。
///
/// 已知边界：typed [`kiana_ai::types::Tool`] 在反序列化时丢弃未声明的键，因此这里的
/// `JSON.stringify` 只包含 `name` / `description` / `parameters` / `constrainedSampling`；
/// TS 的 `system.toolsAdded` 是运行期原始对象，会保留额外键。修复需要 kiana-ai 在 `Tool`
/// 上保留未知键（本 crate 无法从 typed 消息恢复，见 spec §2.20.8）。
fn system_message_chars(system: &SystemMessage) -> u64 {
    let mut chars = system_content_chars(&system.content);
    if let Some(sections) = &system.sections {
        for section in sections.values().flatten() {
            chars = chars.saturating_add(text_units(section));
        }
    }
    if let Some(tools) = &system.tools_added {
        let value = serde_json::to_value(tools).unwrap_or(JsonValue::Null);
        chars = chars.saturating_add(json_stringify_len(&value));
    }
    chars
}

/// 估算一条消息的 token 数（chars / 4 上取整）。
///
/// 计入的字符按角色不同：system 计正文 + sections + `toolsAdded` 的 JSON 文本；user /
/// toolResult 计文本块（图片块固定 `ESTIMATED_IMAGE_CHARS`）；assistant 计文本、thinking
/// 与 toolCall 的 `name` + `arguments` JSON 文本；bashExecution 计 `command` + `output`；
/// 摘要消息只计 `summary`。这是压缩阈值的启发式，不是 provider 的真实 tokenizer。
///
/// TS 的估算在畸形消息上可能得到 `NaN`（例如 `branch_summary` 的 `summary` 是数字：
/// `(123).length` 是 `undefined`）。`estimate_tokens_f64` 保留这些 `NaN`；公开的
/// `u64` 接口无法表示 `NaN`，按 0 处理（见其文档）。
///
/// TS: `compaction.ts#estimateTokens`
pub fn estimate_tokens(message: &AgentMessage) -> u64 {
    let tokens = estimate_tokens_f64(message);
    // 表示能力边界：`ContextUsageEstimate` / `CompactionPreparation` 的 token 计数是
    // 整数，无法承载 `Math.ceil(NaN / 4)` 的 NaN；畸形消息按 0 计。
    if tokens.is_finite() && tokens >= 0.0 {
        tokens as u64
    } else {
        0
    }
}

/// 单个 tool result 的 token 估算（不构造 `AgentMessage` 副本）。
///
/// pruning / 聚合预算在热路径上遍历整段历史；用 [`estimate_tokens`] 需要先 clone
/// 每条 `ToolResultMessage`，而它的计算公式只依赖 content 块。结果与
/// `estimate_tokens(&AgentMessage::Standard(Message::ToolResult(result.clone())))`
/// 逐位相同。
pub fn estimate_tool_result_tokens(result: &ToolResultMessage) -> u64 {
    let tokens = ceil_div4_f64(user_blocks_chars(&result.content) as f64);
    if tokens.is_finite() && tokens >= 0.0 {
        tokens as u64
    } else {
        0
    }
}

/// 助手标准内容块的字符数（四分之一 token 单位），供 [`estimate_tokens_f64`] 复用。
fn assistant_blocks_chars(content: &[AssistantContentBlock]) -> u64 {
    let mut chars = 0u64;
    for block in content {
        match block {
            AssistantContentBlock::Text(text) => {
                chars = chars.saturating_add(text_units(&text.text));
            }
            AssistantContentBlock::Thinking(thinking) => {
                chars = chars.saturating_add(text_units(&thinking.thinking));
            }
            AssistantContentBlock::ToolCall(call) => {
                chars = chars.saturating_add(text_units(&call.name));
                chars = chars
                    .saturating_add(json_stringify_len(&json_object_to_value(&call.arguments)));
            }
            AssistantContentBlock::ServerToolUse(call) => {
                chars = chars.saturating_add(text_units(&call.name));
                chars =
                    chars.saturating_add(json_stringify_len(&json_object_to_value(&call.input)));
            }
            AssistantContentBlock::WebSearchToolResult(result) => {
                chars = chars.saturating_add(json_stringify_len(&result.content));
            }
            AssistantContentBlock::WebSearchCall(call) => {
                if let Some(action) = &call.action {
                    chars = chars.saturating_add(json_stringify_len(action));
                }
            }
            AssistantContentBlock::Citation(citation) => {
                chars = chars.saturating_add(text_units(&citation.url));
                if let Some(title) = &citation.title {
                    chars = chars.saturating_add(text_units(title));
                }
                if let Some(cited) = &citation.cited_text {
                    chars = chars.saturating_add(text_units(cited));
                }
            }
        }
    }
    chars
}

/// [`estimate_tokens`] 的 JS 数值版本：保留 TS 在畸形消息上产生的 `NaN`。
///
/// `prepareBranchEntries` 的预算比较 `totalTokens + tokens > tokenBudget` 在 TS 里遇到
/// NaN 恒为 false（预算失效、更老的条目全部保留）；分支准备使用本函数复现该行为。
///
/// 能力边界：TS 在 `summary` / `command` 等字段缺失时读 `.length` 会抛 `TypeError`；
/// Rust 不复制崩溃，用 `NaN` 近似。
///
/// TS: `compaction.ts#estimateTokens`
pub(crate) fn estimate_tokens_f64(message: &AgentMessage) -> f64 {
    match message.role() {
        "system" => match message {
            AgentMessage::Standard(Message::System(system)) => {
                ceil_div4_f64(system_message_chars(system) as f64)
            }
            AgentMessage::Custom(object) => {
                let mut chars = json_content_chars_f64(object.get("content"));
                add_sections_chars(&mut chars, object.get("sections"));
                if let Some(tools_added) = object.get("toolsAdded")
                    && js_truthy(tools_added)
                {
                    chars += json_stringify_len(tools_added) as f64;
                }
                ceil_div4_f64(chars)
            }
            _ => 0.0,
        },
        "user" => match message {
            AgentMessage::Standard(Message::User(user)) => {
                ceil_div4_f64(user_content_chars(&user.content) as f64)
            }
            AgentMessage::Custom(object) => {
                ceil_div4_f64(json_content_chars_f64(object.get("content")))
            }
            _ => 0.0,
        },
        "assistant" => match message {
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                ceil_div4_f64(assistant_blocks_chars(&assistant.content) as f64)
            }
            AgentMessage::Custom(object) => {
                // `for (const block of assistant.content)`：数组逐块统计；JS 字符串可迭代，
                // 每个字符没有 `.type`，贡献 0 字符；其余（缺失/null/数字/对象）抛 TypeError。
                let blocks = match object.get("content") {
                    Some(JsonValue::Array(blocks)) => blocks,
                    Some(JsonValue::String(_)) => return 0.0,
                    _ => return f64::NAN,
                };
                let mut chars = 0.0;
                for block in blocks {
                    let JsonValue::Object(block) = block else {
                        // `block.type` 在 null 上抛 TypeError；数字/字符串/布尔无 type。
                        if matches!(block, JsonValue::Null) {
                            return f64::NAN;
                        }
                        continue;
                    };
                    match block.get("type").and_then(JsonValue::as_str) {
                        Some("text") => chars += js_length_number(block.get("text")),
                        Some("thinking") => chars += js_length_number(block.get("thinking")),
                        Some("toolCall") => {
                            chars += js_length_number(block.get("name"));
                            match block.get("arguments") {
                                Some(arguments) => {
                                    chars += json_stringify_len(arguments) as f64;
                                }
                                // `JSON.stringify(undefined)` 是 `undefined`，`.length` 抛 TypeError。
                                None => return f64::NAN,
                            }
                        }
                        _ => {}
                    }
                }
                ceil_div4_f64(chars)
            }
            _ => 0.0,
        },
        "custom" | "toolResult" => match message {
            AgentMessage::Standard(Message::ToolResult(result)) => {
                ceil_div4_f64(user_blocks_chars(&result.content) as f64)
            }
            AgentMessage::Custom(object) => {
                ceil_div4_f64(json_content_chars_f64(object.get("content")))
            }
            _ => 0.0,
        },
        "bashExecution" => match message {
            AgentMessage::Custom(object) => {
                // `message.command.length + message.output.length`：缺失即抛 TypeError。
                ceil_div4_f64(
                    js_length_number(object.get("command"))
                        + js_length_number(object.get("output")),
                )
            }
            _ => 0.0,
        },
        "branchSummary" | "compactionSummary" => match message {
            AgentMessage::Custom(object) => {
                // `chars = message.summary.length`：非字符串数字的 `.length` 是 `undefined`。
                ceil_div4_f64(js_length_number(object.get("summary")))
            }
            _ => 0.0,
        },
        _ => 0.0,
    }
}
