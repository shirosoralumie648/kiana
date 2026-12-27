//! 只覆盖导入所需子集的 TOML 解析器（表头、字符串、数字、布尔、数组、内联表）。
//!
//! 不支持数组表 `[[...]]`、日期时间等语法；遇到时返回带行号的错误，不猜测、不静默跳过。
//! 错误文案只包含行号和类别，不回显文件内容。

use std::fmt;

use serde_json::{Map, Number, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError {
    pub line: usize,
    pub message: String,
}

impl TomlError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "第 {} 行：{}", self.line, self.message)
    }
}

pub fn parse_toml(input: &str) -> Result<Value, TomlError> {
    let mut parser = Parser::new(input);
    parser.parse_document()
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl Parser {
    fn new(input: &str) -> Self {
        let mut chars: Vec<char> = input.chars().collect();
        if chars.first() == Some(&'\u{feff}') {
            chars.remove(0);
        }
        Self {
            chars,
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(index, ch)| self.peek_at(index) == Some(ch))
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
        }
        Some(ch)
    }

    fn skip_inline_ws(&mut self) {
        while matches!(self.peek(), Some(' ') | Some('\t') | Some('\r')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some('#') {
            while let Some(ch) = self.peek() {
                if ch == '\n' {
                    break;
                }
                self.bump();
            }
        }
    }

    fn skip_ws_and_comments(&mut self, allow_newlines: bool) {
        loop {
            match self.peek() {
                Some(' ') | Some('\t') | Some('\r') => {
                    self.bump();
                }
                Some('\n') if allow_newlines => {
                    self.bump();
                }
                Some('#') => self.skip_comment(),
                _ => break,
            }
        }
    }

    fn expect_line_end(&mut self) -> Result<(), TomlError> {
        self.skip_inline_ws();
        self.skip_comment();
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.bump();
                Ok(())
            }
            Some(_) => Err(TomlError::new(self.line, "行尾有多余内容")),
        }
    }

    fn parse_document(&mut self) -> Result<Value, TomlError> {
        let mut root = Value::Object(Map::new());
        let mut current: Vec<String> = Vec::new();
        loop {
            self.skip_ws_and_comments(true);
            if self.peek().is_none() {
                break;
            }
            if self.peek() == Some('[') {
                if self.starts_with("[[") {
                    return Err(TomlError::new(self.line, "不支持数组表语法"));
                }
                self.bump();
                let path = self.parse_key_path(']')?;
                if self.peek() != Some(']') {
                    return Err(TomlError::new(self.line, "表头缺少 ]"));
                }
                self.bump();
                self.expect_line_end()?;
                ensure_table(&mut root, &path, self.line)?;
                current = path;
            } else {
                let key = self.parse_key_path('=')?;
                if self.peek() != Some('=') {
                    return Err(TomlError::new(self.line, "键后缺少 ="));
                }
                self.bump();
                self.skip_inline_ws();
                let value = self.parse_value()?;
                self.expect_line_end()?;
                let mut full = current.clone();
                full.extend(key);
                insert_path(&mut root, &full, value, self.line)?;
            }
        }
        Ok(root)
    }

    fn parse_key_path(&mut self, delim: char) -> Result<Vec<String>, TomlError> {
        let mut parts = Vec::new();
        loop {
            self.skip_inline_ws();
            if self.peek() == Some(delim) {
                if parts.is_empty() {
                    return Err(TomlError::new(self.line, "缺少键名"));
                }
                break;
            }
            let segment = self.parse_key_segment(delim)?;
            parts.push(segment);
            self.skip_inline_ws();
            match self.peek() {
                Some('.') => {
                    self.bump();
                }
                Some(ch) if ch == delim => break,
                _ => return Err(TomlError::new(self.line, "键路径格式不正确")),
            }
        }
        Ok(parts)
    }

    fn parse_key_segment(&mut self, delim: char) -> Result<String, TomlError> {
        match self.peek() {
            Some('"') => self.parse_basic_string(),
            Some('\'') => self.parse_literal_string(),
            Some(_) => {
                let mut out = String::new();
                while let Some(ch) = self.peek() {
                    if ch == delim || ch == '.' || ch.is_whitespace() {
                        break;
                    }
                    if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
                        return Err(TomlError::new(self.line, "键名包含不支持的字符"));
                    }
                    out.push(ch);
                    self.bump();
                }
                if out.is_empty() {
                    return Err(TomlError::new(self.line, "缺少键名"));
                }
                Ok(out)
            }
            None => Err(TomlError::new(self.line, "缺少键名")),
        }
    }

    fn parse_value(&mut self) -> Result<Value, TomlError> {
        self.skip_inline_ws();
        match self.peek() {
            Some('"') => {
                if self.starts_with("\"\"\"") {
                    self.parse_multiline_basic_string()
                } else {
                    self.parse_basic_string().map(Value::String)
                }
            }
            Some('\'') => {
                if self.starts_with("'''") {
                    self.parse_multiline_literal_string()
                } else {
                    self.parse_literal_string().map(Value::String)
                }
            }
            Some('[') => self.parse_array(),
            Some('{') => self.parse_inline_table(),
            Some(_) => self.parse_bare_value(),
            None => Err(TomlError::new(self.line, "缺少值")),
        }
    }

    fn parse_basic_string(&mut self) -> Result<String, TomlError> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(out),
                Some('\\') => self.parse_escape(&mut out)?,
                Some('\n') | None => {
                    return Err(TomlError::new(self.line, "字符串没有结束引号"));
                }
                Some(ch) => out.push(ch),
            }
        }
    }

    fn parse_literal_string(&mut self) -> Result<String, TomlError> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('\'') => return Ok(out),
                Some('\n') | None => {
                    return Err(TomlError::new(self.line, "字符串没有结束引号"));
                }
                Some(ch) => out.push(ch),
            }
        }
    }

    fn parse_multiline_basic_string(&mut self) -> Result<Value, TomlError> {
        for _ in 0..3 {
            self.bump();
        }
        if self.peek() == Some('\n') {
            self.bump();
        } else if self.peek() == Some('\r') && self.peek_at(1) == Some('\n') {
            self.bump();
            self.bump();
        }
        let mut out = String::new();
        loop {
            if self.starts_with("\"\"\"") {
                for _ in 0..3 {
                    self.bump();
                }
                return Ok(Value::String(out));
            }
            match self.bump() {
                Some('\\') => {
                    if matches!(self.peek(), Some('\n') | Some('\r')) {
                        while matches!(
                            self.peek(),
                            Some(' ') | Some('\t') | Some('\r') | Some('\n')
                        ) {
                            self.bump();
                        }
                    } else {
                        self.parse_escape(&mut out)?;
                    }
                }
                Some(ch) => out.push(ch),
                None => return Err(TomlError::new(self.line, "多行字符串没有结束引号")),
            }
        }
    }

    fn parse_multiline_literal_string(&mut self) -> Result<Value, TomlError> {
        for _ in 0..3 {
            self.bump();
        }
        if self.peek() == Some('\n') {
            self.bump();
        } else if self.peek() == Some('\r') && self.peek_at(1) == Some('\n') {
            self.bump();
            self.bump();
        }
        let mut out = String::new();
        loop {
            if self.starts_with("'''") {
                for _ in 0..3 {
                    self.bump();
                }
                return Ok(Value::String(out));
            }
            match self.bump() {
                Some(ch) => out.push(ch),
                None => return Err(TomlError::new(self.line, "多行字符串没有结束引号")),
            }
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), TomlError> {
        match self.bump() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000c}'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('u') => {
                let ch = self.parse_hex_escape(4)?;
                out.push(ch);
            }
            Some('U') => {
                let ch = self.parse_hex_escape(8)?;
                out.push(ch);
            }
            Some('\n') => {
                while matches!(
                    self.peek(),
                    Some(' ') | Some('\t') | Some('\r') | Some('\n')
                ) {
                    self.bump();
                }
            }
            _ => return Err(TomlError::new(self.line, "不支持的字符串转义")),
        }
        Ok(())
    }

    fn parse_hex_escape(&mut self, digits: usize) -> Result<char, TomlError> {
        let mut text = String::with_capacity(digits);
        for _ in 0..digits {
            match self.bump() {
                Some(ch) if ch.is_ascii_hexdigit() => text.push(ch),
                _ => return Err(TomlError::new(self.line, "无效的 Unicode 转义")),
            }
        }
        let code = u32::from_str_radix(&text, 16)
            .map_err(|_| TomlError::new(self.line, "无效的 Unicode 转义"))?;
        char::from_u32(code).ok_or_else(|| TomlError::new(self.line, "无效的 Unicode 转义"))
    }

    fn parse_array(&mut self) -> Result<Value, TomlError> {
        self.bump();
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments(true);
            if self.peek() == Some(']') {
                self.bump();
                return Ok(Value::Array(items));
            }
            if self.peek().is_none() {
                return Err(TomlError::new(self.line, "数组没有结束的 ]"));
            }
            let value = self.parse_value()?;
            items.push(value);
            self.skip_ws_and_comments(true);
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some(']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                _ => return Err(TomlError::new(self.line, "数组元素之间缺少逗号或 ]")),
            }
        }
    }

    fn parse_inline_table(&mut self) -> Result<Value, TomlError> {
        self.bump();
        let mut map = Map::new();
        loop {
            self.skip_inline_ws();
            if self.peek() == Some('}') {
                self.bump();
                return Ok(Value::Object(map));
            }
            if matches!(self.peek(), Some('\n') | None) {
                return Err(TomlError::new(self.line, "内联表没有结束的 }"));
            }
            let key = self.parse_key_path('=')?;
            if self.peek() != Some('=') {
                return Err(TomlError::new(self.line, "内联表键后缺少 ="));
            }
            self.bump();
            self.skip_inline_ws();
            let value = self.parse_value()?;
            insert_into_map(&mut map, &key, value, self.line)?;
            self.skip_inline_ws();
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some('}') => {
                    self.bump();
                    return Ok(Value::Object(map));
                }
                _ => return Err(TomlError::new(self.line, "内联表缺少逗号或 }")),
            }
        }
    }

    fn parse_bare_value(&mut self) -> Result<Value, TomlError> {
        let mut token = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || matches!(ch, ',' | ']' | '}' | '#') {
                break;
            }
            token.push(ch);
            self.bump();
        }
        if token.is_empty() {
            return Err(TomlError::new(self.line, "缺少值"));
        }
        if token == "true" {
            return Ok(Value::Bool(true));
        }
        if token == "false" {
            return Ok(Value::Bool(false));
        }
        if token.contains(':') || (token.contains('-') && !token.starts_with('-')) {
            return Err(TomlError::new(self.line, "不支持的 TOML 日期或时间值"));
        }
        if let Ok(number) = token.parse::<i64>() {
            return Ok(Value::Number(Number::from(number)));
        }
        if token.contains('.') || token.contains('e') || token.contains('E') {
            if let Ok(number) = token.parse::<f64>() {
                if let Some(number) = Number::from_f64(number) {
                    return Ok(Value::Number(number));
                }
            }
        }
        Err(TomlError::new(self.line, "无法解析的 TOML 值"))
    }
}

