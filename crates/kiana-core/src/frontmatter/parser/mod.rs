use serde_json::Value;

use super::error::{Position, make_error};
use super::keys::KeyInfo;
use super::{ErrorKind, FrontmatterError};

mod block_collection;
mod block_node;
mod block_scalar;
mod document;
mod flow;
mod flow_plain_scalar;
mod mapping_key;
mod plain_scalar;
mod properties;
mod quoted_scalar;

use flow::{FlowContext, FlowKind};

/// 解析 YAML 子集（`yaml.parse` 的等价物；错误消息见模块文档）。
pub(super) fn parse_yaml(source: &str) -> Result<Value, FrontmatterError> {
    let mut parser = Parser::new(source);
    let value = parser.parse_document()?;
    // yaml 的 `parse()` 先抛组合阶段的错误；只有组合成功后才在 `toJS()` 解析别名，
    // 因此未定义锚点的错误要等整个文档解析成功后再报（且无位置信息）。
    if let Some(name) = parser.unresolved_alias.take() {
        return Err(FrontmatterError::unresolved_alias(&name));
    }
    Ok(value)
}

/// 节点属性 `&anchor` / `!tag`（可同时出现，顺序任意）。
#[derive(Clone, Default)]
struct NodeProps {
    anchor: Option<AnchorProp>,
    /// `(tag 源码, 起始位置, UTF-16 长度)`。
    tag: Option<(String, Position, usize)>,
}

/// `&name` 的锚点属性（保留位置/长度用于 `A node can have at most one anchor` 的定位）。
#[derive(Clone)]
struct AnchorProp {
    name: String,
    /// 锚点 token 起点（`&` 的位置）。
    #[allow(dead_code)]
    position: Position,
    /// 锚点 token 的 UTF-16 长度（含 `&`）。
    length: usize,
}

/// yaml 的 anchor 名字符集：除空白（空格/tab/换行/回车）、`,` 与 flow 指示符
/// `[]{}` 之外都算。
fn is_anchor_char(c: char) -> bool {
    !matches!(c, ' ' | ',' | '[' | ']' | '{' | '}' | '\n' | '\r' | '\t')
}

/// yaml 包 `tagChars` 的字符集合。
fn is_tag_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-#;/?:@&=+$_.!~*'()".contains(c)
}

