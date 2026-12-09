use serde_json::Value;

use super::{FrontmatterError, Parser, Position, is_anchor_char, is_tag_char, make_error};

impl Parser<'_> {
    /// 源文本末尾（忽略结尾空白行）的位置，用作 yaml 文档 range 的结束。
    fn source_end_position(&self) -> Position {
        for (index, line) in self.lines.iter().enumerate().rev() {
            let trimmed = line.trim_end_matches([' ', '\t']);
            if !trimmed.is_empty() {
                return (index + 1, trimmed.encode_utf16().count() + 1);
            }
        }
        (1, 1)
    }

    fn multiple_documents_error(&self, start: Position) -> FrontmatterError {
        // yaml 用第二个文档 token 的起点（行首，含缩进）作为错误位置。
        let start = (start.0, 1);
        let end = self.source_end_position();
        make_error(
            "Source contains multiple documents; please use YAML.parseAllDocuments()".to_string(),
            &self.lines,
            start.0,
            start.1,
            Some(end),
        )
    }

    /// 解析一个 YAML 文档（`yaml.parse` 的单文档模式）。
    ///
    /// 顺序：跳过空行/注释 → 处理第 1 列的 `%` 指令（其后必须跟 `---`）→ 处理
    /// 文档结束标记 `...`（其后还有内容即为多文档错误）→ 处理 `---` → 解析根块节点
    /// → 检查剩余 token（第二个文档、多余标量等）。空输入返回 `Null`，随后在
    /// `parse_frontmatter` 里变成空 map。
    pub(super) fn parse_document(&mut self) -> Result<Value, FrontmatterError> {
        self.skip_blank_and_comment_lines(0)?;
        if self.eof() {
            return Ok(Value::Null);
        }

        // 指令行（`%YAML` / `%TAG` ...）只在第 1 列、文档开始处生效。指令后必须跟
        // `---`（yaml：`Missing directives-end indicator line` / `...doc-start...`）。
        let mut had_directives = false;
        while self.current_indent() == 0 && self.peek() == Some('%') {
            had_directives = true;
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(0)?;
            if self.eof() {
                return Err(self.error_here("Missing directives-end indicator line"));
            }
        }
        if had_directives && !(self.current_indent() == 0 && self.at_document_start_marker()) {
            return Err(self.error_here("Missing directives-end/doc-start indicator line"));
        }

        if self.current_indent() == 0 && self.at_document_end_marker() {
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(0)?;
            if self.eof() {
                return Ok(Value::Null);
            }
            let start = self.position();
            return Err(self.multiple_documents_error(start));
        }

        // 文档开始标记 `---`（frontmatter 提取通常已去掉，`yaml.parse` 本身接受）。
        if self.current_indent() == 0 && self.at_document_start_marker() {
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(0)?;
            if self.eof() {
                return Ok(Value::Null);
            }
        }

        let indent = self.current_indent();
        let value = self.parse_block_node(indent, None, 0, true)?;
        self.skip_blank_and_comment_lines(0)?;
        if self.current_indent() == 0 && self.at_document_start_marker() {
            // 第二个文档（哪怕内容为空）→ yaml.parse 单文档模式报 MULTIPLE_DOCS。
            let start = self.position();
            return Err(self.multiple_documents_error(start));
        }
        if self.current_indent() == 0 && self.at_document_end_marker() {
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(0)?;
            if !self.eof() {
                let start = self.position();
                return Err(self.multiple_documents_error(start));
            }
        }
        if !self.eof() {
            let position = self.position();
            let (message, end) = self.unexpected_token_at(position, false);
            return Err(self.error_span(message, position, end));
        }
        Ok(value)
    }

    /// 当前位置上无法继续时的 yaml 错误文案与 token 结束位置。
    pub(super) fn unexpected_token_at(&self, position: Position, flow: bool) -> (String, Position) {
        let span = |width: usize| (position.0, position.1 + width);
        match self.peek() {
            Some('"') => {
                let end = self.skip_quoted_token(true);
                (
                    "Unexpected double-quoted-scalar at node end".to_string(),
                    end,
                )
            }
            Some('\'') => {
                let end = self.skip_quoted_token(false);
                (
                    "Unexpected single-quoted-scalar at node end".to_string(),
                    end,
                )
            }
            Some('[') => ("Unexpected flow-seq-start at node end".to_string(), span(1)),
            Some('{') => ("Unexpected flow-map-start at node end".to_string(), span(1)),
            Some(']') => (
                "Unexpected flow-seq-end token in YAML stream: \"]\"".to_string(),
                span(1),
            ),
            Some('}') => (
                "Unexpected flow-map-end token in YAML stream: \"}\"".to_string(),
                span(1),
            ),
            Some(':') if self.empty_at(1) => (
                "Unexpected map-value-ind token in YAML stream: \":\"".to_string(),
                span(1),
            ),
            Some('?') if self.empty_at(1) => (
                "Unexpected explicit-key-ind at node end".to_string(),
                span(1),
            ),
            Some('-') if self.line_starts_sequence_entry() => {
                ("Unexpected seq-item-ind at node end".to_string(), span(1))
            }
            Some('&') => (
                "Unexpected anchor at node end".to_string(),
                span(1 + self.anchor_name_length_at(1)),
            ),
            Some('*') => (
                "Unexpected alias at node end".to_string(),
                span(1 + self.anchor_name_length_at(1)),
            ),
            Some('!') => (
                "Unexpected tag at node end".to_string(),
                span(self.tag_token_length_at()),
            ),
            _ => {
                let end = if flow {
                    self.flow_plain_token_end(position)
                } else {
                    self.skip_plain_token_end(position)
                };
                ("Unexpected scalar at node end".to_string(), end)
            }
        }
    }

    /// flow 里 plain scalar token 的结束位置（yaml lexer `parsePlainScalar`：
    /// 行内空白不推进 end，`,[]{}` 与 `: ` 终止 token）。
    fn flow_plain_token_end(&self, start: Position) -> Position {
        let mut cursor = self.pos;
        let mut last_end = self.pos;
        while let Some(c) = self.chars.get(cursor).copied() {
            match c {
                ':' => {
                    let next = self.chars.get(cursor + 1).copied();
                    let stops = matches!(
                        next,
                        None | Some(' ') | Some('\t') | Some('\n') | Some('\r')
                    ) || matches!(
                        next,
                        Some(',') | Some('[') | Some(']') | Some('{') | Some('}')
                    );
                    if stops {
                        break;
                    }
                    last_end = cursor + 1;
                }
                '\n' | '\r' => break,
                ' ' | '\t' => {
                    // 空白后的注释或 flow 指示符结束 token（尾随空白不算）。
                    let next = self.chars.get(cursor + 1).copied();
                    if next == Some('#')
                        || matches!(
                            next,
                            Some(',') | Some('[') | Some(']') | Some('{') | Some('}')
                        )
                    {
                        break;
                    }
                }
                ',' | '[' | ']' | '{' | '}' => break,
                _ => last_end = cursor + 1,
            }
            cursor += 1;
        }
        let width: usize = self.chars[self.pos..last_end]
            .iter()
            .map(|c| c.len_utf16())
            .sum();
        (start.0, start.1 + width)
    }

    fn empty_at(&self, offset: usize) -> bool {
        matches!(
            self.peek_at(offset),
            None | Some(' ') | Some('\t') | Some('\n') | Some('\r')
        )
    }

    pub(super) fn anchor_name_length_at(&self, offset: usize) -> usize {
        let mut width = 0usize;
        while let Some(c) = self.peek_at(offset + width) {
            if is_anchor_char(c) {
                width += 1;
            } else {
                break;
            }
        }
        width
    }

    fn tag_token_length_at(&self) -> usize {
        if self.peek_at(1) == Some('<') {
            let mut width = 2usize;
            while let Some(c) = self.peek_at(width) {
                width += 1;
                if c == '>' {
                    break;
                }
            }
            return width;
        }
        let mut width = 1usize;
        while let Some(c) = self.peek_at(width) {
            if is_tag_char(c) {
                width += 1;
            } else if c == '%'
                && self
                    .peek_at(width + 1)
                    .is_some_and(|c| c.is_ascii_hexdigit())
                && self
                    .peek_at(width + 2)
                    .is_some_and(|c| c.is_ascii_hexdigit())
            {
                width += 3;
            } else {
                break;
            }
        }
        width
    }

    /// 从当前位置（引号）起计算 token 结束位置：到同行/跨行的闭合引号为止（含）。
    fn skip_quoted_token(&self, double: bool) -> Position {
        let quote = if double { '"' } else { '\'' };
        let mut index = self.pos;
        let mut position = self.position();
        // 跳过开引号
        if let Some(c) = self.chars.get(index).copied() {
            index += 1;
            if c == '\n' {
                position.0 += 1;
                position.1 = 1;
            } else {
                position.1 += c.len_utf16();
            }
        }
        while let Some(c) = self.chars.get(index).copied() {
            index += 1;
            if c == '\n' {
                position.0 += 1;
                position.1 = 1;
                continue;
            }
            position.1 += c.len_utf16();
            if c == quote {
                break;
            }
        }
        position
    }

    /// 当前位置（plain scalar 起点）起 token 结束位置。
    fn skip_plain_token_end(&self, start: Position) -> Position {
        self.plain_token_end_at(self.pos, start)
    }

    /// yaml 的 lexer 里 block plain scalar 的 token 范围：到行尾、` #` 注释或
    /// `: `（map-value-ind）之前，尾部空白不算。
    pub(super) fn plain_token_end_at(&self, index: usize, start: Position) -> Position {
        let mut cursor = index;
        let mut last_end = index;
        while let Some(c) = self.chars.get(cursor).copied() {
            if c == ':' {
                let next = self.chars.get(cursor + 1).copied();
                if matches!(
                    next,
                    None | Some(' ') | Some('\t') | Some('\n') | Some('\r')
                ) {
                    break;
                }
                last_end = cursor + 1;
            } else if matches!(c, ' ' | '\t' | '\n' | '\r') {
                if c == '\n' || c == '\r' {
                    break;
                }
                if self.chars.get(cursor + 1).copied() == Some('#') {
                    break;
                }
            } else {
                last_end = cursor + 1;
            }
            cursor += 1;
        }
        let width: usize = self.chars[index..last_end]
            .iter()
            .map(|c| c.len_utf16())
            .sum();
        (start.0, start.1 + width)
    }
}
