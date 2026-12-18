//! 处理模型输出里常见的 Markdown 围栏和非标准标识符，供显式选择宽松解析的入口使用。

use super::super::prefix::is_whitespace;
use super::{Edits, Repair};

pub(super) fn markdown_body(text: &str) -> Option<(usize, &str)> {
    let trimmed = text.trim_ascii();
    let (opening, rest) = trimmed.split_at(trimmed.find(['\r', '\n'])?);
    let remainder = rest.strip_prefix("\r\n").unwrap_or(&rest[1..]);
    let marker @ (b'`' | b'~') = *opening.as_bytes().first()? else {
        return None;
    };
    let fence_width = opening.bytes().take_while(|&byte| byte == marker).count();
    let language = opening[fence_width..].trim_ascii();
    if fence_width < 3
        || !(language.is_empty()
            || language.eq_ignore_ascii_case("json")
            || language.eq_ignore_ascii_case("json5"))
    {
        return None;
    }
    let closing_start = remainder
        .rfind(['\r', '\n'])
        .map_or(0, |newline| newline + 1);
    let closing = remainder[closing_start..].trim_ascii();
    if closing.len() < fence_width || !closing.bytes().all(|byte| byte == marker) {
        return None;
    }
    let opening_start = text.len() - text.trim_ascii_start().len();
    let body_start = opening_start + trimmed.len() - remainder.len();
    Some((body_start, &remainder[..closing_start]))
}

pub(super) fn repair_body(text: &str) -> Edits<'_> {
    let mut repair = Repair {
        text,
        edits: Edits::new(text),
    };
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut previous = None;
    while let Some(&byte) = bytes.get(index) {
        if is_whitespace(byte) {
            index += 1;
            continue;
        }
        match comment(bytes, index) {
            Comment::Complete(end) => {
                // A separator prevents a comment between two tokens from joining them.
                repair.edits.replace(index..end, " ");
                index = end;
                continue;
            }
            Comment::Unclosed => break,
            Comment::Absent => {}
        }
        match byte {
            b'"' | b'\'' => index = repair.scan_string(index, byte, true),
            b',' => {
                if previous.is_some_and(|byte| !matches!(byte, b'{' | b'[' | b':' | b','))
                    && matches!(bytes.get(after_trivia(bytes, index + 1)), Some(b'}' | b']'))
                {
                    repair.edits.replace(index..index + 1, "");
                }
                index += 1;
            }
            _ => index = repair_identifier(&mut repair, index),
        }
        previous = Some(byte);
    }
    repair.edits.finish()
}

fn repair_identifier(repair: &mut Repair<'_>, start: usize) -> usize {
    let text = &repair.text[start..];
    let Some(width) = identifier_width(text) else {
        return start + text.chars().next().expect("text is nonempty").len_utf8();
    };
    let end = start + width;
    let bytes = repair.text.as_bytes();
    if bytes.get(after_trivia(bytes, end)) == Some(&b':') {
        repair.edits.replace(start..start, "\"");
        repair.edits.replace(end..end, "\"");
    } else {
        let replacement = match &text[..width] {
            "True" => "true",
            "False" => "false",
            "None" => "null",
            _ => return end,
        };
        repair.edits.replace(start..end, replacement);
    }
    end
}

fn identifier_width(text: &str) -> Option<usize> {
    let (first, mut width) = identifier_char(text)?;
    if !identifier_start(first) {
        return None;
    }
    while let Some((next, next_width)) = identifier_char(&text[width..]) {
        if !identifier_start(next) && !next.is_numeric() && !matches!(next, '\u{200c}' | '\u{200d}')
        {
            break;
        }
        width += next_width;
    }
    Some(width)
}

fn identifier_start(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch, '_' | '$')
}

fn identifier_char(text: &str) -> Option<(char, usize)> {
    if let Some(digits) = text.strip_prefix("\\u") {
        let digits = digits.get(..4)?;
        let point = u32::from_str_radix(digits, 16).ok()?;
        return Some((char::from_u32(point)?, 6));
    }
    text.chars().next().map(|ch| (ch, ch.len_utf8()))
}

enum Comment {
    Absent,
    Complete(usize),
    Unclosed,
}

fn comment(bytes: &[u8], index: usize) -> Comment {
    let tail = &bytes[index..];
    if let Some(rest) = tail.strip_prefix(b"//") {
        let length = rest
            .iter()
            .position(|&byte| matches!(byte, b'\r' | b'\n'))
            .unwrap_or(rest.len());
        Comment::Complete(index + 2 + length)
    } else if let Some(rest) = tail.strip_prefix(b"/*") {
        match rest.windows(2).position(|pair| pair == b"*/") {
            Some(length) => Comment::Complete(index + 4 + length),
            None => Comment::Unclosed,
        }
    } else {
        Comment::Absent
    }
}

fn after_trivia(bytes: &[u8], mut index: usize) -> usize {
    while let Some(&byte) = bytes.get(index) {
        if is_whitespace(byte) {
            index += 1;
        } else if let Comment::Complete(end) = comment(bytes, index) {
            index = end;
        } else {
            break;
        }
    }
    index
}
