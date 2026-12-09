//! 提供编辑器共用的 UTF-16 长度、切片和搜索操作。
//! 按 JavaScript 字符串的码元偏移语义处理光标和文本索引。

// ============================================================================
// UTF-16 辅助（JS `string.length` / `slice` / `indexOf` 语义）
// ============================================================================
//
// 编辑器的所有列号（`cursor_col`、`TextChunk.start_index/end_index`、paste marker 区间）
// 都是 UTF-16 偏移，因为 TS 原实现直接使用 JS 字符串下标。Rust 的 `&str` 以 UTF-8 字节
// 计，且不能切在字符中间，所以长度与切片必须先编码成 UTF-16 码元再做。这里只接受非负
// 下标；JS 的负数下标语义（从尾部计）由调用方在进入本节前自行处理。

/// `string.length`（UTF-16 码元数）。
pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 文本的 UTF-16 码元序列。
pub(super) fn utf16_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// 码元序列 → 字符串；落单的代理写成 `U+FFFD`（与 `crate::text` 的约定一致）。
pub(super) fn units_to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `text.slice(start, end)`（UTF-16 语义；`end` 可超过长度）。
pub(super) fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    let units = utf16_units(text);
    let start = start.min(units.len());
    let end = end.min(units.len());
    if end <= start {
        return String::new();
    }
    units_to_string(&units[start..end])
}

/// `text.slice(0, end)`。
pub(super) fn utf16_prefix(text: &str, end: usize) -> String {
    utf16_slice(text, 0, end)
}

/// `text.slice(start)`。
pub(super) fn utf16_suffix(text: &str, start: usize) -> String {
    let units = utf16_units(text);
    let start = start.min(units.len());
    units_to_string(&units[start..])
}

/// `text.charCodeAt(index)`：越界或落在代理对中间时返回该码元本身。
pub(super) fn utf16_unit_at(text: &str, index: usize) -> Option<u16> {
    text.encode_utf16().nth(index)
}

/// `text.indexOf(needle, from)`（UTF-16 码元匹配）。
///
/// `from` 是起始搜索位置；`needle` 为空时返回 `from.min(len)`（JS 的 `indexOf("", from)`）。
pub(super) fn utf16_index_of(text: &str, needle: &str, from: usize) -> Option<usize> {
    let hay = utf16_units(text);
    let needle = utf16_units(needle);
    if needle.is_empty() {
        return Some(from.min(hay.len()));
    }
    if needle.len() > hay.len() {
        return None;
    }
    let max_start = hay.len() - needle.len();
    let mut index = from.min(hay.len());
    while index <= max_start {
        if hay[index..index + needle.len()] == needle[..] {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// `text.lastIndexOf(needle, from)`（UTF-16 码元匹配；`None` = 不传 `fromIndex`）。
///
/// `from` 是允许的**匹配起点上限**，不是搜索窗口终点（JS `lastIndexOf` 的语义）：
/// needle 非空时从 `min(from, hay.len() - needle.len())` 向前找。`needle` 为空时直接
/// 返回 `from.unwrap_or(len).min(len)`（JS 的 `lastIndexOf("", from)`）。
pub(super) fn utf16_last_index_of(text: &str, needle: &str, from: Option<usize>) -> Option<usize> {
    let hay = utf16_units(text);
    let needle = utf16_units(needle);
    let position = from.unwrap_or(hay.len()).min(hay.len());
    if needle.is_empty() {
        return Some(position);
    }
    if needle.len() > hay.len() {
        return None;
    }
    let max_start = hay.len() - needle.len();
    let mut index = position.min(max_start);
    loop {
        if hay[index..index + needle.len()] == needle[..] {
            return Some(index);
        }
        if index == 0 {
            return None;
        }
        index -= 1;
    }
}
