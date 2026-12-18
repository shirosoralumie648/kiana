//! Append only the new bytes from rolling snapshots of command output.

/// 输出文件只允许追加；`text` 是工具的累积快照，`previous` 是上次写入的快照。
///
/// 快照通常是上一份的扩展，直接追加后缀即可。输出超过上限后 bash 会做**尾部截断**
/// （丢掉头部），此时两份快照不构成前缀关系；按“旧快照后缀 == 新快照前缀”的最大
/// 重叠来找真正新增的尾巴。找不到重叠（例如工具整段重写结果）就整段追加：宁可重复，
/// 也不能丢输出或按错误字节偏移切片。
pub(super) fn stream_snapshot(
    output: &super::super::TaskOutputHandle,
    previous: &mut String,
    text: &str,
) {
    stream_snapshot_with(
        |chunk| {
            let _ = output.append(chunk);
        },
        previous,
        text,
    );
}

/// [`stream_snapshot`] 的追加回调版本（便于单测不依赖输出句柄）。
pub(super) fn stream_snapshot_with(
    mut append: impl FnMut(&str),
    previous: &mut String,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    if text.starts_with(previous.as_str()) {
        let delta = &text[previous.len()..];
        if !delta.is_empty() {
            append(delta);
        }
        previous.clear();
        previous.push_str(text);
        return;
    }
    let overlap = suffix_prefix_overlap(previous, text);
    if overlap < text.len() {
        append(&text[overlap..]);
    }
    previous.clear();
    previous.push_str(text);
}

/// 旧快照的后缀与新快照的前缀的最长重叠字节数（KMP，O(n)；只接受 UTF-8 字符边界）。
///
/// 滚动窗口每次只丢一小段，真正的重叠通常接近整个窗口；用 KMP 求 `text` 的最长前缀
/// 同时是 `previous` 的后缀，避免逐长度回扫在 100 KiB 级窗口上退化成二次复杂度。
pub(super) fn suffix_prefix_overlap(previous: &str, text: &str) -> usize {
    let text_bytes = text.as_bytes();
    let previous_bytes = previous.as_bytes();
    if text_bytes.is_empty() || previous_bytes.is_empty() {
        return 0;
    }
    // `text` 的 KMP 前缀函数。
    let mut prefix = vec![0usize; text_bytes.len()];
    let mut matched = 0usize;
    for index in 1..text_bytes.len() {
        while matched > 0 && text_bytes[index] != text_bytes[matched] {
            matched = prefix[matched - 1];
        }
        if text_bytes[index] == text_bytes[matched] {
            matched += 1;
        }
        prefix[index] = matched;
    }
    // 在 `previous` 上跑自动机；结束时 `matched` 是最长「text 前缀 == previous 后缀」。
    matched = 0;
    for &byte in previous_bytes {
        while matched > 0 && (matched == text_bytes.len() || byte != text_bytes[matched]) {
            matched = prefix[matched - 1];
        }
        if matched < text_bytes.len() && byte == text_bytes[matched] {
            matched += 1;
        }
    }
    if matched > 0
        && text.is_char_boundary(matched)
        && previous.is_char_boundary(previous.len() - matched)
    {
        matched
    } else {
        0
    }
}
