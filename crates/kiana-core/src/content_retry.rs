//! 空回答、纯思考与文字工具调用的识别和文案（#415）。
//!
//! 模型有时以正常结束（`StopReason::Stop`）返回一条没有正文的回答：内容为空、只有思考块，
//! 或把工具调用直接写成了 `<tool_call>…</tool_call>` 之类的文字。这类回答不应该被当成
//! “做完了”。本模块只做**纯识别**和**文案**，不解析参数、不执行任何内容，供会话层
//! （重试与最终失败）、非交互打印（`-p` / JSON）和终端界面共用。
//!
//! 识别口径刻意保守：只有整段正文去掉空白后**只由**顶层的常见工具调用标记块组成才算
//! 文字工具调用；正文里夹带示例、代码围栏或前后有说明文字都不算。

use kiana_ai::{AssistantContentBlock, AssistantMessage, StopReason};

/// 内容重试的独立计数上限（不沿用错误重试的 `max_retries` 默认值 3）。
pub const MAX_CONTENT_RETRY_ATTEMPTS: u64 = 2;

/// 空回答重试与最终失败里使用的原因文案。
pub const REASON_EMPTY: &str = "模型没有给出回答";
/// 只有思考块、没有正文时的原因文案。
pub const REASON_THINKING_ONLY: &str = "模型只思考没有回答";
/// 把工具调用写成文字时的原因文案。
pub const REASON_TEXT_TOOL_CALL: &str = "模型把工具调用写成了文字";

/// 写入遥测 `RetryEvent.reason` 的稳定机器码。
pub const REASON_CODE_EMPTY: &str = "empty_response";
/// 写入遥测 `RetryEvent.reason` 的稳定机器码。
pub const REASON_CODE_THINKING_ONLY: &str = "thinking_only";
/// 写入遥测 `RetryEvent.reason` 的稳定机器码。
pub const REASON_CODE_TEXT_TOOL_CALL: &str = "text_tool_call";

/// 模型以正常结束给出“没有回答”的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyReplyKind {
    /// 没有工具调用，正文去掉空白后为空。
    Empty,
    /// 没有工具调用，正文为空但有思考块。
    ThinkingOnly,
    /// 正文整段只有顶层工具调用文字标记。
    TextToolCall,
}

impl EmptyReplyKind {
    /// 展示给用户的原因（写入 `AutoRetryStart.error_message`）。
    pub fn reason(self) -> &'static str {
        match self {
            EmptyReplyKind::Empty => REASON_EMPTY,
            EmptyReplyKind::ThinkingOnly => REASON_THINKING_ONLY,
            EmptyReplyKind::TextToolCall => REASON_TEXT_TOOL_CALL,
        }
    }

    /// 写入遥测 `RetryEvent.reason` 的稳定机器码。
    pub fn reason_code(self) -> &'static str {
        match self {
            EmptyReplyKind::Empty => REASON_CODE_EMPTY,
            EmptyReplyKind::ThinkingOnly => REASON_CODE_THINKING_ONLY,
            EmptyReplyKind::TextToolCall => REASON_CODE_TEXT_TOOL_CALL,
        }
    }
}

/// 判断一条 assistant 消息是否属于“没有回答”。只认 `StopReason::Stop`；带任何
/// `ToolCall` 块的消息是正常工具调用，不算。
pub fn classify_empty_reply(message: &AssistantMessage) -> Option<EmptyReplyKind> {
    if message.stop_reason != StopReason::Stop {
        return None;
    }
    let mut text = String::new();
    let mut has_thinking = false;
    for block in &message.content {
        match block {
            AssistantContentBlock::ToolCall(_) => return None,
            AssistantContentBlock::Thinking(_) => has_thinking = true,
            AssistantContentBlock::Text(content) => text.push_str(&content.text),
            // 服务端搜索与引用块不构成正文；没有正文时仍按空回复判定。
            _ => {}
        }
    }
    classify_text(&text, has_thinking)
}

