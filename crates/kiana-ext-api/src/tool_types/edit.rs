//! `edit` 的输入和每个替换项都保留扩展字段。

use kiana_ai::types::JsonObject;
use serde::{Deserialize, Serialize};

/// `edit` 工具的输入。
///
/// TS: `core/tools/edit.ts#EditToolInput`（`{ path: string; edits: {oldText,newText}[] }`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditToolInput {
    /// 要编辑的文件路径（相对或绝对）。
    pub path: String,
    /// 一处或多处定向替换（都针对原文件匹配）。
    pub edits: Vec<ReplaceEdit>,
    /// 其余参数按原名保留，序列化时仍与上面的字段同级。
    #[serde(default, flatten)]
    pub extra: JsonObject,
}

/// [`EditToolInput`] 的一处替换。
///
/// TS: `core/tools/edit.ts` 的 TypeBox `replaceEditSchema` 内联对象
/// `{ oldText: string; newText: string }`（Rust-only helper，字段顺序即键顺序）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceEdit {
    /// 必须唯一且不与其它 `edits[].oldText` 重叠的原文。
    pub old_text: String,
    /// 该处替换后的文本。
    pub new_text: String,
    /// 其余参数按原名保留，序列化时仍与上面的字段同级。
    #[serde(default, flatten)]
    pub extra: JsonObject,
}

impl ReplaceEdit {
    /// 构造只包含原文和替换文本的编辑。
    pub fn new(old_text: impl Into<String>, new_text: impl Into<String>) -> Self {
        Self {
            old_text: old_text.into(),
            new_text: new_text.into(),
            ..Self::default()
        }
    }
}
