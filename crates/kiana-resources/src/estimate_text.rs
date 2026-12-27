//! 诊断估算里助手内容块的 JSON 长度计算。
//!
//! 服务端搜索与引用块没有单独的文本字段，按序列化后的 JSON UTF-16 长度计入估算。

use kiana_ai::types::AssistantContentBlock;
use kiana_ai::utils::error_body::safe_json_stringify;

/// 单个助手内容块按原始 JSON 序列化后的 UTF-16 长度。
pub(crate) fn assistant_block_chars(block: &AssistantContentBlock) -> f64 {
    let value = serde_json::to_value(block).unwrap_or(serde_json::Value::Null);
    safe_json_stringify(&value).encode_utf16().count() as f64
}
