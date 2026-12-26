//! 打断/停止后的历史修正：重放被打断回答的可见文本，并给停止的命令结果加固定说明。

use std::collections::HashSet;

use crate::types::{
    AssistantContentBlock, AssistantMessage, Message, TextContent, TextKind, ToolResultMessage,
    UserContentBlock,
};

// 固定说明内容不变，重复变换不重复追加，也不改动更早的历史。
const ABORTED_RESPONSE_NOTE: &str = "The user stopped this response here.";
const USER_STOPPED_COMMAND_NOTE: &str = "The command was stopped by the user.";
const TOOL_STOPPED_NOTE: &str = "The tool call was stopped by the user.";
const TIMED_OUT_COMMAND_NOTE: &str = "The command was stopped because it timed out.";
const NO_EXIT_CODE_COMMAND_NOTE: &str =
    "The command was stopped because the program exited without an exit code.";
const INTERRUPTED_TOOL_RESULT_TEXT: &str =
    "Tool call was not executed: the model response was interrupted.";

/// 判断工具结果是否是 `run_turns` 为被打断回答合成的“未执行”结果。
fn is_interrupted_tool_result(result: &ToolResultMessage) -> bool {
    result.is_error
        && matches!(
            result.content.as_slice(),
            [UserContentBlock::Text(text)]
                if text.text.as_str() == INTERRUPTED_TOOL_RESULT_TEXT
        )
}

/// 记下被丢弃回答（error/aborted）的工具调用 id，供后续跳过它们对应的结果。
pub(super) fn record_dropped_tool_calls(
    assistant: &AssistantMessage,
    dropped: &mut HashSet<String>,
) {
    for block in &assistant.content {
        if let AssistantContentBlock::ToolCall(call) = block {
            dropped.insert(call.id.clone());
        }
    }
}

/// 调用被丢弃的结果、或“未执行”结果都跳过，避免成为孤立的工具结果。
pub(super) fn should_skip_tool_result(
    result: &ToolResultMessage,
    dropped_tool_call_ids: &HashSet<String>,
) -> bool {
    dropped_tool_call_ids.contains(&result.tool_call_id) || is_interrupted_tool_result(result)
}

/// 重放被打断回答的可见文本：清空签名，丢弃未完成的思考块与工具调用，并附加固定说明。
pub(super) fn replay_aborted_assistant(assistant: &AssistantMessage) -> Option<AssistantMessage> {
    let mut content: Vec<AssistantContentBlock> = assistant
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text)
                if !kiana_json::js_string::js_trim(&text.text).is_empty() =>
            {
                Some(AssistantContentBlock::Text(TextContent {
                    text_signature: None,
                    ..text.clone()
                }))
            }
            _ => None,
        })
        .collect();
    let Some(AssistantContentBlock::Text(last)) = content.last() else {
        return None;
    };
    let note_block = format!("\n\n{ABORTED_RESPONSE_NOTE}");
    let needs_note = last.text.as_str() != note_block.as_str();
    if needs_note {
        content.push(AssistantContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: note_block,
            text_signature: None,
        }));
    }
    Some(AssistantMessage {
        content,
        ..assistant.clone()
    })
}

fn is_stop_note(text: &str) -> bool {
    text == USER_STOPPED_COMMAND_NOTE
        || text == TOOL_STOPPED_NOTE
        || text == TIMED_OUT_COMMAND_NOTE
        || text == NO_EXIT_CODE_COMMAND_NOTE
}

/// 命令被停止时，按 bash 结果文本区分用户停止、超时与程序未提供退出码。
fn command_stop_note(text: &str) -> Option<&'static str> {
    let mut paragraphs = text.rsplit("\n\n").map(str::trim);
    let mut last = paragraphs.next().unwrap_or_default();
    if last.starts_with("Unconfirmed:") {
        last = paragraphs.next().unwrap_or_default();
    }
    match last {
        "Command aborted" => Some(USER_STOPPED_COMMAND_NOTE),
        "Operation aborted" => Some(TOOL_STOPPED_NOTE),
        "Command terminated without an exit code" => Some(NO_EXIT_CODE_COMMAND_NOTE),
        _ if last.starts_with("Command timed out after ") && last.ends_with(" seconds") => {
            Some(TIMED_OUT_COMMAND_NOTE)
        }
        _ => None,
    }
}

/// 命令被停止时给工具结果追加固定说明；已经带说明的结果保持不变。
pub(super) fn annotate_tool_result(tool_result: &ToolResultMessage) -> Message {
    // 只有失败结果才可能是停止状态；成功命令的输出即使恰好以这些文字结尾也不加说明。
    if !tool_result.is_error {
        return Message::ToolResult(tool_result.clone());
    }
    let mut annotated = tool_result.clone();
    let last_text = annotated
        .content
        .iter()
        .rev()
        .find_map(|block| match block {
            UserContentBlock::Text(text) => Some(text),
            _ => None,
        });
    let Some(last_text) = last_text else {
        return Message::ToolResult(annotated);
    };
    if is_stop_note(&last_text.text) {
        return Message::ToolResult(annotated);
    }
    let note = command_stop_note(&last_text.text);
    if let Some(note) = note {
        annotated.content.push(UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: note.to_string(),
            text_signature: None,
        }));
    }
    Message::ToolResult(annotated)
}
