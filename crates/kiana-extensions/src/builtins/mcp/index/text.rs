//! 复刻 MCP 扩展从 JavaScript 继承的字符串处理规则。
//! 提供 UTF-16 长度、空白处理及文本截断。

// ---------------------------------------------------------------------------
// JS 语义小工具（UTF-16、trim、localeCompare）
// ---------------------------------------------------------------------------

/// UTF-16 code unit 数（JS `string.length`）。
pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 取不超过 `max_units` 个 UTF-16 code unit 的前缀（JS `slice(0, max_units)`）。
///
/// JS 的 `slice` 可能切出孤立代理项；Rust 的 `String` 不能表示它，这里用 U+FFFD 代替
/// （保持 code unit 数与 JS 一致，这是语言层面的偏差）。
fn utf16_prefix(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(max_units).collect();
    String::from_utf16_lossy(&units)
}

/// ECMAScript 的 WhiteSpace + LineTerminator。
fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trimEnd()`。
fn js_trim_end(text: &str) -> &str {
    text.trim_end_matches(is_js_whitespace)
}

/// `String.prototype.trimStart()`。
#[cfg(feature = "tui")]
pub(super) fn js_trim_start(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

/// `string.split(/\s+/)`（保留首尾空串，与 JS 一致）。
pub(super) fn js_split_whitespace(text: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    let mut current_start = 0usize;
    let mut in_whitespace = false;
    for (index, ch) in text.char_indices() {
        if is_js_whitespace(ch) {
            if !in_whitespace {
                parts.push(&text[current_start..index]);
                in_whitespace = true;
            }
        } else if in_whitespace {
            current_start = index;
            in_whitespace = false;
        }
    }
    if in_whitespace {
        parts.push("");
    } else {
        parts.push(&text[current_start..]);
    }
    parts
}

/// `text.split("\n", 1)[0] ?? ""`。
pub(super) fn first_line(text: &str) -> &str {
    text.split_once('\n').map_or(text, |(line, _)| line)
}

/// `truncate(text, max)`（UTF-16；先截 `max-1`、trimEnd、再补 `…`）。
///
/// 文本已不超过 `max` 时原样返回；否则 `max <= 1` 时返回空串（无位置放内容与省略号）；
/// 否则结果长度不会超过 `max`。
pub(super) fn truncate_text(text: &str, max: i64) -> String {
    if (utf16_len(text) as i64) <= max {
        return text.to_string();
    }
    if max <= 1 {
        return String::new();
    }
    let prefix = utf16_prefix(text, (max - 1) as usize);
    format!("{}…", js_trim_end(&prefix))
}
