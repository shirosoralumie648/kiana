//! 区分配置文件与模型输出的修复规则，严格解析调用方无需经过这些容错步骤。

use std::borrow::Cow;

use serde_json::Value;

use super::prefix::scan_escape;
use super::{ParseError, parse, parse_native};

mod edits;
mod llm;

use edits::Edits;

/// Remove a single UTF-8 byte order mark from the start of a decoded string.
pub fn strip_utf8_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Parse strict JSON syntax after removing an optional leading UTF-8 BOM.
///
/// JSON numbers use JavaScript precision. Error locations refer to the
/// original input, including the BOM.
pub fn parse_config_json(text: &str) -> Result<Value, ParseError> {
    let body = strip_utf8_bom(text);
    parse(body).map_err(|mut error| {
        if let Some(offset) = error
            .source_byte_offset(body)
            .filter(|_| body.len() < text.len())
        {
            error.remap_position(text, text.len() - body.len() + offset);
        }
        error
    })
}

/// Repair illegal string escapes and unescaped ASCII control characters.
///
/// This legacy lexical API always returns a string, even for incomplete or
/// otherwise invalid JSON. Use [`try_repair`] to validate the repaired document
/// or [`repair_cow`] to borrow lexically unchanged input.
pub fn repair(text: &str) -> Option<String> {
    Some(repair_cow(text).into_owned())
}

/// Repair JSON string literals, borrowing the entire input when unchanged.
///
/// Invalid and unfinished escapes are made literal by doubling the initial
/// backslash. Bytes outside strings are copied as written.
pub fn repair_cow(text: &str) -> Cow<'_, str> {
    repair_strings(text).into_text()
}

/// Repair and validate terminal LLM output, returning `None` if it is still invalid.
///
/// Valid JSON is returned byte for byte. See [`parse_llm_json`] for accepted repairs.
pub fn try_repair(text: &str) -> Option<String> {
    parse_repaired(text, parse, RepairProfile::Llm)
        .ok()
        .map(|(_, text)| text.into_owned())
}

/// Parse with JavaScript number precision, retrying with legacy string repairs.
///
/// A leading BOM is accepted. The [`ParseError::position`] refers to the original
/// text. The legacy error message remains compatible with the repaired-text
/// message of the TypeScript implementation.
pub fn parse_with_repair(text: &str) -> Result<Value, ParseError> {
    parse_repaired(text, parse, RepairProfile::Legacy).map(|(value, _)| value)
}

/// Parse with full `i64`/`u64` precision, retrying with string repairs as needed.
///
/// A leading BOM is accepted. Syntax errors are located in the original text.
pub fn parse_native_with_repair(text: &str) -> Result<Value, ParseError> {
    parse_repaired(text, parse_native, RepairProfile::Strings).map(|(value, _)| value)
}

/// Parse a complete LLM response using JavaScript number precision.
///
/// Supports an optional leading BOM, Markdown fences, line and block comments,
/// single-quoted strings, bare identifier keys, Python `True`/`False`/`None`,
/// and trailing commas. The repaired document must still be a single complete
/// JSON value. On failure, the location refers to the original response.
pub fn parse_llm_json(text: &str) -> Result<Value, ParseError> {
    parse_repaired(text, parse, RepairProfile::Llm).map(|(value, _)| value)
}

/// Parse a complete JSON value with terminal LLM repairs.
///
/// See [`parse_llm_json`] for supported syntax extensions.
pub fn parse_with_terminal_repair(text: &str) -> Result<Value, ParseError> {
    parse_llm_json(text)
}

#[derive(Clone, Copy)]
enum RepairProfile {
    Legacy,
    Strings,
    Llm,
}

fn parse_repaired(
    source: &str,
    parser: fn(&str) -> Result<Value, ParseError>,
    profile: RepairProfile,
) -> Result<(Value, Cow<'_, str>), ParseError> {
    let text = strip_utf8_bom(source);
    let (fence_offset, body) = match profile {
        RepairProfile::Llm => llm::markdown_body(text).unwrap_or((0, text)),
        RepairProfile::Legacy | RepairProfile::Strings => (0, text),
    };
    let body_offset = source.len() - text.len() + fence_offset;
    let first = match parser(body) {
        Ok(value) => return Ok((value, Cow::Borrowed(body))),
        Err(error) => error,
    };
    let repaired = match profile {
        RepairProfile::Llm => llm::repair_body(body),
        RepairProfile::Legacy | RepairProfile::Strings => repair_strings(body),
    };
    let error = if repaired.changed() {
        match parser(repaired.as_str()) {
            Ok(value) => return Ok((value, repaired.into_text())),
            Err(error) => error,
        }
    } else {
        first
    };
    Err(original_error(
        error,
        source,
        body_offset,
        &repaired,
        profile,
    ))
}

