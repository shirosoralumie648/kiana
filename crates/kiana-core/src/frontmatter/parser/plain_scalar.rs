use serde_json::Value;

use super::super::{FrontmatterError, scalar::resolve_plain_scalar};
use super::{Parser, Position};

impl Parser<'_> {
    /// 解析 block plain scalar：读到行尾并按 yaml 的规则折叠续行。
    ///
    /// - `min_indent`：续行要求的最小缩进（按**空格**数计，tab 见
    ///   `plain_continuation`）；不足则 scalar 在此结束；
    /// - `start`：scalar 起点，用于预留字符与 “Nested mappings” 错误的定位。
    ///
    /// 行内 `#`（其前是行首或空白）开始注释；非显式 key 上下文里遇到 `: ` 立即报
    /// “Nested mappings are not allowed in compact mappings”。续行折叠：1 个换行变
    /// 一个空格，n 个换行变 n-1 个 `\n`，行尾空白在拼接前去掉。首字符若是预留字符
    /// （`@`/`` ` ``/`%`/`,`），错误要等整个 token 扫完才报，以便跨行隐式键的
    /// MULTILINE 错误优先。
    pub(super) fn parse_plain_scalar(
        &mut self,
        min_indent: usize,
        start: Position,
    ) -> Result<Value, FrontmatterError> {
        self.last_plain_scalar_multiline = false;
        // 显式 key 的 “续行行首 `: ` 结束 scalar” 只作用于 key 本身的第一个 plain scalar。
        let explicit_key = self.explicit_key_plain;
        self.explicit_key_plain = false;
        // yaml 把 “Nested mappings are not allowed in compact mappings” 定位在
        // valueProps.end（节点属性之后/之前？实测是属性起点）。
        let mapping_error_start = self
            .props_start
            .take()
            .filter(|position| position.0 == start.0)
            .unwrap_or(start);
        // yaml 的 lexer 在 plain scalar 起点遇到 `]`/`}` 时产生 flow-seq-end /
        // flow-map-end token，CST parser 立即报错（`description: ]foo` 在 TS 里是
        // 致命错误，而不是字符串）。块上下文里这两个字符不能再作为 plain scalar 开头。
        if let Some(c @ (']' | '}')) = self.peek() {
            let position = self.position();
            let name = if c == ']' {
                "flow-seq-end"
            } else {
                "flow-map-end"
            };
            return Err(self.error_span(
                format!("Unexpected {name} token in YAML stream: \"{c}\""),
                position,
                (position.0, position.1 + 1),
            ));
        }
        // yaml 的 BAD_SCALAR_START 在 token 扫描完成后才报；若这个 plain scalar 跨行变成
        // compact mapping 的隐式 key，则 “Nested mappings”/MULTILINE 错误先出现。这里先记下
        // 预留字符错误，扫描结束再报。
        let reserved_error: Option<&'static str> = match self.peek() {
            Some('@') => Some("Plain value cannot start with reserved character @"),
            Some('`') => Some("Plain value cannot start with reserved character `"),
            Some('%') => Some("Plain value cannot start with directive indicator character %"),
            Some(',') => Some("Plain value cannot start with flow indicator character ,"),
            _ => None,
        };
        let text = self.scan_plain_scalar(min_indent, mapping_error_start, explicit_key)?;
        if let Some(message) = reserved_error {
            return Err(self.error(message, start));
        }
        self.last_scalar_text = Some(text.clone());
        Ok(resolve_plain_scalar(&text))
    }

    fn scan_plain_scalar(
        &mut self,
        min_indent: usize,
        mapping_error_start: Position,
        explicit_key: bool,
    ) -> Result<String, FrontmatterError> {
        let mut text = String::new();
        // 续行行首：yaml 的 plain scalar 在 `: `（map-value-ind）前断开。对显式 key
        // 这是合法的分隔符（`? a\n : 1`），其他上下文仍报 Nested mappings。
        let mut at_continuation_start = false;
        let mut fold_start = 0usize;
        loop {
            let mut segment = String::new();
            let mut ended_by_comment = false;
            let mut ended_by_value_indicator = false;
            loop {
                match self.peek() {
                    None | Some('\n') => break,
                    Some('#')
                        if segment.is_empty()
                            || matches!(self.chars.get(self.pos - 1), Some(' ') | Some('\t')) =>
                    {
                        ended_by_comment = true;
                        break;
                    }
                    Some(':')
                        if at_continuation_start
                            && explicit_key
                            && segment.is_empty()
                            && matches!(
                                self.peek_at(1),
                                None | Some(' ') | Some('\t') | Some('\n')
                            ) =>
                    {
                        // 位置停在 ':'，由 parse_explicit_key_value 消费。
                        text.truncate(fold_start);
                        ended_by_value_indicator = true;
                        break;
                    }
                    Some(':')
                        if matches!(
                            self.peek_at(1),
                            None | Some(' ') | Some('\t') | Some('\n')
                        ) =>
                    {
                        return Err(self.nested_mapping_error(mapping_error_start));
                    }
                    Some(c) => {
                        segment.push(c);
                        self.advance();
                    }
                }
            }
            if ended_by_value_indicator {
                break;
            }
            text.push_str(segment.trim_end_matches([' ', '\t']));

            if ended_by_comment || self.eof() {
                break;
            }
            let line_before_continuation = self.line;
            match self.plain_continuation(min_indent)? {
                Some(breaks) => {
                    self.last_plain_scalar_multiline = true;
                    at_continuation_start = true;
                    fold_start = text.len();
                    if breaks == 1 {
                        text.push(' ');
                    } else {
                        for _ in 0..breaks - 1 {
                            text.push('\n');
                        }
                    }
                }
                None => {
                    // 空行也算 yaml key 标量源码里的换行（containsNewline）。
                    if self.line > line_before_continuation + 1 {
                        self.last_plain_scalar_multiline = true;
                    }
                    break;
                }
            }
        }
        Ok(text)
    }

    /// 位于 plain scalar 的行尾换行处：判断下一行是否是续行。
    ///
    /// 返回 `Some(breaks)`（折行数）表示继续；`None` 表示 scalar 结束（位置留在结束处）。
    ///
    /// yaml 的 `continueScalar` 只用**空格**计算缩进：遇到 tab 时若空格数 >= indentNext
    /// 则继续（tab 及其后的空格/tab 都属于缩进空白，折叠时被换行折叠吞掉）。
    /// `a: 1\n  \tfoo` 在 yaml 里是 `"1 foo"`。
    fn plain_continuation(&mut self, min_indent: usize) -> Result<Option<usize>, FrontmatterError> {
        let mut breaks = 1usize;
        self.advance(); // '\n'
        loop {
            let mut spaces = 0usize;
            while self.peek() == Some(' ') {
                self.advance();
                spaces += 1;
            }
            let mut after_tab = false;
            if self.peek() == Some('\t') {
                if spaces < min_indent {
                    return Ok(None);
                }
                after_tab = true;
                while matches!(self.peek(), Some(' ') | Some('\t')) {
                    self.advance();
                }
            }
            match self.peek() {
                None => return Ok(None),
                Some('\n') => {
                    // 空白行（含 tab）也计入折行数。
                    breaks += 1;
                    self.advance();
                }
                Some('#') => return Ok(None),
                Some(_) => {
                    // yaml 的 continueScalar：第 0 列的 `---`/`...` 会终止 plain scalar。
                    if spaces == 0 && !after_tab && self.at_block_document_marker() {
                        return Ok(None);
                    }
                    // 续行缩进只要 >= indentNext（本 scalar 的最小缩进）。
                    if after_tab || spaces >= min_indent {
                        return Ok(Some(breaks));
                    }
                    return Ok(None);
                }
            }
        }
    }
}
