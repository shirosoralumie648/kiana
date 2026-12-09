//! ECMAScript `Pattern[u]` 语法校验（只判语法，不执行）。
//!
//! 规则来源：ECMA-262 §22.2.1（`Pattern`、`ClassRanges`、`Quantifier`、
//! `RegExpIdentifierName`）与 V8 的 `u` 模式错误分类；对每个测试向量用 Node 的
//! `new RegExp(value, "u")` 生成黄金结果（`tests/fixtures/utils/js_regex.json`）。

use std::collections::HashSet;

use super::unicode_properties::is_valid_unicode_property;

pub(super) fn is_valid_u_pattern(pattern: &str) -> bool {
    let mut validator = Validator {
        chars: pattern.chars().collect(),
        pos: 0,
        group_count: 0,
        max_backref: 0,
        names: HashSet::new(),
        named_refs: Vec::new(),
    };
    validator.parse_disjunction(false)
        && validator.pos == validator.chars.len()
        && validator.max_backref <= validator.group_count
        && validator
            .named_refs
            .iter()
            .all(|name| validator.names.contains(name))
}

/// 一个字符类原子：普通码点，或 `\d`/`\p{..}` 这类集合（不能作范围端点）。
///
/// 用码点（而非 [`char`]）表示，因为 u 模式允许 `\uD800` 这类代理项码点作类原子。
enum ClassAtom {
    Char(u32),
    Set,
}

struct Validator {
    chars: Vec<char>,
    pos: usize,
    group_count: u32,
    max_backref: u32,
    names: HashSet<String>,
    named_refs: Vec<String>,
}

impl Validator {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_disjunction(&mut self, in_group: bool) -> bool {
        loop {
            if !self.parse_alternative(in_group) {
                return false;
            }
            if self.peek() == Some('|') {
                self.pos += 1;
                continue;
            }
            return true;
        }
    }

    fn parse_alternative(&mut self, in_group: bool) -> bool {
        loop {
            match self.peek() {
                None => return true,
                Some('|') => return true,
                Some(')') => return in_group,
                Some(_) => {
                    if !self.parse_term() {
                        return false;
                    }
                }
            }
        }
    }

    fn parse_term(&mut self) -> bool {
        if self.parse_assertion() {
            return true;
        }
        if !self.parse_atom() {
            return false;
        }
        let Some(ch) = self.peek() else {
            return true;
        };
        if matches!(ch, '*' | '+' | '?') {
            self.pos += 1;
        } else if ch == '{' {
            if !self.parse_brace_quantifier() {
                return false;
            }
        } else {
            return true;
        }
        // 非贪婪后缀。
        let _ = self.eat('?');
        // 量词之后不能再接量词（`a**`、`a{1}{2}`、`a??*`…）。
        !matches!(self.peek(), Some('*' | '+' | '?' | '{'))
    }