/// 与 [`classify_empty_reply`] 同口径，输入是序列化后的 `MessageEnd.message` JSON
/// （camelCase 字段），供终端界面和打印层在不构造类型的情况下判断。
pub fn classify_empty_reply_json(message: &serde_json::Value) -> Option<EmptyReplyKind> {
    if message
        .get("stopReason")
        .and_then(serde_json::Value::as_str)
        != Some("stop")
    {
        return None;
    }
    let content = message.get("content")?.as_array()?;
    let mut text = String::new();
    let mut has_thinking = false;
    for block in content {
        match block.get("type").and_then(serde_json::Value::as_str)? {
            "toolCall" => return None,
            "thinking" => has_thinking = true,
            "text" => {
                if let Some(value) = block.get("text").and_then(serde_json::Value::as_str) {
                    text.push_str(value);
                }
            }
            _ => return None,
        }
    }
    classify_text(&text, has_thinking)
}

fn classify_text(text: &str, has_thinking: bool) -> Option<EmptyReplyKind> {
    let trimmed = kiana_json::js_trim(text);
    if trimmed.is_empty() {
        return Some(if has_thinking {
            EmptyReplyKind::ThinkingOnly
        } else {
            EmptyReplyKind::Empty
        });
    }
    is_text_tool_call(trimmed).then_some(EmptyReplyKind::TextToolCall)
}

/// 整段文本是否只由顶层的常见工具调用文字标记组成。只做结构识别，不解析内容，
/// 也绝不执行任何东西。
///
/// 支持的顶层标记块：
/// - `<tool_call>…</tool_call>`
/// - `<tool_calls>…</tool_calls>`
/// - `<function=名字>…</function>` 与自闭合的 `<function=名字/>`
///
/// 块之间只允许空白；有前后说明文字、代码围栏或无法识别的残片都返回 `false`。
pub fn is_text_tool_call(text: &str) -> bool {
    let mut rest = kiana_json::js_trim(text);
    if rest.is_empty() {
        return false;
    }
    let mut blocks = 0usize;
    while !rest.is_empty() {
        let Some(after) = strip_tool_block(rest) else {
            return false;
        };
        blocks += 1;
        rest = kiana_json::js_trim(after);
    }
    blocks > 0
}

fn strip_tool_block(rest: &str) -> Option<&str> {
    if let Some(after) = rest.strip_prefix("<tool_call>") {
        return after
            .find("</tool_call>")
            .map(|end| &after[end + "</tool_call>".len()..]);
    }
    if let Some(after) = rest.strip_prefix("<tool_calls>") {
        return after
            .find("</tool_calls>")
            .map(|end| &after[end + "</tool_calls>".len()..]);
    }
    let after = rest.strip_prefix("<function=")?;
    let gt = after.find('>')?;
    let raw_name = &after[..gt];
    let (name, self_closing) = match raw_name.strip_suffix('/') {
        Some(name) => (name, true),
        None => (raw_name, false),
    };
    if name.is_empty()
        || name
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '<' || ch == '>')
    {
        return None;
    }
    let after_open = &after[gt + 1..];
    if self_closing {
        return Some(after_open);
    }
    after_open
        .find("</function>")
        .map(|end| &after_open[end + "</function>".len()..])
}

/// 空回答重试时附在请求副本里的一句短提醒（一次性用户消息，不落历史、不改系统提示词）。
pub fn retry_reminder(kind: EmptyReplyKind) -> &'static str {
    match kind {
        EmptyReplyKind::Empty => "上一轮回答是空的，请直接给出正文回答。",
        EmptyReplyKind::ThinkingOnly => "上一轮只输出了思考、没有正文回答，请直接给出正文回答。",
        EmptyReplyKind::TextToolCall => {
            "上一轮把工具调用写成了文字，没有真正调用工具。需要调用工具时请使用工具调用格式；否则请直接给出正文回答。"
        }
    }
}

/// 重试耗尽或最终没有回答时展示的中文说明，包含“模型没有给出回答”、重试和换模型指引。
/// `attempts` 是已经自动重试的次数；`0` 表示没有进行过内容重试（例如重试被关闭）。
pub fn no_answer_failure_message(attempts: u64) -> String {
    if attempts > 0 {
        format!("{REASON_EMPTY}。已自动重试 {attempts} 次，请重试或输入 /model 换一个模型。")
    } else {
        format!("{REASON_EMPTY}。请重试或输入 /model 换一个模型。")
    }
}

/// 一段失败说明是否是无回答终态（`AutoRetryEnd.final_error` / `turn.error` 里带的文案）。
pub fn is_no_answer_failure(message: &str) -> bool {
    message.contains(REASON_EMPTY)
}
