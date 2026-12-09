//! Markdown 变换和扩展消息、条目的渲染契约。

use std::sync::Arc;

#[cfg(feature = "tui")]
use kiana_session_core::messages::CustomMessage;
#[cfg(feature = "tui")]
use kiana_session_core::session_manager::CustomEntry;
#[cfg(feature = "tui")]
use kiana_tui::theme::theme::Theme;
#[cfg(feature = "tui")]
use kiana_tui::tui::Component;
use serde::{Deserialize, Serialize};

/// 消息渲染选项。TS: `types.ts#MessageRenderOptions`。
#[cfg(feature = "tui")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRenderOptions {
    /// 消息视图是否展开。
    pub expanded: bool,
    /// `outputPad` 设置的水平内缩。
    pub output_pad: usize,
}

/// markdown 变换时的消息类型（Rust-only helper）。
///
/// TS: `types.ts#MarkdownTransformContext.messageType`
/// （`"user" | "assistant" | "assistant-thinking"`）。`assistant-thinking` 是多词字面量，
/// 逐变体 rename（`rename_all = "lowercase"` 会得到 `assistantthinking`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MarkdownMessageType {
    /// `"user"`。
    #[default]
    #[serde(rename = "user")]
    User,
    /// `"assistant"`。
    #[serde(rename = "assistant")]
    Assistant,
    /// `"assistant-thinking"`。
    #[serde(rename = "assistant-thinking")]
    AssistantThinking,
}

/// markdown 变换上下文。TS: `types.ts#MarkdownTransformContext`。
///
/// `timestamp` 是 ISO-8601 字符串（`toISOString()` 形态：3 位小数 + `Z`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownTransformContext {
    /// 消息类型。
    pub message_type: MarkdownMessageType,
    /// 是否正在流式。
    pub is_streaming: bool,
    /// 可用宽度。
    pub available_width: usize,
    /// 持久会话条目 id（实时消息没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// 持久会话条目的 ISO 时间戳（实时消息没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

/// markdown 变换器。TS: `types.ts#MarkdownTransformer`。
///
/// 多个变换器按扩展加载顺序串联：前一个的输出是后一个的输入（`kiana-interactive` 的
/// `apply_markdown_transformers`）；某个变换器 panic 会被静默跳过，链继续。
pub type MarkdownTransformer = Arc<dyn Fn(&str, &MarkdownTransformContext) -> String + Send + Sync>;

/// 条目渲染选项。TS: `types.ts#EntryRenderOptions`。
#[cfg(feature = "tui")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryRenderOptions {
    /// 条目视图是否展开。
    pub expanded: bool,
}

/// 自定义消息渲染器。TS: `types.ts#MessageRenderer<T>`。
///
/// `T` 擦除为 `kiana-session-core` 的 [`CustomMessage`]（`details` 是任意 JSON）。
///
/// 返回 `None` 表示不自定义渲染：`kiana-interactive` 的 `CustomMessageComponent` 会退回内置
/// 消息框；渲染器 panic 也被捕获并走同一条回退路径。
#[cfg(feature = "tui")]
pub type MessageRenderer = Arc<
    dyn Fn(&CustomMessage, &MessageRenderOptions, &Theme) -> Option<Box<dyn Component>>
        + Send
        + Sync,
>;

/// 自定义条目渲染器。TS: `types.ts#EntryRenderer<T>`。
///
/// 返回 `None` 表示该条目不渲染（`CustomEntryComponent` 视为无内容，调用方跳过）；panic 会
/// 显示为 `[customType] renderer failed: ...` 错误框（`customType` 处为条目类型名）。
#[cfg(feature = "tui")]
pub type EntryRenderer = Arc<
    dyn Fn(&CustomEntry, &EntryRenderOptions, &Theme) -> Option<Box<dyn Component>> + Send + Sync,
>;
