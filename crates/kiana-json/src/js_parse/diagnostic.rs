//! 保存解析错误及其位置，将解析器看到的偏移映射回调用方提供的原始文本。

use std::fmt;

use serde_json::Value;

use super::{parse, parse_config_json};

/// 保持 V8 文本兼容的解析错误。展示给用户时可用 [`Self::diagnostic`] 取得结构化诊断。
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{}", self.display_message())]
pub struct ParseError {
    /// 兼容文本，可能包含原文。修复入口保留既有文案时，以 `position` 为准。
    pub message: String,
    /// 原文中的 1-based 行号与 UTF-16 列号。手工构造的错误可以没有位置。
    pub position: Option<(usize, usize)>,
}

impl ParseError {
    fn display_message(&self) -> &str {
        if self.position == Some((1, 1)) && self.message.starts_with("Unexpected token '\u{feff}',")
        {
            return JsonDiagnosticKind::LeadingBom.summary();
        }
        &self.message
    }

    /// 构造一条没有位置信息的错误。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            position: None,
        }
    }

    pub(super) fn located(message: impl Into<String>, source: &str, pos: usize) -> Self {
        Self {
            message: message.into(),
            position: Some(file_location(source, pos)),
        }
    }

    pub(super) fn at_position(prefix: impl fmt::Display, source: &str, pos: usize) -> Self {
        let (line, column) = file_location(source, pos);
        Self {
            message: format!("{prefix} at position {pos} (line {line} column {column})"),
            position: Some((line, column)),
        }
    }

    /// 使用得到此错误时传给解析入口的原始文本生成诊断。
    pub fn diagnostic(&self, source: &str) -> JsonDiagnostic {
        let (line, column) = self.position.unwrap_or((1, 1));
        let (line_start, excerpt) = source_line(source, line).unwrap_or((source.len(), ""));
        let byte_in_line = column_byte(excerpt, column);
        let kind = JsonDiagnosticKind::classify(&self.message, source, line_start + byte_in_line);
        JsonDiagnostic {
            kind,
            line,
            column,
            excerpt: excerpt.to_owned(),
            byte_in_line,
        }
    }

    pub(super) fn source_byte_offset(&self, source: &str) -> Option<usize> {
        let (line, column) = self.position?;
        let (start, excerpt) = source_line(source, line)?;
        Some(start + column_byte(excerpt, column))
    }

    pub(super) fn source_utf16_offset(&self, source: &str) -> Option<usize> {
        let (line, column) = self.position?;
        let (start, _) = source_line(source, line)?;
        Some(source[..start].encode_utf16().count() + column.saturating_sub(1))
    }

    pub(super) fn remap_position(&mut self, source: &str, byte_offset: usize) {
        let pos = source[..byte_offset].encode_utf16().count();
        let (line, column) = file_location(source, pos);
        self.position = Some((line, column));
        if self.message.ends_with(')')
            && let Some((prefix, _)) = self.message.rsplit_once(" at position ")
        {
            self.message = format!("{prefix} at position {pos} (line {line} column {column})");
        }
    }
}

/// 稳定的诊断分类。用户摘要只使用固定文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JsonDiagnosticKind {
    /// 输入以 UTF-8 BOM 开头。配置入口会先剥掉 BOM，普通 JSON 入口则报这个错。
    LeadingBom,
    /// 输入只有空白字符，没有任何 JSON 值。
    EmptyInput,
    /// JSON 值还没结束输入就到了末尾。
    UnexpectedEnd,
    /// 没有更具体分类时的兜底：输入不符合 JSON 语法。
    UnexpectedToken,
    /// `}` 或 `]` 前面多了逗号，严格 JSON 不允许。
    TrailingComma,
    /// 输入里出现 `//` 或 `/*` 注释，严格 JSON 不允许。
    CommentNotAllowed,
    /// 字符串或属性名用了单引号，JSON 只接受双引号。
    SingleQuotedString,
    /// 对象里该出现双引号属性名的位置出现了别的字符。
    ExpectedPropertyName,
    /// 属性名后面少了冒号。
    MissingColon,
    /// 一个值后面既没有逗号也没有闭合符。
    MissingCommaOrCloser,
    /// 合法 JSON 值之后还有多余字符。
    TrailingCharacters,
    /// 数字写法不合法，或超出有限浮点数范围。
    InvalidNumber,
    /// 字符串里出现了非法的反斜杠转义。
    InvalidStringEscape,
    /// 字符串里有未转义的控制字符，JSON 要求转义。
    UnescapedControlCharacter,
    /// 字符串一直没等到闭合的双引号。
    UnterminatedString,
    /// 数组或对象嵌套层数超过上限，避免递归解析爆栈。
    NestingLimit,
}