fn original_error(
    mut error: ParseError,
    source: &str,
    body_offset: usize,
    repaired: &Edits<'_>,
    profile: RepairProfile,
) -> ParseError {
    if (body_offset != 0 || repaired.changed())
        && let Some(offset) = error.source_byte_offset(repaired.as_str())
    {
        let legacy =
            matches!(profile, RepairProfile::Legacy).then(|| std::mem::take(&mut error.message));
        error.remap_position(source, body_offset + repaired.source_offset(offset));
        if let Some(message) = legacy {
            error.message = message;
        }
    }
    error
}

fn repair_strings(text: &str) -> Edits<'_> {
    let mut repair = Repair {
        text,
        edits: Edits::new(text),
    };
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'"' {
            index = repair.scan_string(index, b'"', false);
        } else {
            index += 1;
        }
    }
    repair.edits.finish()
}

struct Repair<'a> {
    text: &'a str,
    edits: Edits<'a>,
}

impl Repair<'_> {
    fn scan_string(&mut self, start: usize, quote: u8, llm: bool) -> usize {
        let bytes = self.text.as_bytes();
        let single_quoted = quote == b'\'';
        if single_quoted {
            self.edits.replace(start..start + 1, "\"");
        }
        let mut index = start + 1;
        while let Some(&byte) = bytes.get(index) {
            match byte {
                found if found == quote => {
                    if single_quoted {
                        self.edits.replace(index..index + 1, "\"");
                    }
                    return index + 1;
                }
                b'"' => self.edits.replace(index..index + 1, "\\\""),
                b'\\' => index += self.escape_width(index, llm, single_quoted),
                0..=0x1f => self.escape_control(index, byte),
                _ => {}
            }
            index += 1;
        }
        index
    }

    fn escape_width(&mut self, index: usize, llm: bool, single_quoted: bool) -> usize {
        let following = &self.text.as_bytes()[index + 1..];
        if llm && following.starts_with(b"'") {
            self.edits.replace(index..index + 2, "'");
            return 1;
        }
        if single_quoted && let Some(width) = self.single_quote_escape(index, following) {
            return width;
        }
        match scan_escape(following) {
            Ok(width) => width,
            Err(_) => {
                self.edits.replace(index..index + 1, "\\\\");
                0
            }
        }
    }

    fn single_quote_escape(&mut self, index: usize, following: &[u8]) -> Option<usize> {
        let (width, replacement) = match following {
            [b'x', high, low, ..] if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                let hex = [b'\\', b'u', b'0', b'0', *high, *low];
                self.edits.replace(
                    index..index + 4,
                    std::str::from_utf8(&hex).expect("ASCII escape"),
                );
                return Some(3);
            }
            [b'0', rest @ ..] if rest.first().is_none_or(|byte| !byte.is_ascii_digit()) => {
                (1, "\\u0000")
            }
            [b'v', ..] => (1, "\\u000b"),
            [b'\r', b'\n', ..] => (2, ""),
            [b'\r' | b'\n', ..] => (1, ""),
            [0xe2, 0x80, 0xa8 | 0xa9, ..] => (3, ""),
            _ => return None,
        };
        self.edits.replace(index..index + 1 + width, replacement);
        Some(width)
    }

    fn escape_control(&mut self, index: usize, byte: u8) {
        let short = match byte {
            b'\x08' => "\\b",
            b'\x0c' => "\\f",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            _ => {
                let hex = b"0123456789abcdef";
                let escaped = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    hex[usize::from(byte >> 4)],
                    hex[usize::from(byte & 0xf)],
                ];
                self.edits.replace(
                    index..index + 1,
                    std::str::from_utf8(&escaped).expect("ASCII escape"),
                );
                return;
            }
        };
        self.edits.replace(index..index + 1, short);
    }
}