/// 手写递归下降解析器。`Clone` 只用于 tab 缩进处的无副作用探测
/// （[`Parser::line_starts_block_collection`]）。
#[derive(Clone)]
struct Parser<'a> {
    /// 输入按 `char` 切分后的序列；`pos` 是它的下标（不是字节或 UTF-16 下标）。
    chars: Vec<char>,
    /// `Parser::new` 收到的输入按 `\n` 切分的结果，供错误构造使用：`make_error`
    /// 提取错误片段，`source_end_position` 计算文档结束位置（multi-doc 错误的 span 末端）。
    lines: Vec<&'a str>,
    /// `chars` 中的当前位置。
    pos: usize,
    /// 1-based 行号。
    line: usize,
    /// 1-based 列号，按 UTF-16 code unit 累加（见 `advance`）。
    column: usize,
    /// 已解析的锚点（yaml 的 anchor 语义：后定义覆盖先定义）。
    anchors: std::collections::HashMap<String, Value>,
    /// 最近一个叶子标量的原始文本（tag 显式指定时用它做解析）。
    last_scalar_text: Option<String>,
    /// 最近一次 flow plain scalar 的键信息（文本 + YAML 值身份，见 `resolve_plain_scalar_key`）。
    last_plain_key: Option<(Value, KeyInfo)>,
    /// 最近解析的 flow 节点是否是“标量类”token（plain/quoted/alias），而不是
    /// `[`/`{` 集合 —— flow 集合里少写 `,`/`:` 时的错误文案按此区分
    /// （resolveFlowCollection 的 “Missing , or : between … items”）。
    last_node_scalar_like: bool,
    /// 刚解析完的 block scalar 在 yaml token 模型里的结束行（见 `parse_block_mapping`）。
    last_block_scalar_end: Option<usize>,
    /// 最近一次 block plain scalar 是否跨行（yaml 的 MULTILINE_IMPLICIT_KEY 判定）。
    last_plain_scalar_multiline: bool,
    /// 最近一次 quoted scalar 是否跨行（yaml 的 MULTILINE_IMPLICIT_KEY 判定）。
    last_quoted_multiline: bool,
    /// 第一个未解析的别名。yaml 的 `parse()` 先抛组合阶段的错误，只有组合全部成功
    /// 才在 `toJS()` 里抛 “Unresolved alias”；这里同样把该错误推迟到解析结束。
    unresolved_alias: Option<String>,
    /// 上一对键值的值为空时，行尾换行在 yaml token 模型里算作**下一个键**的起始属性，
    /// 因此下一个键的 keyStart 落在上一行行尾（错误定位用）。只对**同一个块映射**里
    /// 同缩进的兄弟键生效（嵌套块节点的 key 有各自的 token 起点）。
    pending_key_start: Option<(Position, usize)>,
    /// 最近一次 `parse_properties` 消费的属性的起始位置（plain scalar 的
    /// “Nested mappings” 错误定位在属性起点，见 resolve-block-map 的 offset）。
    props_start: Option<Position>,
    /// 上一对键值中，值是否是在后续行上的块节点（影响下一个 key 的 MULTILINE 判定）。
    last_value_block: bool,
    /// 正在解析 `? ` 显式 key 的节点：plain scalar 在续行行首遇到 `: ` 时结束
    /// （该 `: ` 是显式 key 的 map-value-ind，而不是 “Nested mappings”）。
    explicit_key_plain: bool,
    /// 与节点同一行、位于节点之前的 `&anchor`/`!tag`。yaml 的 CST 会把它们移到
    /// **块映射第一个 key** 的 token 序列里（`&x a: 1` 的 anchor 属于 key `a`，
    /// 之后 `*x` 解析为 `"a"`；而独占一行的属性属于映射节点本身）。
    pending_node_props: Option<NodeProps>,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            chars: source.chars().collect(),
            lines: source.split('\n').collect(),
            pos: 0,
            line: 1,
            column: 1,
            anchors: std::collections::HashMap::new(),
            last_scalar_text: None,
            last_plain_key: None,
            last_node_scalar_like: true,
            last_block_scalar_end: None,
            last_plain_scalar_multiline: false,
            last_quoted_multiline: false,
            unresolved_alias: None,
            pending_key_start: None,
            props_start: None,
            last_value_block: false,
            explicit_key_plain: false,
            pending_node_props: None,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn eof(&self) -> bool {
        self.pos >= self.chars.len()
    }

    fn advance(&mut self) -> Option<char> {
        let c = *self.chars.get(self.pos)?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            // `yaml` 包按 JS 字符串索引（UTF-16 code unit）计列号（`lineCounter`），
            // 因此非 BMP 字符占 2 列。
            self.column += c.len_utf16();
        }
        Some(c)
    }

    fn position(&self) -> Position {
        (self.line, self.column)
    }

    fn state(&self) -> (usize, usize, usize) {
        (self.pos, self.line, self.column)
    }

    fn restore(&mut self, state: (usize, usize, usize)) {
        self.pos = state.0;
        self.line = state.1;
        self.column = state.2;
    }

    fn error(&self, message: impl Into<String>, position: Position) -> FrontmatterError {
        make_error(message.into(), &self.lines, position.0, position.1, None)
    }

    /// “Nested mappings” 错误（序列项里的跨行 plain key 会被调用方转换成 MULTILINE）。
    fn nested_mapping_error(&self, position: Position) -> FrontmatterError {
        let mut error = self.error(
            "Nested mappings are not allowed in compact mappings",
            position,
        );
        error.kind = ErrorKind::NestedMapping;
        error
    }

    /// 带 yaml token 区间的错误（插入符覆盖 `start..end` 的长度）。
    fn error_span(
        &self,
        message: impl Into<String>,
        start: Position,
        end: Position,
    ) -> FrontmatterError {
        make_error(message.into(), &self.lines, start.0, start.1, Some(end))
    }

    fn error_here(&self, message: impl Into<String>) -> FrontmatterError {
        self.error(message, self.position())
    }

    // -- whitespace helpers -------------------------------------------------

    fn skip_inline_spaces(&mut self) {
        while matches!(self.peek(), Some(' ') | Some('\t')) {
            self.advance();
        }
    }

    fn skip_to_line_end(&mut self) {
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.advance();
        }
    }

    /// 跳过空行/注释行，停在下一行第一个非空白字符（或 EOF）。
    ///
    /// yaml 的 lexer 把行首空格与 tab 分成两个 token（`pushSpaces(false)` 只吃空格，
    /// 之后 `pushSpaces(true)` 从第一个 tab 起吃掉连续空格/tab）；tab 只有在作为
    /// **内容的缩进**时才由 `resolveProps` 报 `Tabs are not allowed as indentation`：
    ///
    /// - 空行（包括只有 tab/空格的行）和 tab 后面的注释行是合法的；
    /// - tab 后面跟内容时，若 tab 所在列（0 基）<= 所在块集合的缩进，或内容会开始一个
    ///   block map / block sequence，则报错；否则 tab 只是缩进空白（`a:\n  \tfoo`
    ///   的值是 `"foo"`）。
    ///
    /// `parent_indent` 是所在块集合的缩进（文档根为 0）。
    fn skip_blank_and_comment_lines(
        &mut self,
        parent_indent: usize,
    ) -> Result<(), FrontmatterError> {
        loop {
            while self.peek() == Some(' ') {
                self.advance();
            }
            let mut tab: Option<(Position, usize)> = None;
            if self.peek() == Some('\t') {
                let start = self.position();
                let mut width = 0usize;
                while let Some(c @ (' ' | '\t')) = self.peek() {
                    width += c.len_utf16();
                    self.advance();
                }
                tab = Some((start, width));
            }
            match self.peek() {
                None => return Ok(()),
                Some('\n') => {
                    // 空行（含 tab-only）——tab 不算缩进错误。
                    self.advance();
                }
                Some('#') => {
                    // tab 后面的注释行。
                    self.skip_to_line_end();
                }
                Some(_) => {
                    if let Some((start, width)) = tab {
                        let tab_indent = start.1 - 1;
                        if tab_indent <= parent_indent
                            || self.line_starts_block_collection(parent_indent)
                        {
                            return Err(self.error_span(
                                "Tabs are not allowed as indentation",
                                start,
                                (start.0, start.1 + width),
                            ));
                        }
                    }
                    return Ok(());
                }
            }
        }
    }

    /// tab 缩进后的内容是否会开始一个 block map / block sequence
    /// （yaml `resolveProps` 的 `next?.type === 'block-map' || 'block-seq'`）。
    ///
    /// 用 clone 出来的解析器做一次无副作用的 key 探测；flow 集合不会在这里报
    /// TAB_AS_INDENT（yaml 的 `next` 是 flow-collection token）。
    fn line_starts_block_collection(&mut self, parent_indent: usize) -> bool {
        if self.line_starts_sequence_entry() {
            return true;
        }
        if self.peek() == Some('?')
            && matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n'))
        {
            return true;
        }
        // anchor/tag token 出现在 props 列表里时，yaml 的 `if (tab)` 检查立即报错。
        if matches!(self.peek(), Some('&') | Some('!')) {
            return true;
        }
        if matches!(self.peek(), Some('[') | Some('{')) {
            return false;
        }
        let mut probe = self.clone();
        matches!(probe.try_parse_mapping_key(parent_indent), Ok(Some(_)))
    }

    /// 当前行缩进（调用时位于该行第一个非空白字符）。
    fn current_indent(&self) -> usize {
        self.column - 1
    }

    fn line_starts_sequence_entry(&self) -> bool {
        self.peek() == Some('-')
            && matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n'))
    }

    /// yaml 的 token 模型里，行内值（plain/quoted/flow）的 range 结束落在哪一行：
    /// 行尾换行、同行注释都会把结束行推到下一行；下一行开头的注释则留在本行。
    fn inline_value_end_line(&self) -> usize {
        match self.peek() {
            Some('\n') => self.line + 1,
            Some('#') if self.column > 1 => self.line + 1,
            _ => self.line,
        }
    }

    /// 文档结束标记 `...`（只在第 1 列生效）。
    fn at_document_end_marker(&self) -> bool {
        self.peek() == Some('.')
            && self.peek_at(1) == Some('.')
            && self.peek_at(2) == Some('.')
            && matches!(self.peek_at(3), None | Some(' ') | Some('\t') | Some('\n'))
    }

    /// 文档开始标记 `---`（只在第 1 列生效）。
    fn at_document_start_marker(&self) -> bool {
        self.peek() == Some('-')
            && self.peek_at(1) == Some('-')
            && self.peek_at(2) == Some('-')
            && matches!(self.peek_at(3), None | Some(' ') | Some('\t') | Some('\n'))
    }

    /// 第 1 列的文档标记 `---` / `...`（yaml 的 continueScalar 用它终止 plain scalar）。
    fn at_block_document_marker(&self) -> bool {
        let marker = match self.peek() {
            Some(c @ ('-' | '.')) => c,
            _ => return false,
        };
        self.peek_at(1) == Some(marker)
            && self.peek_at(2) == Some(marker)
            && matches!(self.peek_at(3), None | Some(' ') | Some('\t') | Some('\n'))
    }
}