fn ensure_table(root: &mut Value, path: &[String], line: usize) -> Result<(), TomlError> {
    let mut current = root;
    for segment in path {
        let Some(map) = current.as_object_mut() else {
            return Err(TomlError::new(line, "表路径与已有值冲突"));
        };
        let entry = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            return Err(TomlError::new(line, "表路径与已有值冲突"));
        }
        current = entry;
    }
    Ok(())
}

fn insert_path(
    root: &mut Value,
    path: &[String],
    value: Value,
    line: usize,
) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Err(TomlError::new(line, "缺少键名"));
    };
    let mut current = root;
    for segment in parents {
        let Some(map) = current.as_object_mut() else {
            return Err(TomlError::new(line, "键路径与已有值冲突"));
        };
        let entry = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            return Err(TomlError::new(line, "键路径与已有值冲突"));
        }
        current = entry;
    }
    let Some(map) = current.as_object_mut() else {
        return Err(TomlError::new(line, "键路径与已有值冲突"));
    };
    if map.contains_key(last) {
        return Err(TomlError::new(line, "重复的键"));
    }
    map.insert(last.clone(), value);
    Ok(())
}

fn insert_into_map(
    map: &mut Map<String, Value>,
    path: &[String],
    value: Value,
    line: usize,
) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Err(TomlError::new(line, "缺少键名"));
    };
    let mut current = map;
    for segment in parents {
        let entry = current
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(child) = entry.as_object_mut() else {
            return Err(TomlError::new(line, "键路径与已有值冲突"));
        };
        current = child;
    }
    if current.contains_key(last) {
        return Err(TomlError::new(line, "重复的键"));
    }
    current.insert(last.clone(), value);
    Ok(())
}
