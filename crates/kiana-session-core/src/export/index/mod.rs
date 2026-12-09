//! 会话导出入口与数据类型。HTML 使用内嵌模板、主题和 base64 JSON 载荷。
//! Markdown 与纯文本保留完整会话数据。文件入口以只读方式加载原始 JSON，
//! 历史版本仅在内存中迁移。

use indexmap::IndexMap;
use kiana_ai::types::{JsonValue, UserContentBlock};
use serde::Serialize;

mod html;
mod node_fs;
mod offline;
mod options;
mod payload;
mod redact;
mod session_export;
mod text;
mod theme;
mod theme_headless;
mod tool_prerender;

pub use html::generate_html;
pub use options::{ExportOptions, RedactPolicy};
pub use session_export::export_session_to_html as export_to_html;
pub use session_export::{
    ExportFormat, export_from_file, export_from_file_with_format, export_session,
    export_session_to_html, export_to_markdown, export_to_plain_text,
};
pub use theme::{ExportThemeColors, ExportThemeResolver};

/// 预渲染后的自定义工具 HTML。
///
/// TS: `index.ts#RenderedToolHtml`。键顺序即序列化顺序：`callHtml`、
/// `resultHtmlCollapsed`、`resultHtmlExpanded`；`None` 的键被省略。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedToolHtml {
    /// 工具调用的 HTML（`renderCall` 的结果）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_html: Option<String>,
    /// 工具结果折叠视图的 HTML。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_html_collapsed: Option<String>,
    /// 工具结果展开视图的 HTML。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_html_expanded: Option<String>,
    /// `{...existing}` 展开「从原型继承到的字符串」时产生的字符索引键（`"0"`、`"1"`…）。
    ///
    /// 只有伪造 `__proto__` / `callHtml` 这类 toolCallId 时才可能非空；正常导出恒为空，
    /// 序列化时不产生任何键。`JSON.stringify` 会把整数键排到最前，与 TS 的对象一致。
    #[serde(flatten)]
    #[doc(hidden)]
    pub spread_character_keys: IndexMap<String, String>,
}

/// 导出时随会话数据一起写入的工具信息。
///
/// TS: `SessionData.tools` 的 `Pick<ToolDefinition, "name" | "description" | "parameters">`。
/// 字段顺序即 JSON 键顺序：`name`、`description`、`parameters`。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportToolInfo {
    /// 工具名。
    pub name: String,
    /// 工具描述。
    pub description: String,
    /// 参数 schema（原样 JSON）。
    pub parameters: JsonValue,
}

/// `kiana-agent-core::AgentState` 在导出侧的可观察子集。
///
/// TS: `exportSessionToHtml(sm, state?: AgentState, options?)` 只读取
/// `state.systemPrompt` 与 `state.tools`。由调用方把运行态适配成该结构。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportSessionState {
    /// 系统提示（省略键表示 undefined）。
    pub system_prompt: Option<String>,
    /// 可用工具（省略键表示 undefined）。
    pub tools: Option<Vec<ExportToolInfo>>,
}

/// 导出会话数据（写入 base64 前的结构）。
///
/// TS: `index.ts#SessionData`。字段顺序即 `JSON.stringify` 键顺序：
/// `header`、`entries`、`leafId`、`systemPrompt`、`tools`、`renderedTools`。
/// `undefined` 的键被省略（`systemPrompt`/`tools`/`renderedTools` 未提供时、以及
/// `leafId` 为 `undefined` 时）；`header` 恒写出（无 header 时为 `null`）。
///
/// `header`/`entries` 使用
/// [`SessionManager::get_header_json`](crate::session_manager::SessionManager::get_header_json) /
/// [`SessionManager::get_entries_json`](crate::session_manager::SessionManager::get_entries_json)
/// 的**原始 JSON**：TS 导出的是 `JSON.parse`
/// 得到的普通对象，未知字段与键序会逐字进入 base64 载荷（typed 视图会丢失它们）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionData {
    /// 会话头（无头时为 `null`）。
    pub header: JsonValue,
    /// 会话条目（文件顺序；原始 JSON，未知字段与键序保留）。
    pub entries: Vec<JsonValue>,
    /// 当前叶子条目 id（`null` 写出；`undefined` 省略键）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leaf_id: Option<JsonValue>,
    /// 系统提示。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// 可用工具。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ExportToolInfo>>,
    /// 预渲染的自定义工具 HTML，按 tool call id 插入序。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered_tools: Option<IndexMap<String, RenderedToolHtml>>,
}

