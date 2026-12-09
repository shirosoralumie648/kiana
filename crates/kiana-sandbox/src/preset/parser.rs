use std::collections::BTreeSet;

use super::{SandboxTomlError, Tables, Value, invalid};

pub(super) struct Parser<'a> {
    remaining: &'a str,
    line: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn new(input: &'a str) -> Self {
        Self {
            remaining: input.trim_start_matches('\u{feff}'),
            line: 1,
        }
    }

    pub(super) fn tables(mut self) -> Result<Tables, SandboxTomlError> {
        let mut tables = Tables::new();
        let mut sections = BTreeSet::new();
        let mut section = String::new();
        while self.skip_trivia() {
            if self.consume('[') {
                section = self.section()?;
                if !sections.insert(section.clone()) {
                    return Err(self.error("duplicate table"));
                }
                tables.entry(section.clone()).or_default();
            } else {
                let components = self.dotted_key()?;
                let key = match components.as_slice() {
                    [key] => key.clone(),
                    [sandbox, key] if sandbox == "sandbox" && section.is_empty() => key.clone(),
                    _ => return Err(self.error("expected a sandbox policy key")),
                };
                self.expect('=')?;
                let value = self.value(0)?;
                let old = tables
                    .entry(section.clone())
                    .or_default()
                    .insert(key, value);
                if old.is_some() {
                    return Err(self.error("duplicate key"));
                }
            }
            self.skip_horizontal();
            if !self.remaining.is_empty() && !self.remaining.starts_with(['#', '\r', '\n']) {
                return Err(self.error("unexpected data at end of line"));
            }
        }
        Ok(tables)
    }

    fn section(&mut self) -> Result<String, SandboxTomlError> {
        let components = self.dotted_key()?;
        self.expect(']')?;
        match components.as_slice() {
            [sandbox] if sandbox == "sandbox" => Ok(String::new()),
            [presets, name] if presets == "presets" => self.preset_name(name),
            [sandbox, presets, name] if sandbox == "sandbox" && presets == "presets" => {
                self.preset_name(name)
            }
            _ => Err(self.error("expected [sandbox] or [presets.NAME]")),
        }
    }

    fn preset_name(&self, name: &str) -> Result<String, SandboxTomlError> {
        if matches!(
            name,
            "strict" | "read-only" | "offline" | "workspace" | "dev-packages"
        ) {
            return Err(self.error("built-in preset names are reserved"));
        }
        Ok(name.to_owned())
    }

    fn dotted_key(&mut self) -> Result<Vec<String>, SandboxTomlError> {
        let mut components = vec![self.key()?];
        while self.consume('.') {
            components.push(self.key()?);
        }
        Ok(components)
    }

    fn key(&mut self) -> Result<String, SandboxTomlError> {
        self.skip_horizontal();
        if let Some(quote @ ('"' | '\'')) = self.remaining.chars().next() {
            return self.string(quote);
        }
        let size = self
            .remaining
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            .count();
        if size == 0 {
            return Err(self.error("expected a key"));
        }
        let key = self.remaining[..size].to_owned();
        self.remaining = &self.remaining[size..];
        Ok(key)
    }

    fn value(&mut self, depth: usize) -> Result<Value, SandboxTomlError> {
        self.skip_horizontal();
        match self.remaining.chars().next() {
            Some(quote @ ('"' | '\'')) => Ok(Value::Text(self.string(quote)?)),
            Some('[') if depth < 2 => {
                self.next();
                let mut values = Vec::new();
                loop {
                    if !self.skip_trivia() {
                        return Err(self.error("unterminated array"));
                    }
                    if self.consume(']') {
                        return Ok(Value::List(values));
                    }
                    values.push(self.value(depth + 1)?);
                    self.skip_trivia();
                    if self.consume(']') {
                        return Ok(Value::List(values));
                    }
                    self.expect(',')?;
                }
            }
            _ => {
                for (name, value) in [("true", true), ("false", false)] {
                    if let Some(remaining) = self.remaining.strip_prefix(name) {
                        self.remaining = remaining;
                        return Ok(Value::Bool(value));
                    }
                }
                Err(self.error("expected a string, boolean, or array"))
            }
        }
    }

    fn string(&mut self, quote: char) -> Result<String, SandboxTomlError> {
        self.next();
        let mut output = String::new();
        while let Some(character) = self.next() {
            match character {
                end if end == quote => return Ok(output),
                '\\' if quote == '"' => {
                    let escaped = match self.next() {
                        Some('"') => '"',
                        Some('\\') => '\\',
                        Some('b') => '\u{0008}',
                        Some('t') => '\t',
                        Some('n') => '\n',
                        Some('f') => '\u{000c}',
                        Some('r') => '\r',
                        Some('u') => self.unicode_escape(4)?,
                        Some('U') => self.unicode_escape(8)?,
                        _ => return Err(self.error("invalid string escape")),
                    };
                    output.push(escaped);
                }
                control if control.is_ascii_control() && control != '\t' => {
                    return Err(self.error("control character in string"));
                }
                non_control => output.push(non_control),
            }
        }
        Err(self.error("unterminated string"))
    }

    fn unicode_escape(&mut self, width: usize) -> Result<char, SandboxTomlError> {
        let digits = self
            .remaining
            .get(..width)
            .ok_or_else(|| self.error("invalid Unicode escape"))?;
        let code = u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| self.error("invalid Unicode escape"))?;
        self.remaining = &self.remaining[width..];
        Ok(code)
    }

    fn skip_horizontal(&mut self) {
        self.remaining = self.remaining.trim_start_matches([' ', '\t']);
    }

    fn skip_trivia(&mut self) -> bool {
        loop {
            self.skip_horizontal();
            match self.remaining.chars().next() {
                Some('#') => {
                    self.remaining = self.remaining.split_once('\n').map_or("", |(_, tail)| {
                        self.line += 1;
                        tail
                    })
                }
                Some('\r' | '\n') => {
                    self.next();
                }
                _ => return !self.remaining.is_empty(),
            }
        }
    }

    fn consume(&mut self, character: char) -> bool {
        self.skip_horizontal();
        if self.remaining.starts_with(character) {
            self.next();
            return true;
        }
        false
    }

    fn expect(&mut self, character: char) -> Result<(), SandboxTomlError> {
        if self.consume(character) {
            return Ok(());
        }
        Err(self.error(format!("expected {character:?}")))
    }

    fn next(&mut self) -> Option<char> {
        let character = self.remaining.chars().next()?;
        self.remaining = &self.remaining[character.len_utf8()..];
        self.line += usize::from(character == '\n');
        Some(character)
    }

    fn error(&self, message: impl std::fmt::Display) -> SandboxTomlError {
        invalid(format!("line {}: {message}", self.line))
    }
}
