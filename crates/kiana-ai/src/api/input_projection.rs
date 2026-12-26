//! Per-request image projection for models without image input support.
//!
//! Canonical session history keeps the original images; only the in-memory
//! request context is projected so text-only models never fail the vision
//! capability gate while vision models keep receiving the original bytes.

use crate::types::{
    Message, Model, ModelInputModality, TextContent, TextKind, TranscriptContext, UserContent,
    UserContentBlock,
};

const USER_IMAGE_PLACEHOLDER: &str = "(这里有一张图片，当前模型看不到；原图已保留在会话中)";
const TOOL_IMAGE_PLACEHOLDER: &str = "(工具返回了一张图片，当前模型看不到；原图已保留在会话中)";

fn image_text(text: &str) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::default(),
        text: text.to_owned(),
        text_signature: None,
    })
}

fn has_image_blocks(blocks: &[UserContentBlock]) -> bool {
    blocks
        .iter()
        .any(|b| matches!(b, UserContentBlock::Image(_)))
}

fn context_has_image(context: &TranscriptContext) -> bool {
    context.0.messages.iter().any(|msg| match msg {
        Message::User(u) => match &u.content {
            UserContent::Blocks(bs) => has_image_blocks(bs),
            UserContent::Text(_) => false,
        },
        Message::ToolResult(tr) => has_image_blocks(&tr.content),
        _ => false,
    })
}

/// Project image blocks to text placeholders when `model` does not accept images.
///
/// Returns `context` untouched (zero allocation) for vision-capable models or
/// contexts that contain no image blocks.
pub fn project_transcript_for_model(
    model: &Model,
    mut context: TranscriptContext,
) -> TranscriptContext {
    if model.input.contains(&ModelInputModality::Image) || !context_has_image(&context) {
        return context;
    }
    let mut out = Vec::with_capacity(context.0.messages.len());
    for msg in std::mem::take(&mut context.0.messages) {
        match msg {
            Message::User(mut u) => {
                if let UserContent::Blocks(bs) = u.content {
                    let mapped = if has_image_blocks(&bs) {
                        bs.into_iter()
                            .map(|b| match b {
                                UserContentBlock::Image(_) => image_text(USER_IMAGE_PLACEHOLDER),
                                other => other,
                            })
                            .collect()
                    } else {
                        bs
                    };
                    u.content = UserContent::Blocks(mapped);
                }
                out.push(Message::User(u));
            }
            Message::ToolResult(mut tr) => {
                if has_image_blocks(&tr.content) {
                    tr.content = std::mem::take(&mut tr.content)
                        .into_iter()
                        .map(|b| match b {
                            UserContentBlock::Image(_) => image_text(TOOL_IMAGE_PLACEHOLDER),
                            other => other,
                        })
                        .collect();
                }
                out.push(Message::ToolResult(tr));
            }
            other => out.push(other),
        }
    }
    context.0.messages = out;
    context
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        ImageContent, Model, TextContent, TextKind, ToolResultMessage, ToolResultRole, UserMessage,
        UserRole,
    };

    fn sample_context() -> TranscriptContext {
        let img = || {
            UserContentBlock::Image(ImageContent {
                kind_image: Default::default(),
                data: "aGVsbG8=".to_owned(),
                mime_type: "image/png".to_owned(),
            })
        };
        let txt = |s: &str| {
            UserContentBlock::Text(TextContent {
                kind_text: TextKind::default(),
                text: s.to_owned(),
                text_signature: None,
            })
        };
        TranscriptContext(crate::types::Context {
            system_prompt: None,
            tools: None,
            messages: vec![
                Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Blocks(vec![txt("hi"), img()]),
                    timestamp: 1,
                }),
                Message::ToolResult(ToolResultMessage {
                    role: ToolResultRole::default(),
                    tool_call_id: "call_1".into(),
                    tool_name: "read".into(),
                    content: vec![img(), txt("after")],
                    details: None,
                    usage: None,
                    nested_calls: None,
                    is_error: true,
                    timestamp: 2,
                    duration_ms: None,
                }),
            ],
        })
    }

    fn model(vision: bool) -> Model {
        Model {
            input: if vision {
                vec![ModelInputModality::Text, ModelInputModality::Image]
            } else {
                vec![ModelInputModality::Text]
            },
            ..Model::default()
        }
    }

    #[test]
    fn vision_model_returns_same_allocation() {
        let ctx = sample_context();
        let ptr = ctx.0.messages.as_ptr();
        let out = project_transcript_for_model(&model(true), ctx);
        assert_eq!(out.0.messages.as_ptr(), ptr);
    }

    #[test]
    fn text_only_without_images_returns_same_allocation() {
        let mut ctx = sample_context();
        ctx.0.messages.truncate(1);
        if let Message::User(u) = &mut ctx.0.messages[0] {
            u.content = UserContent::Text("only text".into());
        }
        let ptr = ctx.0.messages.as_ptr();
        let out = project_transcript_for_model(&model(false), ctx);
        assert_eq!(out.0.messages.as_ptr(), ptr);
    }

    #[test]
    fn images_replaced_and_metadata_preserved() {
        let out = project_transcript_for_model(&model(false), sample_context());
        let value = serde_json::to_value(&out.0.messages).unwrap();
        assert!(!value.to_string().contains("\"type\":\"image\""));
        let mut placeholders = 0;
        let mut kept_texts = Vec::new();
        for m in &out.0.messages {
            let blocks: &[UserContentBlock] = match m {
                Message::User(u) => match &u.content {
                    UserContent::Blocks(bs) => bs,
                    _ => panic!("expected blocks"),
                },
                Message::ToolResult(tr) => {
                    assert_eq!(tr.tool_call_id, "call_1");
                    assert!(tr.is_error);
                    assert_eq!(tr.content.len(), 2);
                    &tr.content
                }
                _ => panic!("unexpected message"),
            };
            assert_eq!(blocks.len(), 2);
            for b in blocks {
                match b {
                    UserContentBlock::Text(t) if t.text.contains("当前模型看不到") => {
                        placeholders += 1;
                    }
                    UserContentBlock::Text(t) => kept_texts.push(t.text.clone()),
                    UserContentBlock::Image(_) => panic!("image not projected"),
                }
            }
        }
        assert_eq!(placeholders, 2);
        assert_eq!(kept_texts, vec!["hi".to_owned(), "after".to_owned()]);
        assert_eq!(out.0.messages.len(), 2, "no extra messages added");
    }

    #[test]
    fn projection_is_idempotent() {
        let once = project_transcript_for_model(&model(false), sample_context());
        let twice = project_transcript_for_model(&model(false), once.clone());
        assert_eq!(once.0.messages, twice.0.messages);
    }
}
