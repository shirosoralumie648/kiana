use serde_json::{Map, Value};

use super::super::keys::{
    KeyId, KeyInfo, js_order_object, key_info_from_value, resolve_plain_scalar_key,
};
use super::{FrontmatterError, Parser, Position};

/// flow 集合的种类：序列 `[...]` 或映射 `{...}`。闭合错误文案与缩进检查按它区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlowKind {
    Sequence,
    Map,
}

/// flow 集合所处的块上下文：`Root` 时内容行不受缩进限制（错误文案也不同）；
/// `Block { indent, level }` 时内容行必须比所在块集合缩进更深（`indent` 为块集合缩进），
/// 且只有最外层 flow（`level == 1`）允许闭合括号出现在 `indentNext - 1` 的缩进上
/// （yaml lexer 的 `atFlowEndMarker` 特例）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FlowContext {
    Root,
    Block { indent: usize, level: usize },
}

impl FlowContext {
    pub(super) fn block(indent: usize) -> Self {
        // `level` 是“进入该集合内部后 lexer 的 flowLevel”：块上下文本身没有打开的
        // flow 集合，所以从 0 开始，`parse_flow_node` 打开集合时再 +1。
        FlowContext::Block { indent, level: 0 }
    }

    fn nested(self) -> Self {
        match self {
            FlowContext::Root => FlowContext::Root,
            FlowContext::Block { indent, level } => FlowContext::Block {
                indent,
                level: level + 1,
            },
        }
    }

    fn indent_limit(self) -> Option<usize> {
        match self {
            FlowContext::Root => None,
            FlowContext::Block { indent, .. } => Some(indent),
        }
    }

    /// 该缩进的行是否可能是内容行。
    pub(super) fn allows_content(self, spaces: usize) -> bool {
        match self {
            FlowContext::Root => true,
            FlowContext::Block { indent, .. } => spaces > indent,
        }
    }

    /// 该缩进的行是否允许是流的闭合括号（yaml 只对最外层 flow 放宽一格）。
    pub(super) fn allows_closer(self, spaces: usize) -> bool {
        match self {
            FlowContext::Root => true,
            FlowContext::Block { indent, level } => {
                spaces > indent || (level == 1 && spaces == indent)
            }
        }
    }
}

