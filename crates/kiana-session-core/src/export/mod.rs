//! 将 Kiana 会话导出为自包含 HTML、Markdown 或纯文本。
//!
//! HTML 用嵌入的 CSS、脚本和 base64 会话载荷离线显示会话分支。文本格式提供会话预览
//! 和完整 JSON 载荷。文件入口只读加载源文件，历史格式仅在内存中迁移。
//! [`ExportOptions`] 控制敏感内容脱敏和导出裁剪，各格式共用同一套选项。

pub mod ansi_to_html;
pub mod assets;
pub mod index;
pub mod share;

pub use ansi_to_html::{ansi_lines_to_html, ansi_to_html};
pub use index::{
    ExportError, ExportFormat, ExportOptions, ExportSessionState, ExportThemeColors,
    ExportThemeResolver, ExportToolInfo, RedactPolicy, RenderedToolHtml, RenderedToolResult,
    SessionData, ToolHtmlRenderer, export_from_file, export_from_file_with_format, export_session,
    export_session_to_html, export_to_html, export_to_markdown, export_to_plain_text,
    generate_html,
};
pub use share::{
    ShareDraft, ShareError, ShareFinding, ShareFindingSummary, ShareFormat, ShareMessage,
    ShareMessageSummary, SharePreview, ShareRendered, ShareRequest, ShareRole, ShareScope,
    confirm_share, list_share_messages, mask_findings, parse_message_selection, placeholder,
    preview_share, render_share, share_token,
};