impl JsonDiagnosticKind {
    fn classify(message: &str, source: &str, offset: usize) -> Self {
        let tail = &source[offset..];
        if offset == 0 && tail.starts_with('\u{feff}') {
            return Self::LeadingBom;
        }
        if message.starts_with("Bad escaped character") || message.starts_with("Bad Unicode escape")
        {
            return Self::InvalidStringEscape;
        }
        if message.starts_with("Bad control character") {
            return Self::UnescapedControlCharacter;
        }
        if message.starts_with("Unterminated string") {
            return Self::UnterminatedString;
        }
        if message == "JSON nesting limit exceeded" {
            return Self::NestingLimit;
        }
        if message == "Unexpected end of JSON input" {
            return if source
                .trim_matches([' ', '\t', '\r', '\n', '\u{feff}'])
                .is_empty()
            {
                Self::EmptyInput
            } else {
                Self::UnexpectedEnd
            };
        }
        if tail.starts_with("//") || tail.starts_with("/*") {
            return Self::CommentNotAllowed;
        }
        if tail.starts_with('\'') {
            return Self::SingleQuotedString;
        }
        if ((tail.starts_with(']') && message.starts_with("Unexpected token"))
            || (tail.starts_with('}')
                && message.starts_with("Expected double-quoted property name")))
            && source[..offset]
                .trim_end_matches([' ', '\t', '\r', '\n'])
                .ends_with(',')
        {
            return Self::TrailingComma;
        }
        for (prefix, kind) in [
            ("Expected ':'", Self::MissingColon),
            ("Expected ','", Self::MissingCommaOrCloser),
            ("Expected property name", Self::ExpectedPropertyName),
            (
                "Expected double-quoted property name",
                Self::ExpectedPropertyName,
            ),
            ("Unexpected non-whitespace", Self::TrailingCharacters),
            ("No number after minus sign", Self::InvalidNumber),
            ("Unterminated fractional number", Self::InvalidNumber),
            ("Exponent part is missing a number", Self::InvalidNumber),
            ("Number is outside the finite range", Self::InvalidNumber),
        ] {
            if message.starts_with(prefix) {
                return kind;
            }
        }
        Self::UnexpectedToken
    }

    /// 不含输入内容的分类说明和修复提示。
    pub fn summary(self) -> &'static str {
        match self {
            Self::LeadingBom => "Leading UTF-8 BOM (U+FEFF). Save the file as UTF-8 without a BOM.",
            Self::EmptyInput => "JSON input is empty.",
            Self::UnexpectedEnd => "Unexpected end of JSON input.",
            Self::UnexpectedToken => "Unexpected token.",
            Self::TrailingComma => "Remove the trailing comma.",
            Self::CommentNotAllowed => "Strict JSON does not allow comments.",
            Self::SingleQuotedString => "Use double quotes for strings and property names.",
            Self::ExpectedPropertyName => "Expected a double-quoted property name.",
            Self::MissingColon => "Expected a colon after the property name.",
            Self::MissingCommaOrCloser => "Expected a comma or a closing delimiter.",
            Self::TrailingCharacters => "Unexpected characters after the JSON value.",
            Self::InvalidNumber => "Invalid or out-of-range JSON number.",
            Self::InvalidStringEscape => "Invalid escape sequence in the string.",
            Self::UnescapedControlCharacter => "Escape the control character in the string.",
            Self::UnterminatedString => "Expected a closing double quote for the string.",
            Self::NestingLimit => "JSON nesting limit exceeded.",
        }
    }
}

/// 面向配置或 CLI 用户的解析诊断。`Display` 和 `Debug` 默认隐去原文。
#[derive(Clone, PartialEq, Eq)]
pub struct JsonDiagnostic {
    /// 诊断分类，决定 `summary` 的固定文案和脱敏输出。
    pub kind: JsonDiagnosticKind,
    /// 从 1 开始的原文行号。
    pub line: usize,
    /// 从 1 开始、以 UTF-16 计数的原文列号。
    pub column: usize,
    excerpt: String,
    byte_in_line: usize,
}