/// HTML 导出错误。
///
/// 前三个变体的 `Display` 是当前稳定契约（改动需同步测试）；主题错误透传解析器的消息。
#[derive(Debug)]
pub enum ExportError {
    /// TS: `Cannot export in-memory session to HTML`。
    CannotExportInMemorySession,
    /// TS: `Nothing to export yet - start a conversation first`。
    NothingToExport,
    /// TS: `File not found: {resolvedInputPath}`。
    FileNotFound {
        /// `resolvePath(inputPath)` 之后的绝对路径。
        path: String,
    },
    /// 导出主题加载失败。
    Theme {
        /// 错误消息。
        message: String,
    },
    /// 会话文件打开/迁移失败：TS 直接透出 `SessionManager.open` 的异常；也承载
    /// `preRenderCustomTools` 对畸形会话数据的 `TypeError`（例如
    /// `Cannot read properties of null (reading 'role')`）。非 fs 错误逐字透传
    /// `kiana-session-core` 的消息；`io::Error` 按 Node fs 文案重建（见
    /// `node_session_read_error`）。
    Session {
        /// 错误消息。
        message: String,
    },
    /// 文件系统失败：输出文件写出，或（设置了 `KIANA_PACKAGE_DIR` 时）读取模板资产。
    ///
    /// `Display` 是 Node fs 的逐字文案：写出失败对应 `writeFileSync`（`open '<path>'`
    /// 或 `write`），资产缺失对应 `open '<path>'`，例如
    /// `ENOENT: no such file or directory, open '<path>'`。消息由 `node_fs_error`
    /// 按 errno / `ErrorKind` 重建，无法映射时保留原 [`std::io::Error`] 的文案；
    /// `source()` 返回底层的 [`std::io::Error`]。
    Io(std::io::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::CannotExportInMemorySession => {
                formatter.write_str("Cannot export in-memory session to HTML")
            }
            ExportError::NothingToExport => {
                formatter.write_str("Nothing to export yet - start a conversation first")
            }
            ExportError::FileNotFound { path } => write!(formatter, "File not found: {path}"),
            ExportError::Theme { message } | ExportError::Session { message } => {
                formatter.write_str(message)
            }
            ExportError::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ExportError::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// 一个工具结果的两种渲染视图。
///
/// TS: `{ collapsed?: string; expanded?: string }`。`expanded` 总是存在（可能是空串），
/// `collapsed` 仅在非空且与 `expanded` 不同时存在。
///
/// 两个字段都是完整的 HTML 片段（若干 `<div class="ansi-line">` 的拼接），由 `index`
/// 序列化进 `renderedTools` 的 JSON 载荷；`None` 的键不会出现在载荷里。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenderedToolResult {
    /// 折叠视图 HTML（省略条件见类型注释）。
    pub collapsed: Option<String>,
    /// 展开视图 HTML（可能为空串）。
    pub expanded: String,
}

/// 把工具调用/结果渲染为 HTML。
///
/// TS: `tool-renderer.ts#ToolHtmlRenderer`。方法需要 `&mut self`，因为渲染器按
/// `toolCallId` 缓存组件、参数与渲染状态。
///
/// # 实现约定
///
/// - 以 `tool_call_id` 区分同一次导出里的多次工具调用；参数、状态与组件要保留到
///   导出结束，因为结果渲染可能晚于调用渲染。
/// - 返回 `None` 表示“该工具没有自定义渲染器”，不是错误：调用方按结构化视图回退。
/// - 实现必须自行吞掉渲染期间的异常（TS 版是 `try/catch`），trait 不返回 `Result`。
/// - 调用视图返回 `Some("")` 时，`index` 会把它当作假值丢弃（与 TS 的 `if (callHtml)`
///   一致）；结果视图的 `expanded` 允许为空串。
pub trait ToolHtmlRenderer {
    /// 渲染工具调用。工具没有自定义渲染器时返回 `None`。
    ///
    /// `args` 是会话条目里的原始工具参数（缺省时调用方传 `null`）；返回完整的 HTML
    /// 片段。渲染状态按 `tool_call_id` 缓存，稍后的 `render_result` 会复用。
    fn render_call(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        args: &JsonValue,
    ) -> Option<String>;

    /// 渲染工具结果（折叠 + 展开）。工具没有自定义渲染器时返回 `None`。
    ///
    /// `result` 是内容块（未知块类型在 `index` 转成接口类型时已被过滤），`details`
    /// 是原始 `details`（缺省为 `null`），`is_error` 来自会话条目 `isError` 的真值判断。
    fn render_result(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        result: &[UserContentBlock],
        details: &JsonValue,
        is_error: bool,
    ) -> Option<RenderedToolResult>;
}

#[cfg(test)]
mod tests;
