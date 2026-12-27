//! 后台请求的 5KB 硬上限：按 JSON 转义后的字节数计算 prompt 预算。

use kiana_ai::types::Context;

pub(super) fn escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2,
        ch if (ch as u32) < 0x20 => 6,
        ch => ch.len_utf8(),
    }
}

pub(crate) fn json_escaped_len(text: &str) -> usize {
    text.chars().map(escaped_char_len).sum()
}

pub(super) fn truncate_json_string_prefix(text: &str, max_escaped: usize) -> &str {
    let mut used = 0usize;
    for (index, ch) in text.char_indices() {
        let len = escaped_char_len(ch);
        if used + len > max_escaped {
            return &text[..index];
        }
        used += len;
    }
    text
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

pub(crate) fn truncate_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 整个 `Context` 序列化成线上 JSON 后的字节数。
pub(super) fn context_bytes(context: &Context) -> usize {
    match serde_json::to_value(context) {
        Ok(value) => kiana_json::stringify_native(&value).len(),
        Err(_) => usize::MAX,
    }
}
