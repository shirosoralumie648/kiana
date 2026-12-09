//! 内嵌的 Kiana HTML 导出模板、样式与浏览器端依赖。
//!
//! 只有设置 `KIANA_PACKAGE_DIR` 时，[`crate::export::generate_html`] 才从该包读取同名资产。
//! `tests/assets.rs` 固定资产大小与 SHA-256，并验证模板占位符以及脚本字面量。

// 模板与样式表。
/// `template.html`：页面骨架，含 6 个 `{{...}}` 占位符。
pub const TEMPLATE_HTML: &str = include_str!("assets/template.html");
/// `template.css`（23,131 字节）：含 4 个主题变量占位符。
pub const TEMPLATE_CSS: &str = include_str!("assets/template.css");
/// `template.js`：浏览器端会话查看器。
pub const TEMPLATE_JS: &str = include_str!("assets/template.js");

// vendored 库。
/// `vendor/marked.min.js`（44,640 字节，marked v18.0.11）。
/// 浏览器端 Markdown 解析器。
pub const MARKED_MIN_JS: &str = include_str!("assets/vendor/marked.min.js");
/// `vendor/marked-cjk-friendly.min.js`（4,754 字节，v0.1.2）：marked 的 CJK 排版插件。
pub const MARKED_CJK_FRIENDLY_MIN_JS: &str =
    include_str!("assets/vendor/marked-cjk-friendly.min.js");
/// `vendor/highlight.min.js`（121,727 字节，highlight.js v11.9.0）。
/// 浏览器端代码高亮库。
pub const HIGHLIGHT_MIN_JS: &str = include_str!("assets/vendor/highlight.min.js");
