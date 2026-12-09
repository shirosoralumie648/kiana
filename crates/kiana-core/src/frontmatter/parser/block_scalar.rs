use serde_json::Value;

use super::super::FrontmatterError;
use super::Parser;

struct BlockScalarHeader {
    style: char,
    chomping: Option<char>,
    explicit_indent: Option<usize>,
}

struct BlockScalarLines {
    lines: Vec<(usize, String)>,
    line_breaks: Vec<bool>,
    first_content_spaces: Option<usize>,
    trim_indent: usize,
}

impl Parser<'_> {
    /// 解析 `|` / `>` 块标量（含 chomping `+`/`-` 与显式缩进指示符 `1..9`）。
    ///
    /// `parent_indent` 是所在块集合的缩进：显式指示符按 `parent_indent + N` 计算
    /// 内容缩进，隐式缩进取第一行内容的缩进。`at_root` 为 true 时内容允许从第 0 列
    /// 开始，且第 0 列的 `---`/`...` 会终止 scalar（文档根的 `|` 文档）。
    ///
    /// 内容先按行收集为 `(缩进, 文本)`，再由 `resolve_block_scalar` 统一裁剪/折叠
    /// （逐行复刻 yaml 的 `resolveBlockScalar`）。非 `+` chomping 下，扫描器会丢弃
    /// 缩进不足以成为内容的尾部空白行；`last_block_scalar_end` 记录 yaml token 模型
    /// 里的结束行，供外层映射的错误定位使用。
    pub(super) fn parse_block_scalar(
        &mut self,
        parent_indent: usize,
        at_root: bool,
    ) -> Result<Value, FrontmatterError> {
        let header_line = self.line;

        let BlockScalarHeader {
            style,
            chomping,
            explicit_indent,
        } = self.parse_block_scalar_header()?;
        let BlockScalarLines {
            lines,
            line_breaks,
            first_content_spaces,
            trim_indent,
        } = self.scan_block_scalar_lines(parent_indent, at_root, explicit_indent)?;

        // yaml 的 scanner 在非 keep 模式下会丢弃“缩进不足以成为内容”的尾部空白行。
        let scanner_indent = first_content_spaces.unwrap_or(0);
        let mut source_len = lines.len();
        if chomping != Some('+') {
            while source_len > 0 {
                let (spaces, content) = &lines[source_len - 1];
                if content.is_empty() && *spaces <= scanner_indent {
                    source_len -= 1;
                } else {
                    break;
                }
            }
        }

        let final_newline = source_len > 0 && line_breaks[source_len - 1];
        let value = resolve_block_scalar(
            &lines[..source_len],
            style,
            chomping,
            trim_indent,
            final_newline,
        );

        // yaml token 模型里的结束行：source 含最后一行行尾换行（EOF 无换行则停在内容行）。
        let end_line = if source_len == 0 {
            header_line + 1
        } else if final_newline {
            header_line + 1 + source_len
        } else {
            header_line + source_len
        };
        self.last_block_scalar_end = Some(end_line);

        Ok(Value::String(value))
    }

    fn parse_block_scalar_header(&mut self) -> Result<BlockScalarHeader, FrontmatterError> {
        let style = self
            .peek()
            .expect("caller checked the block scalar indicator");
        self.advance();

        let mut chomping: Option<char> = None;
        let mut explicit_indent: Option<usize> = None;
        let mut header = String::new();
        header.push(style);

        loop {
            match self.peek() {
                Some(c @ ('+' | '-')) if chomping.is_none() => {
                    chomping = Some(c);
                    header.push(c);
                    self.advance();
                }
                Some(c @ '1'..='9') if explicit_indent.is_none() => {
                    explicit_indent = Some(c as usize - '0' as usize);
                    header.push(c);
                    self.advance();
                }
                Some(' ') | Some('\t') | Some('\n') | None | Some('#') => break,
                Some(_) => {
                    let position = self.position();
                    while let Some(c) = self.peek() {
                        if matches!(c, ' ' | '\t' | '\n' | '#') {
                            break;
                        }
                        header.push(c);
                        self.advance();
                    }
                    return Err(self.error(
                        format!("Block scalar header includes extra characters: {header}"),
                        position,
                    ));
                }
            }
        }

        self.skip_inline_spaces();
        if self.peek() == Some('#') {
            self.skip_to_line_end();
        }
        if self.peek() == Some('\n') {
            self.advance();
        }

        Ok(BlockScalarHeader {
            style,
            chomping,
            explicit_indent,
        })
    }

    fn scan_block_scalar_lines(
        &mut self,
        parent_indent: usize,
        at_root: bool,
        explicit_indent: Option<usize>,
    ) -> Result<BlockScalarLines, FrontmatterError> {
        let mut content_indent = explicit_indent.map(|indicator| parent_indent + indicator);
        // 原始行：前导空格数 + 去掉前导空格后的内容。真正的裁剪/折叠交给
        // `resolve_block_scalar`（逐行复刻 yaml 包的 resolveBlockScalar）。
        let mut lines: Vec<(usize, String)> = Vec::new();
        // 每行之后是否有真实换行（EOF 处的最后一行可能没有）。
        let mut line_breaks: Vec<bool> = Vec::new();
        // 隐式缩进确定前出现的空行里最深的缩进（yaml 包据此报错）。
        let mut leading_blank_indent = 0usize;
        // 第一行真实内容的缩进（yaml scanner 的 `indent`，用来丢弃尾部空白行）。
        let mut first_content_spaces: Option<usize> = None;

        loop {
            if self.eof() {
                break;
            }
            let mut spaces = 0usize;
            while self.peek() == Some(' ') {
                self.advance();
                spaces += 1;
            }
            if matches!(self.peek(), None | Some('\n')) {
                if content_indent.is_none() {
                    leading_blank_indent = leading_blank_indent.max(spaces);
                }
                let had_break = self.peek() == Some('\n');
                if had_break {
                    self.advance();
                }
                lines.push((spaces, String::new()));
                line_breaks.push(had_break);
                continue;
            }
            // 根节点的隐式 block scalar 内容缩进为 0 时，第 0 列的 `---`/`...` 结束 scalar。
            if at_root && spaces == 0 && self.at_block_document_marker() {
                break;
            }
            if self.peek() == Some('\t') {
                // tab 本身可以是内容的一部分（yaml 只按缩进判断），但缩进不足的 tab 行
                // 会被 yaml 并入 source 并报错（lexer 的 “insufficiently indented tabs”）。
                match content_indent {
                    None if !at_root && spaces <= parent_indent => {
                        let message = if parent_indent == 0 {
                            "Block scalar values in collections must be indented"
                        } else {
                            "Block scalars with more-indented leading empty lines must use an explicit indentation indicator"
                        };
                        return Err(self.error_here(message));
                    }
                    Some(ci) if spaces < ci => {
                        let message = if first_content_spaces.is_none() {
                            "Block scalars with more-indented leading empty lines must use an explicit indentation indicator"
                        } else {
                            "Block scalar lines must not be less indented than their first line"
                        };
                        return Err(self.error_here(message));
                    }
                    _ => {}
                }
            }
            let indent = spaces;
            match content_indent {
                None => {
                    // 块集合里的 block scalar：内容必须比所在块集合缩进更深；否则 scalar
                    // 在这里结束（外层再报 key 相关的错误）。根节点不受限制。
                    if !at_root && indent <= parent_indent {
                        break;
                    }
                    if explicit_indent.is_none() && leading_blank_indent > indent {
                        // yaml 包：隐式缩进时，前导空行不能比首行内容缩进更深。
                        return Err(self.error(
                            "Block scalars with more-indented leading empty lines must use an explicit indentation indicator",
                            self.position(),
                        ));
                    }
                    content_indent = Some(indent);
                }
                Some(ci) => {
                    if indent < ci {
                        break;
                    }
                }
            }
            if first_content_spaces.is_none() {
                first_content_spaces = Some(indent);
            }
            let mut content = String::new();
            while let Some(c) = self.peek() {
                if c == '\n' {
                    break;
                }
                content.push(c);
                self.advance();
            }
            let had_break = self.peek() == Some('\n');
            if had_break {
                self.advance();
            }
            lines.push((indent, content));
            line_breaks.push(had_break);
        }

        let trim_indent = match explicit_indent {
            Some(indicator) => parent_indent + indicator,
            None => first_content_spaces.unwrap_or(content_indent.unwrap_or(0)),
        };

        Ok(BlockScalarLines {
            lines,
            line_breaks,
            first_content_spaces,
            trim_indent,
        })
    }
}

