//! models.json 错误文本的行列定位：解析错误补位置，schema 错误按原始 JSONC 文本定位。

use std::collections::HashMap;

use super::{LOAD_ERROR_PREFIX, PARSE_ERROR_PREFIX, SCHEMA_ERROR_PREFIX};

/// 从 models.json 的错误文本中取出主文件加载错误（解析/schema/读取），并补上行列。
///
/// `ModelRuntime::get_error` 会把多个诊断用空行拼在一起。用户先要知道主文件坏了、坏在
/// 哪一行，而不是被引导去登录。没有主文件错误时返回 `None`。
pub fn primary_models_json_error(error: &str) -> Option<String> {
    let start = [LOAD_ERROR_PREFIX, PARSE_ERROR_PREFIX, SCHEMA_ERROR_PREFIX]
        .into_iter()
        .filter_map(|prefix| error.find(prefix))
        .min()?;
    Some(format_models_error_with_location(&error[start..]))
}

/// 给 models.json schema 错误里的字段路径补上 `(line L column C)`。
///
/// 路径定位基于原始 JSONC 文本（注释和尾逗号不改变行号）。找不到路径时逐级回退到
/// 最近的父节点；解析器本身失败时原样返回，避免掩盖已有错误。
pub fn format_models_error_with_location(error: &str) -> String {
    let lines: Vec<&str> = error.lines().collect();
    let mut output = Vec::with_capacity(lines.len());
    let mut sources: HashMap<String, Option<String>> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(rest) = line.strip_prefix("  - ")
            && !line.contains("(line ")
            && let Some((path, _message)) = rest.split_once(": ")
            && !path.chars().any(|ch| matches!(ch, '[' | ']' | '"' | '\\'))
            && let Some(file) = find_following_file(&lines, index)
        {
            let source = sources.entry(file.to_owned()).or_insert_with(|| {
                std::fs::read(file)
                    .ok()
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            });
            if let Some(source) = source.as_deref()
                && let Some((line_number, column)) = locate_models_json_path(source, path)
            {
                output.push(format!("{line} (line {line_number} column {column})"));
                continue;
            }
        }
        output.push((*line).to_owned());
    }
    output.join("\n")
}

