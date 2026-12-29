//! 模型看不了图片时，把图片换成一句占位文字。
use super::*;

/// `replaceImagesWithPlaceholder(content, placeholder)`。
///
/// 连续多张图片只插入**一个**占位文本块；若原文本块内容恰好等于占位文本，也视为
/// 「上一个已经是占位」，从而抑制重复占位。
///
/// 返回值是 `TextContent` 列表而不是原来的块联合：调用方（不支持图片的降级、错误结果
/// 拆分）都只能发送纯文本。文本块是 clone 的，因此原有 `textSignature` 等字段保留；
/// 被替换的图片（MIME 与 base64）完全丢弃。
///
/// 算法只有一个状态 `previous_was_placeholder`：图片块后置真，文本块后重新按
/// 「文本是否等于占位符」计算。因此「图片、恰好等于占位符的文本、图片」中第二张图片
/// 不会再追加占位符（那段原文本身仍会保留），与 TS 的实现逐分支一致。
///
/// TS 里这是模块私有函数；Rust 侧公开给其它 api 适配器复用（`downgradeUnsupportedImages`
/// 与 `splitErrorToolResultImages` 的共用实现）。
/// 当前 crate 内只有本模块的两个调用方（共三处调用）。
pub fn replace_images_with_placeholder(
    content: &[UserContentBlock],
    placeholder: &str,
) -> Vec<TextContent> {
    let mut result: Vec<TextContent> = Vec::new();
    let mut previous_was_placeholder = false;
    for block in content {
        match block {
            UserContentBlock::Image(_) => {
                if !previous_was_placeholder {
                    result.push(TextContent {
                        kind_text: TextKind::Text,
                        text: placeholder.to_string(),
                        text_signature: None,
                    });
                }
                previous_was_placeholder = true;
            }
            UserContentBlock::Text(text) => {
                result.push(text.clone());
                previous_was_placeholder = text.text == placeholder;
            }
        }
    }
    result
}

pub(super) fn error_result_content(
    content: &[UserContentBlock],
    image_count: usize,
) -> Vec<TextContent> {
    if image_count <= 1 {
        return replace_images_with_placeholder(content, ERROR_TOOL_IMAGE_PLACEHOLDER);
    }
    let mut number = 0;
    content
        .iter()
        .map(|block| match block {
            UserContentBlock::Text(text) => text.clone(),
            UserContentBlock::Image(_) => {
                number += 1;
                TextContent {
                    kind_text: TextKind::Text,
                    text: format!("[Error image {number}]"),
                    text_signature: None,
                }
            }
        })
        .collect()
}

fn blocks_from_text(content: Vec<TextContent>) -> Vec<UserContentBlock> {
    content.into_iter().map(UserContentBlock::Text).collect()
}

/// `downgradeUnsupportedImages(messages, model)`。
///
/// `model.input` 含 `"image"` 时原样返回；否则 `user` / `toolResult` 的图片替换为占位文本。
///
/// 具体改写（Rust 侧的「原样返回」是 `messages.to_vec()`，即逐条 clone）：
/// - `user` 且 `content` 是块数组：图片替换为 [`NON_VISION_USER_IMAGE_PLACEHOLDER`]，
///   结果仍是块数组（但只剩文本块）；`UserContent::Text` 形态没有图片，保持不变。
/// - `toolResult`：内容整体替换为纯文本块，图片替换为
///   [`NON_VISION_TOOL_IMAGE_PLACEHOLDER`]；其余字段（id/name/details/usage 等）通过
///   `..result.clone()` 保留。
/// - `system` / `assistant`：原样 clone（本层不改它们的内容）。
///
/// 不修改入参；没有图片的块数组也会被重建，但内容与顺序不变。是否支持图片只看
/// `model.input`，不看消息里实际有没有图片。
///
/// TS: `src/api/transform-messages.ts#downgradeUnsupportedImages`
pub fn downgrade_unsupported_images(messages: &[Message], model: &Model) -> Vec<Message> {
    if model.input.contains(&ModelInputModality::Image) {
        return messages.to_vec();
    }
    messages
        .iter()
        .map(|message| match message {
            Message::User(user) => match &user.content {
                UserContent::Blocks(blocks) => Message::User(UserMessage {
                    role: user.role,
                    content: UserContent::Blocks(blocks_from_text(
                        replace_images_with_placeholder(blocks, NON_VISION_USER_IMAGE_PLACEHOLDER),
                    )),
                    timestamp: user.timestamp,
                }),
                UserContent::Text(_) => message.clone(),
            },
            Message::ToolResult(result) => Message::ToolResult(ToolResultMessage {
                content: blocks_from_text(replace_images_with_placeholder(
                    &result.content,
                    NON_VISION_TOOL_IMAGE_PLACEHOLDER,
                )),
                ..result.clone()
            }),
            Message::System(_) | Message::Assistant(_) => message.clone(),
        })
        .collect()
}