/// `>` 块标量的折叠规则（`one\n  indented\ntwo` → `one\n  indented\ntwo`）。
/// 逐行复刻 yaml 包的 `resolveBlockScalar`（值构造 + chomping）。
///
/// 参数：
/// - `lines`：`(原始缩进, 去掉缩进后的内容)`；调用方在非 `+` chomping 时已截断
///   缩进不足的尾部空白行（`+` 时保留它们）；
/// - `style`：`|` 保留换行，`>` 折叠；
/// - `chomping`：`-` 去掉结尾换行，`+` 保留全部尾部空行，`None` 在有内容时恰好保留
///   一个结尾换行（内容为空时仍返回空串）；
/// - `trim_indent`：每行内容要扣掉的缩进；
/// - `final_newline`：最后一行是否带真实换行（EOF 处可能没有）。
fn resolve_block_scalar(
    lines: &[(usize, String)],
    style: char,
    chomping: Option<char>,
    trim_indent: usize,
    final_newline: bool,
) -> String {
    let mut chomp_start = lines.len();
    while chomp_start > 0 && lines[chomp_start - 1].1.is_empty() {
        chomp_start -= 1;
    }

    if chomp_start == 0 {
        // yaml 的空内容 shortcut：`lines.length` 含行尾换行产生的空行。
        let length = lines.len() + usize::from(final_newline);
        return if chomping == Some('+') && length > 0 {
            "\n".repeat(length.saturating_sub(1).max(1))
        } else {
            String::new()
        };
    }

    let mut content_start = 0usize;
    while lines[content_start].1.is_empty() {
        content_start += 1;
    }

    // 尾部“更缩进”的空行并回内容（yaml 只检查紧邻内容的第一个尾部空行起）。
    for i in (chomp_start..lines.len()).rev() {
        if lines[i].0 > trim_indent {
            chomp_start = i + 1;
            break;
        }
    }

    let literal = style == '|';
    let mut value = String::new();
    let mut sep: &'static str = "";
    let mut prev_more_indented = false;

    for (spaces, _) in &lines[..content_start] {
        value.push_str(&" ".repeat(spaces.saturating_sub(trim_indent)));
        value.push('\n');
    }

    for (spaces, content) in &lines[content_start..chomp_start] {
        let extra = " ".repeat(spaces.saturating_sub(trim_indent));
        if literal {
            value.push_str(sep);
            value.push_str(&extra);
            value.push_str(content);
            sep = "\n";
        } else if *spaces > trim_indent || content.starts_with('\t') {
            if sep == " " {
                sep = "\n";
            } else if !prev_more_indented && sep == "\n" {
                sep = "\n\n";
            }
            value.push_str(sep);
            value.push_str(&extra);
            value.push_str(content);
            sep = "\n";
            prev_more_indented = true;
        } else if content.is_empty() {
            if sep == "\n" {
                value.push('\n');
            } else {
                sep = "\n";
            }
        } else {
            value.push_str(sep);
            value.push_str(content);
            sep = " ";
            prev_more_indented = false;
        }
    }

    match chomping {
        Some('-') => {}
        Some('+') => {
            for (spaces, _) in &lines[chomp_start..] {
                value.push('\n');
                value.push_str(&" ".repeat(spaces.saturating_sub(trim_indent)));
            }
            if final_newline {
                value.push('\n');
            }
            if !value.ends_with('\n') {
                value.push('\n');
            }
        }
        _ => value.push('\n'),
    }

    value
}