    fn parse_assertion(&mut self) -> bool {
        match self.peek() {
            Some('^' | '$') => {
                self.pos += 1;
                true
            }
            Some('\\') if matches!(self.peek_at(1), Some('b' | 'B')) => {
                self.pos += 2;
                true
            }
            Some('(') if self.peek_at(1) == Some('?') => match self.peek_at(2) {
                Some('=' | '!') => {
                    self.pos += 3;
                    self.parse_disjunction(true) && self.eat(')')
                }
                Some('<') if matches!(self.peek_at(3), Some('=' | '!')) => {
                    self.pos += 4;
                    self.parse_disjunction(true) && self.eat(')')
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn parse_atom(&mut self) -> bool {
        let Some(ch) = self.peek() else {
            return false;
        };
        match ch {
            '.' => {
                self.pos += 1;
                true
            }
            '(' => self.parse_group(),
            '[' => self.parse_class(),
            '\\' => self.parse_atom_escape(),
            // `* + ? { } ] )` 在原子位置都是语法错误（u 模式）。
            '*' | '+' | '?' | '{' | '}' | ']' | ')' => false,
            _ => {
                self.pos += 1;
                true
            }
        }
    }

    fn parse_group(&mut self) -> bool {
        self.pos += 1; // '('
        if self.peek() == Some('?') {
            self.pos += 1;
            match self.peek() {
                Some(':') => self.pos += 1,
                Some('<') => {
                    // 断言（`(?<=` / `(?<!`）已在 parse_assertion 处理。
                    if matches!(self.peek_at(1), Some('=' | '!')) {
                        return false;
                    }
                    self.pos += 1;
                    let Some(name) = self.parse_group_name() else {
                        return false;
                    };
                    if !self.names.insert(name) {
                        return false;
                    }
                    self.group_count += 1;
                    if !self.eat('>') {
                        return false;
                    }
                }
                _ => return false,
            }
        } else {
            self.group_count += 1;
        }
        if !self.parse_disjunction(true) || !self.eat(')') {
            return false;
        }
        true
    }

    /// `GroupName`：`(?<name>...)`，允许 `\uXXXX` / `\u{...}` 转义。
    fn parse_group_name(&mut self) -> Option<String> {
        let mut name = String::new();
        let mut first = true;
        loop {
            let ch = self.peek()?;
            if ch == '>' {
                break;
            }
            let value = if ch == '\\' {
                self.pos += 1;
                if !self.eat('u') {
                    return None;
                }
                let codepoint = self.read_unicode_escape()?;
                char::from_u32(codepoint)?
            } else {
                self.pos += 1;
                ch
            };
            let ok = if first {
                value == '$' || value == '_' || value.is_alphabetic()
            } else {
                value == '$'
                    || value == '_'
                    || value == '\u{200c}'
                    || value == '\u{200d}'
                    || value.is_alphanumeric()
                    || matches!(value, '\u{0300}'..='\u{036f}')
            };
            if !ok {
                return None;
            }
            name.push(value);
            first = false;
        }
        if name.is_empty() { None } else { Some(name) }
    }

    fn parse_atom_escape(&mut self) -> bool {
        self.pos += 1; // '\\'
        let Some(ch) = self.peek() else {
            return false;
        };
        match ch {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
                self.pos += 1;
                true
            }
            'p' | 'P' => self.parse_property_escape(),
            '0' => {
                self.pos += 1;
                !self.peek().is_some_and(|next| next.is_ascii_digit())
            }
            '1'..='9' => {
                let value = self.read_decimal();
                if value == 0 {
                    return false;
                }
                self.max_backref = self.max_backref.max(value);
                true
            }
            'k' => {
                self.pos += 1;
                if !self.eat('<') {
                    return false;
                }
                let Some(name) = self.parse_group_name() else {
                    return false;
                };
                if !self.eat('>') {
                    return false;
                }
                self.named_refs.push(name);
                true
            }
            'b' | 'B' => false,
            'c' => {
                self.pos += 1;
                if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.pos += 1;
                    true
                } else {
                    false
                }
            }
            'x' => {
                self.pos += 1;
                self.read_hex(2)
            }
            'u' => {
                self.pos += 1;
                self.read_unicode_escape().is_some()
            }
            'f' | 'n' | 'r' | 't' | 'v' => {
                self.pos += 1;
                true
            }
            // `SyntaxCharacter` 与 `/`（u 模式允许的 identity escape）。
            '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' => {
                self.pos += 1;
                true
            }
            _ => false,
        }
    }

    fn parse_class(&mut self) -> bool {
        self.pos += 1; // '['
        let _ = self.eat('^');
        loop {
            match self.peek() {
                None => return false,
                Some(']') => {
                    self.pos += 1;
                    return true;
                }
                Some(_) => {}
            }
            let Some(first) = self.parse_class_atom() else {
                return false;
            };
            // 范围：`-` 后还有字符且不是结尾的 `]`。
            if self.peek() == Some('-') && self.peek_at(1) != Some(']') && self.peek_at(1).is_some()
            {
                self.pos += 1;
                let Some(second) = self.parse_class_atom() else {
                    return false;
                };
                match (first, second) {
                    (ClassAtom::Char(start), ClassAtom::Char(end)) => {
                        if start > end {
                            return false;
                        }
                    }
                    // `[\d-a]` / `[a-\d]`：类转义不能作范围端点。
                    _ => return false,
                }
            }
        }
    }

    fn parse_class_atom(&mut self) -> Option<ClassAtom> {
        let ch = self.peek()?;
        if ch != '\\' {
            self.pos += 1;
            return Some(ClassAtom::Char(ch as u32));
        }
        self.pos += 1;
        let escape = self.peek()?;
        match escape {
            'b' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x08))
            }
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
                self.pos += 1;
                Some(ClassAtom::Set)
            }
            'p' | 'P' => self.parse_property_escape().then_some(ClassAtom::Set),
            '0' => {
                self.pos += 1;
                if self.peek().is_some_and(|next| next.is_ascii_digit()) {
                    None
                } else {
                    Some(ClassAtom::Char(0))
                }
            }
            '1'..='9' => None,
            'c' => {
                self.pos += 1;
                let letter = self.peek()?;
                if !letter.is_ascii_alphabetic() {
                    return None;
                }
                self.pos += 1;
                Some(ClassAtom::Char((letter as u32) % 32))
            }
            'x' => {
                self.pos += 1;
                Some(ClassAtom::Char(self.read_hex_value(2)?))
            }
            'u' => {
                self.pos += 1;
                Some(ClassAtom::Char(self.read_unicode_escape()?))
            }
            'f' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x0c))
            }
            'n' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x0a))
            }
            'r' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x0d))
            }
            't' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x09))
            }
            'v' => {
                self.pos += 1;
                Some(ClassAtom::Char(0x0b))
            }
            // 类内的 identity escape：SyntaxCharacter、`/`、`-`。
            '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' | '-' => {
                self.pos += 1;
                Some(ClassAtom::Char(escape as u32))
            }
            _ => None,
        }
    }

    /// `\p{...}` / `\P{...}`；属性的真实性交给 `regex` crate 的 Unicode 表
    /// （另有 JS 接受但 Rust 表未收录的少数属性名单）。
    fn parse_property_escape(&mut self) -> bool {
        self.pos += 1; // 'p' | 'P'
        if !self.eat('{') {
            return false;
        }
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == '}' {
                break;
            }
            if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '=') {
                return false;
            }
            self.pos += 1;
        }
        if self.peek() != Some('}') {
            return false;
        }
        let content: String = self.chars[start..self.pos].iter().collect();
        self.pos += 1;
        is_valid_unicode_property(&content)
    }

    /// `{n}` / `{n,}` / `{n,m}`（只允许出现在量词位置，否则是语法错误）。
    fn parse_brace_quantifier(&mut self) -> bool {
        self.pos += 1; // '{'
        let Some(min) = self.read_decimal_opt() else {
            return false;
        };
        let mut max = Some(min);
        if self.eat(',') {
            max = self.read_decimal_opt();
        }
        if !self.eat('}') {
            return false;
        }
        if let Some(max) = max
            && min > max
        {
            return false;
        }
        true
    }

    fn read_decimal_opt(&mut self) -> Option<u128> {
        let start = self.pos;
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        // V8 不像 `u32` 那样限制量词数字（`a{999999999999999999999}` 合法）；
        // 比较时饱和即可。
        Some(text.parse::<u128>().unwrap_or(u128::MAX))
    }

    /// 十进制数字串（反向引用）；溢出 `u32` 时饱和，之后必然大于组数而失败。
    fn read_decimal(&mut self) -> u32 {
        let start = self.pos;
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<u32>().unwrap_or(u32::MAX)
    }

    fn read_hex(&mut self, digits: usize) -> bool {
        self.read_hex_value(digits).is_some()
    }

    fn read_hex_value(&mut self, digits: usize) -> Option<u32> {
        let start = self.pos;
        for _ in 0..digits {
            if !self.peek().is_some_and(|ch| ch.is_ascii_hexdigit()) {
                return None;
            }
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        u32::from_str_radix(&text, 16).ok()
    }

    /// `\uHHHH` 或 `\u{H...}`（调用时已吃掉 `u`）。
    fn read_unicode_escape(&mut self) -> Option<u32> {
        if self.eat('{') {
            let start = self.pos;
            while self.peek().is_some_and(|ch| ch.is_ascii_hexdigit()) {
                self.pos += 1;
            }
            let digits = self.pos - start;
            if digits == 0 || digits > 6 || !self.eat('}') {
                return None;
            }
            let text: String = self.chars[start..start + digits].iter().collect();
            let value = u32::from_str_radix(&text, 16).ok()?;
            (value <= 0x10FFFF).then_some(value)
        } else {
            self.read_hex_value(4)
        }
    }
}
