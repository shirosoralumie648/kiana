//! Borrow an already valid transcript for read-only provider encoders.

use super::*;
use std::borrow::Cow;

pub(in crate::api) fn for_encoding<'a>(
    messages: &'a [Message],
    model: &Model,
    normalize: Option<&NormalizeToolCallIdFn>,
) -> Cow<'a, [Message]> {
    if can_borrow(messages, model) {
        Cow::Borrowed(messages)
    } else {
        Cow::Owned(transform_messages_with(messages, model, normalize))
    }
}

// Only accept an identity transformation. In particular, a tool batch must
// already have one successful result per call, in order, with no intervening
// system messages. Anything requiring edits stays on the full transform path.
fn can_borrow(messages: &[Message], model: &Model) -> bool {
    let text_only = |blocks: &[UserContentBlock]| {
        blocks
            .iter()
            .all(|block| matches!(block, UserContentBlock::Text(_)))
    };
    let mut rest = messages.iter();
    while let Some(message) = rest.next() {
        match message {
            Message::System(_) => {}
            Message::User(user) => {
                if let UserContent::Blocks(blocks) = &user.content
                    && !text_only(blocks)
                {
                    return false;
                }
            }
            Message::Assistant(turn) => {
                if !same_reasoning_model(turn, model)
                    || matches!(turn.stop_reason, StopReason::Error | StopReason::Aborted)
                {
                    return false;
                }
                for block in &turn.content {
                    match block {
                        AssistantContentBlock::Text(_) => {}
                        AssistantContentBlock::ToolCall(call) => {
                            let Some(Message::ToolResult(result)) = rest.next() else {
                                return false;
                            };
                            if result.tool_call_id != call.id
                                || result.is_error
                                || !text_only(&result.content)
                            {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
            }
            Message::ToolResult(_) => return false,
        }
    }
    true
}