impl Parser<'_> {
    /// 按 flow 是否位于块集合内，选择 yaml 的两种闭合错误文案
    /// （“must end with a ]” 与 “must be sufficiently indented and end with a ]”）。
    pub(super) fn unclosed_flow_error(
        &self,
        context: FlowContext,
        kind: FlowKind,
        position: Position,
    ) -> FrontmatterError {
        let message = match (kind, context) {
            (FlowKind::Sequence, FlowContext::Root) => "Flow sequence must end with a ]",
            (FlowKind::Map, FlowContext::Root) => "Flow map must end with a }",
            (FlowKind::Sequence, FlowContext::Block { .. }) => {
                "Flow sequence in block collection must be sufficiently indented and end with a ]"
            }
            (FlowKind::Map, FlowContext::Block { .. }) => {
                "Flow map in block collection must be sufficiently indented and end with a }"
            }
        };
        self.error(message, position)
    }

    /// 跳过 flow 集合内的空白、注释与换行，并检查续行缩进。
    ///
    /// yaml 的 lexer 只用**空格**计算 flow 内容缩进（tab 不计入 `indentValue`）：
    /// 行首 tab 后的空行或注释行整体跳过；若后面还有内容，则按已消费的空格数判断
    /// 该行是否缩进足够。不满足 `FlowContext::allows_content` 时直接返回 unclosed
    /// flow 错误（最外层 flow 的闭合括号允许与块缩进齐平，由 `allows_closer` 决定）。
    fn skip_flow_whitespace(
        &mut self,
        context: FlowContext,
        kind: FlowKind,
    ) -> Result<(), FrontmatterError> {
        loop {
            match self.peek() {
                Some(' ') | Some('\t') => {
                    self.advance();
                }
                Some('#') => {
                    self.skip_to_line_end();
                }
                Some('\n') => {
                    self.advance();
                    let mut spaces = 0usize;
                    while self.peek() == Some(' ') {
                        self.advance();
                        spaces += 1;
                    }
                    // 行首的空格/tab 空白：yaml 只用**空格**计算 flow 内容的缩进
                    // （lexer 的 `indentValue`）；tab 之后若是空行/注释行则整个跳过，
                    // 若是内容则按空格数做缩进检查（`a: [1,\n  \t2]` 合法，
                    // `a: [1,\n\t2]` 报 unclosed flow）。
                    while matches!(self.peek(), Some(' ') | Some('\t')) {
                        self.advance();
                    }
                    match self.peek() {
                        None => return Ok(()),
                        Some('\n') => continue,
                        Some('#') => continue,
                        Some(character) => {
                            let closer = character == ']' || character == '}';
                            if !context.allows_content(spaces)
                                && !(closer && context.allows_closer(spaces))
                            {
                                let position = self.position();
                                return Err(self.unclosed_flow_error(context, kind, position));
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// flow 节点：可带 `&anchor` / `!tag` 属性；`*alias` 解析为锚点值。
    pub(super) fn parse_flow_node(
        &mut self,
        context: FlowContext,
        kind: FlowKind,
    ) -> Result<Value, FrontmatterError> {
        self.last_plain_key = None;
        self.skip_inline_spaces();
        let props = self.parse_properties()?;
        self.skip_inline_spaces();
        self.reject_alias_props(&props)?;
        let scalar_like = !matches!(self.peek(), Some('[') | Some('{'));
        let value = match self.peek() {
            Some('[') => self.parse_flow_sequence(context.nested())?,
            Some('{') => self.parse_flow_map(context.nested())?,
            Some('"') | Some('\'') => {
                Value::String(self.parse_quoted_scalar(context.indent_limit())?)
            }
            Some('*') => self.parse_alias()?,
            Some('-') if self.flow_block_indicator_ahead() => {
                // yaml 把 flow 里的 `- ` 当作 seq-item-ind，进而组成 block-seq →
                // resolveFlowCollection 报 BLOCK_IN_FLOW。
                let start = self.position();
                let mut width = 1usize;
                while matches!(self.peek_at(width), Some(' ') | Some('\t')) {
                    width += 1;
                }
                return Err(self.error_span(
                    "Block collections are not allowed within flow collections",
                    start,
                    (start.0, start.1 + width),
                ));
            }
            _ => {
                let start = self.position();
                let reserved = match self.peek() {
                    Some('@') => Some("Plain value cannot start with reserved character @"),
                    Some('`') => Some("Plain value cannot start with reserved character `"),
                    Some('%') => {
                        Some("Plain value cannot start with directive indicator character %")
                    }
                    Some('|') => Some("Plain value cannot start with block scalar indicator |"),
                    Some('>') => Some("Plain value cannot start with block scalar indicator >"),
                    _ => None,
                };
                if let Some(message) = reserved {
                    return Err(self.error(message, start));
                }
                let text = self.parse_flow_plain_scalar(context, kind)?;
                let (value, key_info) = resolve_plain_scalar_key(&text);
                self.last_scalar_text = Some(text);
                self.last_plain_key = Some((value.clone(), key_info));
                value
            }
        };
        // 嵌套集合的解析会覆盖这个标志，返回前恢复成当前节点自己的形态。
        self.last_node_scalar_like = scalar_like;
        self.apply_props(props, value)
    }

    /// `-` 是否是 flow 里的块序列指示符（后跟空白或 flow 指示符）。
    fn flow_block_indicator_ahead(&self) -> bool {
        matches!(
            self.peek_at(1),
            None | Some(' ')
                | Some('\t')
                | Some('\n')
                | Some(',')
                | Some('[')
                | Some(']')
                | Some('{')
                | Some('}')
        )
    }

    /// flow 键信息：plain scalar 保留解析时的值身份与 JS 文案（含 `Infinity`/`NaN`）。
    fn flow_key_info(&self, value: &Value) -> KeyInfo {
        if let Some((plain_value, info)) = &self.last_plain_key
            && plain_value == value
        {
            return info.clone();
        }
        key_info_from_value(value)
    }

    /// flow 集合里的显式键指示符 `?`（yaml 的 explicit-key-ind）：只表示后面是 key。
    /// 返回是否消费了 `?` —— flow 序列里它总是构成一个 pair（`[? a]` → `[{"a":null}]`）。
    ///
    /// yaml lexer 在 flow 里把后跟 flow 指示符（`,[]{}`）的 `?` 也当作 indicator
    /// （`[?]`、`[?, 1]`），块上下文则只认空白/EOL。
    fn consume_flow_explicit_key(&mut self) -> bool {
        if self.peek() == Some('?')
            && matches!(
                self.peek_at(1),
                None | Some(' ')
                    | Some('\t')
                    | Some('\n')
                    | Some(',')
                    | Some('[')
                    | Some(']')
                    | Some('{')
                    | Some('}')
            )
        {
            self.advance();
            self.skip_inline_spaces();
            return true;
        }
        false
    }

    /// 解析 flow 序列 `[a, b]`。
    ///
    /// 元素后跟 `:` 时变成单键映射（`[a: b]` → `[{"a": b}]`）；`? ` 显式 key 即使
    /// 没有 `:` 也产生 `{"key": null}`（`[? a]`）。缺少逗号时按元素形态区分文案：
    /// 标量元素报 “Missing , or : between flow sequence items”，集合元素留给
    /// node-end 错误。闭合失败按 `context` 选择 unclosed flow 文案。
    fn parse_flow_sequence(&mut self, context: FlowContext) -> Result<Value, FrontmatterError> {
        self.advance(); // '['
        let mut items: Vec<Value> = Vec::new();

        loop {
            self.skip_flow_whitespace(context, FlowKind::Sequence)?;
            if self.eof() {
                let position = self.position();
                return Err(self.unclosed_flow_error(context, FlowKind::Sequence, position));
            }
            match self.peek() {
                Some(']') => {
                    self.advance();
                    return Ok(Value::Array(items));
                }
                Some(',') => return Err(self.error_here("Unexpected , in flow sequence")),
                _ => {}
            }

            let explicit_key = self.consume_flow_explicit_key();
            let item = self.parse_flow_node(context, FlowKind::Sequence)?;
            let item_scalar_like = self.last_node_scalar_like;
            let item_key = self.flow_key_info(&item);
            self.skip_flow_whitespace(context, FlowKind::Sequence)?;
            let mut is_pair = false;

            if self.peek() == Some(':') {
                self.advance();
                self.skip_flow_whitespace(context, FlowKind::Sequence)?;
                let value_start = self.position();
                let value = match self.peek() {
                    Some(',') | Some(']') | Some('}') | None => Value::Null,
                    _ => self.parse_flow_node(context, FlowKind::Sequence)?,
                };
                if self.peek() == Some(':') {
                    return Err(self.error_span(
                        "Block collections are not allowed within flow collections",
                        value_start,
                        (value_start.0, value_start.1 + 1),
                    ));
                }
                let mut map = Map::new();
                map.insert(item_key.text, value);
                items.push(Value::Object(map));
                is_pair = true;
            } else if explicit_key {
                // `?` 显式 key 即使没有 `:` 也是 pair（值为 null）：
                // `[? a]` → `[{"a": null}]`，`[? ]` → `[{"": null}]`。
                let mut map = Map::new();
                map.insert(item_key.text, Value::Null);
                items.push(Value::Object(map));
                is_pair = true;
            } else {
                items.push(item);
            }

            self.skip_flow_whitespace(context, FlowKind::Sequence)?;
            match self.peek() {
                Some(',') => {
                    self.advance();
                }
                Some(']') => {
                    self.advance();
                    return Ok(Value::Array(items));
                }
                None => {
                    let position = self.position();
                    return Err(self.unclosed_flow_error(context, FlowKind::Sequence, position));
                }
                Some(_) => {
                    let position = self.position();
                    // 标量 item 后直接跟下一个 token（没有 `,`）：yaml 把这个 token 当作
                    // 该 item 的 value，报 “Missing , or : between flow sequence items”。
                    if item_scalar_like && !is_pair {
                        return Err(
                            self.error("Missing , or : between flow sequence items", position)
                        );
                    }
                    let (message, end) = self.unexpected_token_at(position, true);
                    return Err(self.error_span(message, position, end));
                }
            }
        }
    }

    /// 解析 flow 映射 `{a: 1}`。
    ///
    /// 键按 YAML 值身份查重（与块映射相同）；没有 `:` 时值为 null，但标量键后直接
    /// 出现下一个 token 会报 “Missing , or : between flow map items”。缩进检查与
    /// 闭合错误分别由 `skip_flow_whitespace` / `unclosed_flow_error` 负责。
    fn parse_flow_map(&mut self, context: FlowContext) -> Result<Value, FrontmatterError> {
        self.advance(); // '{'
        let mut map: Map<String, Value> = Map::new();
        let mut seen_keys: Vec<KeyId> = Vec::new();

        loop {
            self.skip_flow_whitespace(context, FlowKind::Map)?;
            if self.eof() {
                let position = self.position();
                return Err(self.unclosed_flow_error(context, FlowKind::Map, position));
            }
            match self.peek() {
                Some('}') => {
                    self.advance();
                    return Ok(Value::Object(js_order_object(map)));
                }
                Some(',') => return Err(self.error_here("Unexpected , in flow map")),
                _ => {}
            }

            self.consume_flow_explicit_key();
            let key_position = self.position();
            let key_value = self.parse_flow_node(context, FlowKind::Map)?;
            let key_scalar_like = self.last_node_scalar_like;
            let key = self.flow_key_info(&key_value);
            self.skip_flow_whitespace(context, FlowKind::Map)?;

            let value = if self.peek() == Some(':') {
                self.advance();
                self.skip_flow_whitespace(context, FlowKind::Map)?;
                let value_start = self.position();
                let value = match self.peek() {
                    Some(',') | Some('}') | Some(']') | None => Value::Null,
                    _ => self.parse_flow_node(context, FlowKind::Map)?,
                };
                if self.peek() == Some(':') {
                    return Err(self.error_span(
                        "Block collections are not allowed within flow collections",
                        value_start,
                        (value_start.0, value_start.1 + 1),
                    ));
                }
                value
            } else {
                // 标量 key 后直接跟下一个 token（没有 `:` 也没有 `,`）：yaml 把它当作
                // 该 item 的 value，报 MISSING_CHAR（flow 集合 key 则留给 node-end 错误）。
                if key_scalar_like && matches!(self.peek(), Some(c) if !matches!(c, ',' | '}')) {
                    let position = self.position();
                    return Err(self.error("Missing , or : between flow map items", position));
                }
                Value::Null
            };

            if seen_keys.contains(&key.id) {
                return Err(self.error("Map keys must be unique", key_position));
            }
            seen_keys.push(key.id);
            map.insert(key.text, value);

            self.skip_flow_whitespace(context, FlowKind::Map)?;
            match self.peek() {
                Some(',') => {
                    self.advance();
                }
                Some('}') => {
                    self.advance();
                    return Ok(Value::Object(js_order_object(map)));
                }
                None => {
                    let position = self.position();
                    return Err(self.unclosed_flow_error(context, FlowKind::Map, position));
                }
                Some(_) => {
                    let position = self.position();
                    let (message, end) = self.unexpected_token_at(position, true);
                    return Err(self.error_span(message, position, end));
                }
            }
        }
    }
}