/// 找 schema 错误块后面的 `File: <path>` 行。
fn find_following_file<'a>(lines: &'a [&'a str], start: usize) -> Option<&'a str> {
    for line in &lines[start + 1..] {
        if let Some(file) = line.strip_prefix("File: ") {
            return Some(file);
        }
        if !line.starts_with("  - ") && !line.is_empty() {
            return None;
        }
    }
    None
}

/// 在原始 models.json 文本里定位点分路径（如 `providers.demo.models.0.id`）的 1-based 行列。
///
/// 根路径写作空串或 `root`。返回的是键名（对象成员）或元素起点（数组）的位置；缺失的
/// 属性回退到最近的父节点。
pub fn locate_models_json_path(source: &str, path: &str) -> Option<(usize, usize)> {
    let mut locator = JsonLocator::new(source);
    let mut positions = HashMap::new();
    if !locator.parse_document(&mut positions) {
        return None;
    }
    let normalized = if path == "root" { "" } else { path };
    let mut candidate = normalized.to_owned();
    loop {
        if let Some(position) = positions.get(&candidate) {
            return Some(*position);
        }
        if candidate.is_empty() {
            return positions.get("").copied().or(Some((1, 1)));
        }
        match candidate.rfind('.') {
            Some(index) => candidate.truncate(index),
            None => candidate.clear(),
        }
    }
}

struct JsonLocator {
    chars: Vec<(usize, char)>,
    index: usize,
    line: usize,
    column: usize,
}

impl JsonLocator {
    fn new(source: &str) -> Self {
        let chars = source
            .char_indices()
            .filter(|(byte, ch)| !(*byte == 0 && *ch == '\u{feff}'))
            .collect();
        Self {
            chars,
            index: 0,
            line: 1,
            column: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.index).map(|(_, ch)| *ch)
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.index += 1;
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += ch.len_utf16();
        }
        Some(ch)
    }

    fn position(&self) -> (usize, usize) {
        (self.line, self.column)
    }

    fn skip_space_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(ch) if ch.is_whitespace() => {
                    self.bump();
                }
                Some('/')
                    if self
                        .chars
                        .get(self.index + 1)
                        .is_some_and(|(_, ch)| *ch == '/') =>
                {
                    while let Some(ch) = self.bump() {
                        if ch == '\n' {
                            break;
                        }
                    }
                }
                Some('/')
                    if self
                        .chars
                        .get(self.index + 1)
                        .is_some_and(|(_, ch)| *ch == '*') =>
                {
                    self.bump();
                    self.bump();
                    while let Some(ch) = self.bump() {
                        if ch == '*' && self.peek() == Some('/') {
                            self.bump();
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_document(&mut self, positions: &mut HashMap<String, (usize, usize)>) -> bool {
        self.skip_space_and_comments();
        if self.peek().is_none() {
            return false;
        }
        self.parse_value("", positions, 0)
    }

    fn parse_value(
        &mut self,
        path: &str,
        positions: &mut HashMap<String, (usize, usize)>,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        self.skip_space_and_comments();
        let Some(ch) = self.peek() else {
            return false;
        };
        let start = self.position();
        positions.entry(path.to_owned()).or_insert(start);
        match ch {
            '{' => {
                self.bump();
                loop {
                    self.skip_space_and_comments();
                    match self.peek() {
                        Some('}') => {
                            self.bump();
                            return true;
                        }
                        Some('"') => {}
                        _ => return false,
                    }
                    let key_position = self.position();
                    let Some(key) = self.parse_string() else {
                        return false;
                    };
                    self.skip_space_and_comments();
                    if self.peek() != Some(':') {
                        return false;
                    }
                    self.bump();
                    let child_path = if path.is_empty() {
                        key
                    } else {
                        format!("{path}.{key}")
                    };
                    positions.entry(child_path.clone()).or_insert(key_position);
                    if !self.parse_value(&child_path, positions, depth + 1) {
                        return false;
                    }
                    self.skip_space_and_comments();
                    match self.peek() {
                        Some(',') => {
                            self.bump();
                        }
                        Some('}') => {
                            self.bump();
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
            '[' => {
                self.bump();
                let mut element = 0usize;
                loop {
                    self.skip_space_and_comments();
                    match self.peek() {
                        Some(']') => {
                            self.bump();
                            return true;
                        }
                        None => return false,
                        _ => {}
                    }
                    let child_path = if path.is_empty() {
                        element.to_string()
                    } else {
                        format!("{path}.{element}")
                    };
                    positions
                        .entry(child_path.clone())
                        .or_insert(self.position());
                    if !self.parse_value(&child_path, positions, depth + 1) {
                        return false;
                    }
                    element += 1;
                    self.skip_space_and_comments();
                    match self.peek() {
                        Some(',') => {
                            self.bump();
                        }
                        Some(']') => {
                            self.bump();
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
            '"' => self.parse_string().is_some(),
            _ => {
                let mut consumed = false;
                while let Some(ch) = self.peek() {
                    if ch.is_whitespace() || matches!(ch, ',' | '}' | ']') || ch == '/' {
                        break;
                    }
                    self.bump();
                    consumed = true;
                }
                consumed
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek() != Some('"') {
            return None;
        }
        self.bump();
        let mut value = String::new();
        loop {
            let ch = self.bump()?;
            match ch {
                '"' => return Some(value),
                '\\' => {
                    let escaped = self.bump()?;
                    match escaped {
                        '"' => value.push('"'),
                        '\\' => value.push('\\'),
                        '/' => value.push('/'),
                        'b' => value.push('\u{0008}'),
                        'f' => value.push('\u{000c}'),
                        'n' => value.push('\n'),
                        'r' => value.push('\r'),
                        't' => value.push('\t'),
                        'u' => {
                            let mut code = 0u32;
                            for _ in 0..4 {
                                let digit = self.bump()?.to_digit(16)?;
                                code = code * 16 + digit;
                            }
                            value.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        other => value.push(other),
                    }
                }
                other => value.push(other),
            }
        }
    }
}