impl JsonDiagnostic {
    /// 返回出错行原文。该行可能包含密钥等敏感值。
    pub fn excerpt(&self) -> &str {
        &self.excerpt
    }

    /// 脱敏时只输出分类、精确坐标和隐去原文的标记。
    pub fn format_user_error(&self, redact: bool) -> String {
        let header = format!("JSON {}:{} {}", self.line, self.column, self.kind.summary());
        let gutter = " ".repeat(self.line.to_string().len());
        if redact {
            return format!("{header}\n{} | [source redacted]\n{gutter} | ^", self.line);
        }
        let line = visible_text(&self.excerpt);
        let prefix = caret_indent(&visible_text(&self.excerpt[..self.byte_in_line]));
        format!("{header}\n{} | {line}\n{gutter} | {prefix}^", self.line)
    }
}

impl fmt::Display for JsonDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.format_user_error(true))
    }
}

impl fmt::Debug for JsonDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JsonDiagnostic")
            .field("kind", &self.kind)
            .field("line", &self.line)
            .field("column", &self.column)
            .finish_non_exhaustive()
    }
}

impl std::error::Error for JsonDiagnostic {}

/// 严格按 JS 语义解析，失败时提供面向用户的结构化诊断。
pub fn parse_diagnostic(text: &str) -> Result<Value, JsonDiagnostic> {
    parse(text).map_err(|error| error.diagnostic(text))
}

/// 解析配置用 JSON，自动剥离开头的 UTF-8 BOM，诊断仍定位到原文。
pub fn parse_config_json_diagnostic(text: &str) -> Result<Value, JsonDiagnostic> {
    parse_config_json(text).map_err(|error| error.diagnostic(text))
}

fn visible_text(text: &str) -> String {
    let mut visible = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{feff}' => visible.push_str("<U+FEFF UTF-8 BOM>"),
            '\t' => visible.push(ch),
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => visible.extend(ch.escape_unicode()),
            ch if ch.is_control() => visible.extend(ch.escape_unicode()),
            ch => visible.push(ch),
        }
    }
    visible
}

fn caret_indent(visible_prefix: &str) -> String {
    let mut indent = String::with_capacity(visible_prefix.len());
    for ch in visible_prefix.chars() {
        match ch {
            '\t' => indent.push('\t'),
            '\u{0300}'..='\u{036f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' => {}
            // Common double-width glyphs. The header always uses source coordinates.
            '\u{1100}'..='\u{115f}'
            | '\u{2e80}'..='\u{a4cf}'
            | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff01}'..='\u{ff60}'
            | '\u{ffe0}'..='\u{ffe6}'
            | '\u{1f300}'..='\u{1faff}'
            | '\u{20000}'..='\u{3fffd}' => indent.push_str("  "),
            _ => indent.push(' '),
        }
    }
    indent
}

fn source_line(mut source: &str, line: usize) -> Option<(usize, &str)> {
    let mut start = 0;
    for _ in 1..line {
        let end = source.find(['\r', '\n'])?;
        let tail = &source[end..];
        let next = end + if tail.starts_with("\r\n") { 2 } else { 1 };
        start += next;
        source = &source[next..];
    }
    let end = source.find(['\r', '\n']).unwrap_or(source.len());
    Some((start, &source[..end]))
}

fn column_byte(line: &str, column: usize) -> usize {
    let mut remaining = column.saturating_sub(1);
    for (byte, ch) in line.char_indices() {
        if let Some(next) = remaining.checked_sub(ch.len_utf16()) {
            remaining = next;
        } else {
            return byte;
        }
    }
    line.len()
}

/// V8 的 0-based UTF-16 偏移换算为 1-based 行列。CRLF 算作一个换行。
pub(super) fn file_location(source: &str, pos: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    let mut previous_cr = false;
    for unit in source.encode_utf16().take(pos) {
        match unit {
            13 => {
                line += 1;
                column = 1;
            }
            10 if previous_cr => {}
            10 => {
                line += 1;
                column = 1;
            }
            _ => column += 1,
        }
        previous_cr = unit == 13;
    }
    (line, column)
}
