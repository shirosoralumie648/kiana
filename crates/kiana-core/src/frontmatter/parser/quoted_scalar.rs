use super::super::FrontmatterError;
use super::{Parser, Position};

impl Parser<'_> {
    /// 解析单/双引号标量并返回折叠后的文本。
    ///
    /// 内部用 `Vec<u16>` 累积 UTF-16 code unit：`\uXXXX` / `\UXXXXXXXX` 转义写出的
    /// 是 code unit 而非 `char`，合法代理对由 `from_utf16_lossy` 合并；孤立代理项
    /// （JS 会原样保留）在 Rust 中无法表示，替换为 U+FFFD；不会 panic（见模块文档
    /// “已知偏差”）。
    ///
    /// - 单引号内 `''` 表示一个 `'`；双引号支持 yaml 的全部转义与 `\` 续行；
    /// - 跨行按 foldNewline 折叠：1 个换行 → 空格，n 个 → n-1 个换行；换行前的行尾
    ///   空白（`trailing_ws`）被丢弃；
    /// - `parent` 是续行必须超过的缩进基准（块集合缩进），`spaces <= parent` 时报
    ///   “Missing closing quote”；`None` 表示 flow/根上下文，不检查；
    /// - 源串在 `\"` 转义后恰好 EOF 时，yaml 把该引号视为闭合（见分支内注释）。
    pub(super) fn parse_quoted_scalar(
        &mut self,
        parent: Option<usize>,
    ) -> Result<String, FrontmatterError> {
        let quote = self.peek().expect("caller checked the quote");
        self.advance();
        let double_quoted = quote == '"';
        let mut units: Vec<u16> = Vec::new();
        let mut trailing_ws = 0usize;
        self.last_quoted_multiline = false;

        loop {
            let Some(c) = self.peek() else {
                return Err(self.error(format!("Missing closing {quote}quote"), self.position()));
            };

            if c == quote {
                if !double_quoted && self.peek_at(1) == Some('\'') {
                    // 单引号里的 '' 是转义的 '。
                    self.advance();
                    self.advance();
                    units.push(u16::from(b'\''));
                    trailing_ws = 0;
                    continue;
                }
                self.advance();
                break;
            }

            match c {
                '\n' => {
                    self.last_quoted_multiline = true;
                    units.truncate(units.len().saturating_sub(trailing_ws));
                    trailing_ws = 0;
                    let breaks = self.scan_quoted_line_break(quote, parent)?;
                    if breaks == 1 {
                        units.push(u16::from(b' '));
                    } else {
                        for _ in 0..breaks - 1 {
                            units.push(u16::from(b'\n'));
                        }
                    }
                }
                '\\' if double_quoted => {
                    if self.parse_double_quoted_escape(quote, &mut units)? {
                        break;
                    }
                    trailing_ws = 0;
                }
                _ => {
                    self.advance();
                    if c == ' ' || c == '\t' {
                        trailing_ws += 1;
                    } else {
                        trailing_ws = 0;
                    }
                    push_utf16(&mut units, c);
                }
            }
        }

        let text = String::from_utf16_lossy(&units);
        self.last_scalar_text = Some(text.clone());
        Ok(text)
    }

    fn scan_quoted_line_break(
        &mut self,
        quote: char,
        parent: Option<usize>,
    ) -> Result<usize, FrontmatterError> {
        let break_position = self.position();
        self.advance();
        let mut breaks = 1usize;
        let mut indent_ok = false;
        loop {
            let mut spaces = 0usize;
            while self.peek() == Some(' ') {
                self.advance();
                spaces += 1;
            }
            match self.peek() {
                None => {
                    return Err(self.error(format!("Missing closing {quote}quote"), break_position));
                }
                Some('\n') => {
                    // 空行不受缩进限制（yaml continueScalar 的特例）。
                    breaks += 1;
                    indent_ok = false;
                    self.advance();
                }
                Some('\t') => {
                    if !indent_ok && parent.is_some_and(|limit| spaces <= limit) {
                        return Err(
                            self.error(format!("Missing closing {quote}quote"), break_position)
                        );
                    }
                    // foldNewline 把续行缩进中的 tab 当空白跳过。
                    indent_ok = true;
                    self.advance();
                }
                Some(_) => {
                    if !indent_ok && parent.is_some_and(|limit| spaces <= limit) {
                        return Err(
                            self.error(format!("Missing closing {quote}quote"), break_position)
                        );
                    }
                    break;
                }
            }
        }
        Ok(breaks)
    }

    fn parse_double_quoted_escape(
        &mut self,
        quote: char,
        units: &mut Vec<u16>,
    ) -> Result<bool, FrontmatterError> {
        let escape_position = self.position();
        self.advance();
        let Some(next) = self.peek() else {
            return Err(self.error(format!("Missing closing {quote}quote"), self.position()));
        };
        let unit = match next {
            '\n' => {
                self.advance();
                self.skip_inline_spaces();
                return Ok(false);
            }
            'x' | 'u' | 'U' => {
                self.parse_quoted_hex_escape(next, escape_position, units)?;
                return Ok(false);
            }
            '0' => 0,
            'a' => 0x07,
            'b' => 0x08,
            't' | '\t' => u16::from(b'\t'),
            'n' => u16::from(b'\n'),
            'v' => 0x0B,
            'f' => 0x0C,
            'r' => u16::from(b'\r'),
            'e' => 0x1B,
            ' ' | '"' | '/' | '\\' => next as u16,
            'N' => 0x85,
            '_' => 0xA0,
            'L' => 0x2028,
            'P' => 0x2029,
            other => {
                return Err(self.error(
                    format!("Invalid escape sequence \\{other}"),
                    escape_position,
                ));
            }
        };
        self.advance();
        units.push(unit);
        // yaml 的 EOF quirk：源串以 '"' 结尾（哪怕它是转义引号）
        // 即视为闭合，值里保留这个引号。
        Ok(next == '"' && self.eof())
    }

    fn parse_quoted_hex_escape(
        &mut self,
        next: char,
        escape_position: Position,
        units: &mut Vec<u16>,
    ) -> Result<(), FrontmatterError> {
        self.advance();
        let digits = match next {
            'x' => 2,
            'u' => 4,
            _ => 8,
        };
        let mut raw = String::new();
        let mut value: u32 = 0;
        let mut all_hex = true;
        for _ in 0..digits {
            match self.peek() {
                Some(digit) if digit.is_ascii_hexdigit() => {
                    raw.push(digit);
                    value = value * 16 + digit.to_digit(16).unwrap_or(0);
                    self.advance();
                }
                Some(other) => {
                    raw.push(other);
                    all_hex = false;
                    self.advance();
                }
                None => {
                    all_hex = false;
                }
            }
        }
        if !all_hex || value > 0x10FFFF {
            return Err(self.error(
                format!("Invalid escape sequence \\{next}{raw}"),
                escape_position,
            ));
        }
        match char::from_u32(value) {
            Some(c) => push_utf16(units, c),
            // 代理项码点：push 原始 code unit（成对出现时由
            // `from_utf16_lossy` 组合，孤立时替换为 U+FFFD）。
            None => units.push(value as u16),
        }
        Ok(())
    }
}

fn push_utf16(units: &mut Vec<u16>, c: char) {
    let mut buffer = [0u16; 2];
    units.extend_from_slice(c.encode_utf16(&mut buffer));
}
