//! Fold top-level prompt and tools into the head of a transcript.

use crate::types::{Context, Message, SystemContent, SystemMessage, Tool, TranscriptContext};

/// `createInitialSystemMessage(systemPrompt, tools)`。
///
/// 把顶层 `systemPrompt` / `tools` 折叠成一条 system 消息。两者都为空时返回 `None`，
/// 避免在消息列表最前面制造空壳消息；空字符串 prompt 与空工具数组都按「未提供」处理
/// （对应 TS 的 `!== undefined && length > 0`）。
///
/// 生成的消息 `timestamp` 固定为 `0`（`docs/wiki/reference/spec/agent-codemode.md` §5.1 的
/// `createInitialSystemMessage` 条目与 `docs/wiki/reference/spec/ai-core.md` §2.2.27 都规定恒为 `0`，未说明
/// 理由）；回放时 [`super::get_current_system_message`] 会保留**第一条** system 消息的时间戳，
/// 后续真实消息的时间戳不会覆盖它。
pub fn create_initial_system_message(
    system_prompt: Option<&str>,
    tools: Option<&[Tool]>,
) -> Option<SystemMessage> {
    initial_system_message(
        system_prompt.map(str::to_owned),
        tools.map(<[Tool]>::to_vec),
    )
}

fn initial_system_message(
    system_prompt: Option<String>,
    tools: Option<Vec<Tool>>,
) -> Option<SystemMessage> {
    let content = system_prompt.unwrap_or_default();
    let tools_added = tools.filter(|tools| !tools.is_empty());
    if content.is_empty() && tools_added.is_none() {
        return None;
    }
    Some(SystemMessage {
        role: Default::default(),
        content: SystemContent::Text(content),
        sections: None,
        tools_added,
        tools_removed: None,
        timestamp: 0,
    })
}

/// Clone an existing context and fold its top-level prompt and tools into the transcript.
///
/// An initial declaration precedes existing system messages. Normalizing again
/// is idempotent because the resulting top-level prompt and tools are empty.
pub fn normalize_context(context: &Context) -> TranscriptContext {
    normalize_owned_context(context.clone())
}

/// Fold a context's top-level prompt and tools into the initial message in place.
pub fn normalize_owned_context(mut context: Context) -> TranscriptContext {
    if let Some(initial) =
        initial_system_message(context.system_prompt.take(), context.tools.take())
    {
        context.messages.insert(0, Message::System(initial));
    }
    TranscriptContext::from_normalized(context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_context_keeps_the_existing_message_allocation() {
        let original = Message::System(SystemMessage {
            content: SystemContent::Text("historical system prompt".to_owned()),
            timestamp: 12,
            role: Default::default(),
            sections: None,
            tools_added: None,
            tools_removed: None,
        });
        let expected_content = match &original {
            Message::System(message) => &message.content,
            _ => unreachable!(),
        };
        let SystemContent::Text(text) = expected_content else {
            unreachable!();
        };
        let original_text = text.as_ptr();
        let ctx = Context {
            system_prompt: Some("initial".to_owned()),
            messages: vec![original],
            tools: Some(vec![Tool {
                name: "a".to_owned(),
                description: "A".to_owned(),
                parameters: serde_json::json!({}),
                constrained_sampling: None,
            }]),
        };
        let expected = normalize_context(&ctx);
        let owned = normalize_owned_context(ctx);
        assert_eq!(owned, expected);
        let Message::System(message) = &owned.as_context().messages[1] else {
            panic!("historical system message");
        };
        let SystemContent::Text(text) = &message.content else {
            panic!("historical system text");
        };
        assert_eq!(text.as_ptr(), original_text);
    }
}
