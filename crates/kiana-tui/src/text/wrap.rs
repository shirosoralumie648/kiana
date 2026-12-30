//! ANSI-aware logical line wrapping and optional continuation metadata for selection.

use unicode_segmentation::UnicodeSegmentation;

use super::{
    AnsiCodeTracker, ansi_code_length, cjk_break_matches, is_js_whitespace, is_printable_ascii,
    strip_terminal_sequences, trim_end_js, update_tracker_from_text, visible_width,
};
use crate::selection_metadata::trailing_whitespace;

/// `splitIntoTokensWithAnsi(text)` 的 token 类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Space,
    Word,
}

/// `splitIntoTokensWithAnsi(text)`：按"空白 / 非空白"切 token。
///
/// 只有 ASCII 空格是 `space`；TAB 属于 `word`（TS 逐字符比较 `segment === " "`）。
/// 非 ASCII 文本里，落在 CJK 脚本的字素各自成独立 token（因此换行可在任意汉字/假名/谚文边界发生）。
/// ANSI 序列缓存在 `pending_ansi`，附着到下一个可见字符上。
///
/// 不变量：把所有 token 按顺序拼接会逐字节还原输入；ANSI 只是被移到其后的第一个可见
/// 字符之前，不丢弃、不重排。文本末尾残留的 ANSI 附着到最后一个 token；若整段文本
/// 没有任何可见字符，它自成唯一 token。
fn split_into_tokens_with_ansi(text: &str) -> Vec<String> {
    fn flush(current: &mut String, current_kind: &mut Option<TokenKind>, tokens: &mut Vec<String>) {
        if current.is_empty() {
            return;
        }
        tokens.push(std::mem::take(current));
        *current_kind = None;
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut pending_ansi = String::new();
    let mut current_kind: Option<TokenKind> = None;
    let mut i = 0usize;

    while i < text.len() {
        let length = ansi_code_length(text, i);
        if length > 0 {
            pending_ansi.push_str(&text[i..i + length]);
            i += length;
            continue;
        }

        // 可见文本一直延伸到下一个可识别转义序列
        let mut end = i;
        loop {
            match text[end..].find('\x1b').map(|offset| end + offset) {
                Some(index) if ansi_code_length(text, index) == 0 => {
                    end = index + text[index..].chars().next().map_or(1, char::len_utf8);
                }
                Some(index) => {
                    end = index;
                    break;
                }
                None => {
                    end = text.len();
                    break;
                }
            }
        }

        let chunk = &text[i..end];
        // 可打印 ASCII 每个字符都是单字素，跳过分段器
        let ascii = is_printable_ascii(chunk);
        if ascii {
            for ch in chunk.chars() {
                let segment_is_space = ch == ' ';
                let segment_kind = if segment_is_space {
                    TokenKind::Space
                } else {
                    TokenKind::Word
                };
                if !current.is_empty() && current_kind != Some(segment_kind) {
                    flush(&mut current, &mut current_kind, &mut tokens);
                }
                if !pending_ansi.is_empty() {
                    current.push_str(&pending_ansi);
                    pending_ansi.clear();
                }
                current_kind = Some(segment_kind);
                current.push(ch);
            }
        } else {
            for segment in chunk.graphemes(true) {
                let segment_is_space = segment == " ";
                if !segment_is_space
                    && (cjk_break_matches(segment)
                        || segment
                            .chars()
                            .next()
                            .is_some_and(|ch| is_open_punctuation(ch) || is_close_punctuation(ch)))
                {
                    flush(&mut current, &mut current_kind, &mut tokens);
                    let mut token = std::mem::take(&mut pending_ansi);
                    token.push_str(segment);
                    tokens.push(token);
                    continue;
                }

                let segment_kind = if segment_is_space {
                    TokenKind::Space
                } else {
                    TokenKind::Word
                };
                if !current.is_empty() && current_kind != Some(segment_kind) {
                    flush(&mut current, &mut current_kind, &mut tokens);
                }
                if !pending_ansi.is_empty() {
                    current.push_str(&pending_ansi);
                    pending_ansi.clear();
                }
                current_kind = Some(segment_kind);
                current.push_str(segment);
            }
        }

        i = end;
    }

    // 残余 ANSI 附着到最后一个 token（没有可见字符时作为独立 token）
    if !pending_ansi.is_empty() {
        if !current.is_empty() {
            current.push_str(&pending_ansi);
        } else if let Some(last) = tokens.last_mut() {
            last.push_str(&pending_ansi);
        } else {
            current = std::mem::take(&mut pending_ansi);
        }
    }

    if !current.is_empty() {
        tokens.push(current);
    }

    group_punctuation(tokens)
}

// Keep prohibited line-start and line-end punctuation with its neighbor.
fn group_punctuation(tokens: Vec<String>) -> Vec<String> {
    let mut grouped: Vec<String> = Vec::new();
    for token in tokens {
        let plain = strip_terminal_sequences(&token);
        let first = plain.chars().next();
        let previous_open = grouped.last().is_some_and(|last| {
            strip_terminal_sequences(last)
                .chars()
                .last()
                .is_some_and(is_open_punctuation)
        });
        if (first.is_some_and(is_close_punctuation) || previous_open)
            && let Some(last) = grouped.last_mut()
        {
            last.push_str(&token);
        } else {
            grouped.push(token);
        }
    }
    grouped
}

fn is_open_punctuation(ch: char) -> bool {
    "（［｛〈《「『【〔〖〘〚‘“".contains(ch)
}

fn is_close_punctuation(ch: char) -> bool {
    "。，、！？：；）》」』】〕〗〙〛］｝’”〉…".contains(ch)
}

/// `token.trim() === ""`（JS `trim` 的空白集合）。
fn is_js_blank(text: &str) -> bool {
    !text.chars().any(|ch| !is_js_whitespace(ch))
}

/// `wrapSingleLine(line, width)`。
///
/// 输入是**一条逻辑行**（不含换行符），输出是若干条显示行。`width` 是显示列数。
///
/// 流程：
/// 1. 空行返回一个空串；整行已放得下则原样返回（这条快路径不做行尾裁剪）。
/// 2. 用 `split_into_tokens_with_ansi` 切成空白/单词 token，同时用 `AnsiCodeTracker`
///    重放 token 里的样式。
/// 3. 单个非空白 token 比 `width` 还宽：先结束当前行（补 `get_line_end_reset`），
///    再交给 `break_long_word` 按字素硬断，除最后一段外都直接成为整行。
/// 4. 常规 token：加上去会超宽且当前行非空时，先 `trim_end_js` 再补行末 reset 后收行；
///    新行以 `get_active_codes()` 开头。若当前 token 是空白，则不放到新行行首
///    （避免行首空白），否则把 token 接到样式前缀之后。
/// 5. 最后一行不补 reset（由调用方负责），全部行再做一次 `trim_end_js`。
fn wrap_single_line(line: &str, width: usize, annotate: bool) -> Vec<String> {
    if line.is_empty() {
        return vec![String::new()];
    }
    if visible_width(line) <= width {
        return vec![line.to_string()];
    }

    let mut wrapped: Vec<String> = Vec::new();
    let mut tracker = AnsiCodeTracker::new();
    let tokens: Vec<String> = split_into_tokens_with_ansi(line)
        .into_iter()
        .flat_map(|token| split_long_path(token, width))
        .collect();

    let mut current_line = String::new();
    let mut current_visible_length = 0usize;
    let mut continuation: Option<String> = None;
    let mut push_line = |mut line: String, continuation: &mut Option<String>| {
        if let Some(separator) = continuation.take() {
            crate::selection_metadata::mark_soft_wrap(&mut line, &separator);
        }
        wrapped.push(line);
    };
    for token in &tokens {
        let token_visible_length = visible_width(token);
        let plain_token =
            (annotate && token.contains('\x1b')).then(|| strip_terminal_sequences(token));
        let is_whitespace = is_js_blank(plain_token.as_deref().unwrap_or(token));

        // token 自身超宽：逐字素断开
        if token_visible_length > width && !is_whitespace {
            if !current_line.is_empty() {
                let separator = annotate.then(|| trailing_whitespace(&current_line));
                let line_end_reset = tracker.get_line_end_reset();
                if !line_end_reset.is_empty() {
                    current_line.push_str(&line_end_reset);
                }
                push_line(std::mem::take(&mut current_line), &mut continuation);
                continuation = separator;
            }
            let broken = break_long_word(token, width, &mut tracker);
            let last = broken.len().saturating_sub(1);
            for line in &broken[..last] {
                push_line(line.clone(), &mut continuation);
                continuation = annotate.then(String::new);
            }
            current_line = broken[last].clone();
            current_visible_length = visible_width(&current_line);
            continue;
        }

        let total_needed = current_visible_length + token_visible_length;
        if total_needed > width && current_visible_length > 0 {
            let separator = annotate.then(|| {
                let mut separator = trailing_whitespace(&current_line);
                if is_whitespace {
                    separator.push_str(plain_token.as_deref().unwrap_or(token));
                }
                separator
            });
            // 去掉行尾空白，再加"只关下划线"的 reset（保留背景色）
            let mut line_to_wrap = trim_end_js(&current_line).to_string();
            let line_end_reset = tracker.get_line_end_reset();
            if !line_end_reset.is_empty() {
                line_to_wrap.push_str(&line_end_reset);
            }
            push_line(line_to_wrap, &mut continuation);
            continuation = separator;
            if is_whitespace {
                // 新行不以空白开头，但要继承空白中的样式变化。
                update_tracker_from_text(token, &mut tracker);
                current_line = tracker.get_active_codes();
                current_visible_length = 0;
                continue;
            } else {
                current_line = tracker.get_active_codes();
                current_line.push_str(token);
                current_visible_length = token_visible_length;
            }
        } else {
            current_line.push_str(token);
            current_visible_length += token_visible_length;
        }

        update_tracker_from_text(token, &mut tracker);
    }

    if !current_line.is_empty() {
        // 最后一行不加 reset，交给调用方
        push_line(current_line, &mut continuation);
    }

    if wrapped.is_empty() {
        return vec![String::new()];
    }
    // 行尾空白可能让行超出请求宽度
    wrapped
        .into_iter()
        .map(|line| trim_end_js(&line).to_string())
        .collect()
}

// Preserve bytes and ANSI ordering while providing break opportunities after
// separators in paths that cannot fit on one line. Normal words still use the
// existing grapheme fallback when a single component is too wide.
fn split_long_path(token: String, width: usize) -> Vec<String> {
    // A URL is one word, often underlined or linked. Start an oversized
    // URL on its own line before falling back to grapheme wrapping.
    if visible_width(&token) <= width
        || !token.contains(['/', '\\'])
        || strip_terminal_sequences(&token).contains("://")
    {
        return vec![token];
    }
    let mut result = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < token.len() {
        let ansi_len = ansi_code_length(&token, i);
        if ansi_len > 0 {
            i += ansi_len;
            continue;
        }
        let ch = token[i..].chars().next().expect("valid character boundary");
        i += ch.len_utf8();
        if matches!(ch, '/' | '\\') && i < token.len() {
            result.push(token[start..i].to_owned());
            start = i;
        }
    }
    if start < token.len() {
        result.push(token[start..].to_owned());
    }
    if result.len() < 2 {
        vec![token]
    } else {
        result
    }
}

/// `breakLongWord(word, width, tracker)`。
///
/// 把超宽 token 按字素硬断成多行：每个字素用 [`visible_width`] 计宽，放不下就收行。
/// 由于字素不可再拆，单个字素本身比 `width` 宽时会独占一行并**超出** `width`。
///
/// `tracker` 是进入本 token 时的样式状态；函数会就地处理 token 内的 ANSI 并推进它，
/// 返回后调用方继续用它处理后续 token。每次断行先输出 `get_line_end_reset()`（只关
/// 下划线与 OSC 8），新行行首再用 `get_active_codes()` 重开全部样式；最后一行不补 reset。
fn break_long_word(word: &str, width: usize, tracker: &mut AnsiCodeTracker) -> Vec<String> {
    #[derive(Debug)]
    enum Piece<'a> {
        Ansi(&'a str),
        Grapheme(&'a str),
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current_line = tracker.get_active_codes();
    let mut current_width = 0usize;

    // 先把 ANSI 与可见内容分开
    let mut pieces: Vec<Piece<'_>> = Vec::new();
    let mut i = 0usize;
    while i < word.len() {
        let length = ansi_code_length(word, i);
        if length > 0 {
            pieces.push(Piece::Ansi(&word[i..i + length]));
            i += length;
        } else {
            let mut end = i;
            while end < word.len() && ansi_code_length(word, end) == 0 {
                end += word[end..].chars().next().map_or(1, char::len_utf8);
            }
            for segment in word[i..end].graphemes(true) {
                pieces.push(Piece::Grapheme(segment));
            }
            i = end;
        }
    }

    for piece in pieces {
        match piece {
            Piece::Ansi(code) => {
                current_line.push_str(code);
                tracker.process(code);
            }
            Piece::Grapheme(grapheme) => {
                if grapheme.is_empty() {
                    continue;
                }
                let grapheme_w = visible_width(grapheme);
                // A wide grapheme can occupy a narrow row by itself. Only emit a row
                // before it if there is already visible content.
                if current_width + grapheme_w > width
                    && (current_width > 0
                        || (width == 0 && grapheme_w <= 1 && !current_line.is_empty()))
                {
                    let line_end_reset = tracker.get_line_end_reset();
                    if !line_end_reset.is_empty() {
                        current_line.push_str(&line_end_reset);
                    }
                    lines.push(std::mem::take(&mut current_line));
                    current_line = tracker.get_active_codes();
                    current_width = 0;
                }
                current_line.push_str(grapheme);
                current_width += grapheme_w;
            }
        }
    }

    if !current_line.is_empty() {
        lines.push(current_line);
    }

    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// `wrapTextWithAnsi(text, width)`：按词换行，保留 ANSI 与 OSC 8 状态（不做 padding）。
///
/// 先把输入按 `\r\n|\r|\n` 切成逻辑行（见 `split_lines_js`，尾随换行会留下一个空行），
/// 再逐行交给 `wrap_single_line`。逻辑行之间的 SGR/OSC 8 状态由 `AnsiCodeTracker`
/// 携带：第 n 行的样式前缀来自前面所有逻辑行扫描后的活动状态。返回至少一行
/// （空输入返回 `vec![String::new()]`）；不追加尾部 reset，也不做 padding。
pub fn wrap_text_with_ansi(text: &str, width: usize) -> Vec<String> {
    wrap_text(text, width, false)
}

/// Wrap display text while retaining soft-wrap boundaries for alternate-screen selection.
///
/// Custom components can use this when one logical line should copy as a single line even if
/// the terminal displays it on multiple rows. Outside alternate-screen rendering it behaves like
/// [`wrap_text_with_ansi`].
pub fn wrap_selectable_text(text: &str, width: usize) -> Vec<String> {
    wrap_text(text, width, crate::selection_metadata::capturing())
}

fn wrap_text(text: &str, width: usize, annotate: bool) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }

    // 先按换行符切行，再逐行换行；样式跨行携带
    let input_lines = split_lines_js(text);
    let mut result: Vec<String> = Vec::new();
    let mut tracker = AnsiCodeTracker::new();

    for input_line in input_lines {
        let prefix = if result.is_empty() {
            String::new()
        } else {
            tracker.get_active_codes()
        };
        let mut prefixed = prefix;
        prefixed.push_str(input_line);
        for wrapped_line in wrap_single_line(&prefixed, width, annotate) {
            result.push(wrapped_line);
        }
        update_tracker_from_text(input_line, &mut tracker);
    }

    if result.is_empty() {
        vec![String::new()]
    } else {
        result
    }
}

/// `text.split(/\r\n|\r|\n/)`。
///
/// 返回借自输入的切片，至少一个元素：空串得到 `[""]`；输入以换行结尾时最后一个元素
/// 是空串；`\r\n` 视为一个分隔符。`\r` 与 `\n` 之外没有其他行分隔符。
fn split_lines_js(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

#[cfg(test)]
mod path_wrap_tests {
    use super::*;

    #[test]
    fn wraps_path_at_separators_preserving_ansi_and_unicode() {
        let text = "前缀 \x1b[31m/home/alice/project/中文/file.jsonl\x1b[39m";
        let lines = wrap_text_with_ansi(text, 16);
        let visible: Vec<_> = lines
            .iter()
            .map(|line| strip_terminal_sequences(line))
            .collect();
        assert!(lines.iter().all(|line| visible_width(line) <= 16));
        assert_eq!(visible.concat(), "前缀 /home/alice/project/中文/file.jsonl");
        assert!(visible.iter().any(|line| line.contains("file.jsonl")));
        assert!(!visible.iter().any(|line| line.ends_with(".jso")));
        assert!(lines.iter().any(|line| line.contains("\x1b[31m")));
    }

    #[test]
    fn long_single_component_still_wraps_at_graphemes() {
        let text = "/one/abcdefghijklmnop/end";
        let lines = wrap_text_with_ansi(text, 8);
        assert_eq!(lines.concat(), text);
        assert!(lines.iter().all(|line| visible_width(line) <= 8));
        let windows = r"C:\alpha\bravo\report.jsonl";
        let lines = wrap_text_with_ansi(windows, 12);
        assert_eq!(lines.concat(), windows);
        assert!(lines.iter().all(|line| visible_width(line) <= 12));
    }
}
