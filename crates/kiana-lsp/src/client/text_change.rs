//! Describes document edits in the shape LSP `TextDocumentContentChangeEvent` expects.

use crate::normalize::Range;

/// Full or incremental UTF-16 document change matching LSP `TextDocumentContentChangeEvent`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct TextDocumentChange {
    /// 要替换的文档范围；`None` 表示整篇替换。
    #[serde(default)]
    pub range: Option<Range>,
    /// 插入的新文本。
    pub text: String,
}
