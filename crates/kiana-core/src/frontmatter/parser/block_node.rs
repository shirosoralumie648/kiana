use serde_json::Value;

use super::{FlowContext, FlowKind, FrontmatterError, Parser};

impl Parser<'_> {
    /// 解析一个块上下文的节点（可先带 `&anchor` / `!tag` 属性）。
    ///
    /// 参数：
    /// - `indent`：当前块的缩进；独占一行的属性只有在后续节点缩进 `>= indent` 时才
    ///   作用于该节点，否则属性节点的值为 null；
    /// - `parent`：所在块集合的缩进（`None` 表示文档根），用于跳过空行/注释以及给
    ///   独占一行的 block scalar 提供缩进基准；
    /// - `plain_min_indent`：plain scalar 续行所需的最小缩进；
    /// - `at_root`：是否文档根节点。根节点允许 block scalar 内容缩进 0，并由第 0 列
    ///   的 `---`/`...` 终止；集合内节点没有这些特例。
    ///
    /// 属性分两种：独占一行时直接作用于后面的节点；与节点同一行时先存进
    /// `pending_node_props`，由 `try_parse_mapping_key` 决定它属于第一个 key
    /// （`&x a: 1` 的 anchor 属于 key `a`）还是节点本身。
    pub(super) fn parse_block_node(
        &mut self,
        indent: usize,
        parent: Option<usize>,
        plain_min_indent: usize,
        at_root: bool,
    ) -> Result<Value, FrontmatterError> {
        self.skip_inline_spaces();
        let props = self.parse_properties()?;
        self.skip_inline_spaces();
        self.reject_alias_props(&props)?;
        if props.is_some() && matches!(self.peek(), None | Some('\n') | Some('#')) {
            // 属性独占一行：节点在后续行上（yaml 允许 `&x` / `!tag` 与节点分行）。
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(parent.unwrap_or(0))?;
            self.reject_alias_props(&props)?;
            if self.eof() {
                self.last_scalar_text = None;
                return self.apply_props(props, Value::Null);
            }
            let current = self.current_indent();
            if current >= indent {
                let value = self.parse_block_node(current, parent, plain_min_indent, at_root)?;
                return self.apply_props(props, value);
            }
            self.last_scalar_text = None;
            return self.apply_props(props, Value::Null);
        }
        if props.is_some() {
            // 与第一个 key 同一行的属性属于**第一个 key**（yaml 的 CST 会把它们移到
            // key 的 token 序列里）；try_parse_mapping_key 会消费掉它们。只有当节点
            // 不是块映射时才由这里应用到节点本身。
            self.pending_node_props = props;
            let value = self.parse_block_node_inner(indent, parent, plain_min_indent, at_root)?;
            let props = self.pending_node_props.take();
            return self.apply_props(props, value);
        }
        self.parse_block_node_inner(indent, parent, plain_min_indent, at_root)
    }

    /// `parse_block_node` 去掉属性后的实际分派：按首字符选择 flow 集合、block
    /// scalar、块序列、显式/隐式映射、别名或标量。
    ///
    /// `[`/`{` 与其它标量都会先用 `try_parse_mapping_key` 试读一次：能读出 `key:` 就
    /// 按块映射解析（`[1]: v`、`a: b`），否则 `restore` 回起点按值解析。这是块映射
    /// 与 flow 值共用同一入口的判定方式。
    fn parse_block_node_inner(
        &mut self,
        indent: usize,
        parent: Option<usize>,
        plain_min_indent: usize,
        at_root: bool,
    ) -> Result<Value, FrontmatterError> {
        self.last_scalar_text = None;
        match self.peek() {
            None => Ok(Value::Null),
            Some('[') | Some('{') => {
                // 先尝试把 flow 集合当作块映射的 key（`[1]: v` / `{a: 1}: v`）；
                // 不是 key（后面没有 `:`）时恢复并当作普通 flow 值。
                let state = self.state();
                if let Some(key) = self.try_parse_mapping_key(parent.unwrap_or(indent))? {
                    return self.parse_block_mapping(indent, Some(key));
                }
                self.restore(state);
                let context = if at_root {
                    FlowContext::Root
                } else {
                    parent.map_or(FlowContext::Root, FlowContext::block)
                };
                let value = self.parse_flow_node(context, FlowKind::Sequence)?;
                self.expect_end_of_inline_value()?;
                Ok(value)
            }
            Some('|') | Some('>') => self.parse_block_scalar(parent.unwrap_or(indent), at_root),
            Some('-') if self.line_starts_sequence_entry() => self.parse_block_sequence(indent),
            Some('?') if self.at_explicit_key_start() => self.parse_block_mapping(indent, None),
            Some('*') => self.parse_alias(),
            Some(_) => {
                let state = self.state();
                if let Some(key) = self.try_parse_mapping_key(parent.unwrap_or(indent))? {
                    return self.parse_block_mapping(indent, Some(key));
                }
                self.restore(state);
                match self.peek() {
                    Some('"') | Some('\'') => {
                        let value = Value::String(self.parse_quoted_scalar(parent)?);
                        self.expect_end_of_inline_value()?;
                        Ok(value)
                    }
                    _ => {
                        let start = self.position();
                        self.parse_plain_scalar(plain_min_indent, start)
                    }
                }
            }
        }
    }

    /// 解析一个可能内联在 `key: ` / `- ` 之后的节点；`parent_indent` 是所在块集合的缩进。
    pub(super) fn parse_inline_node(
        &mut self,
        parent_indent: usize,
    ) -> Result<Value, FrontmatterError> {
        self.skip_inline_spaces();
        let props = self.parse_properties()?;
        self.skip_inline_spaces();
        self.reject_alias_props(&props)?;
        if props.is_some() && matches!(self.peek(), None | Some('\n') | Some('#')) {
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(parent_indent)?;
            self.reject_alias_props(&props)?;
            if self.eof() {
                self.last_scalar_text = None;
                return self.apply_props(props, Value::Null);
            }
            let current = self.current_indent();
            if current > parent_indent {
                self.pending_key_start = None;
                let value = if matches!(self.peek(), Some('|') | Some('>')) {
                    self.parse_block_scalar(parent_indent, false)?
                } else {
                    self.parse_block_node(current, Some(parent_indent), parent_indent + 1, false)?
                };
                return self.apply_props(props, value);
            }
            // 评审回归：这里**不能**把同缩进的 `- ` 序列当作属性节点的值。属性节点是
            // 序列项本身（`- &x`），下一行同缩进的 `- b` 是兄弟项；yaml 给
            // `a:\n  - &x\n  - b` 的结果是 `[null, "b"]`，而不是 `[["b"]]`。
            // （映射值的同缩进序列由 `parse_mapping_value` 处理，不经过本函数。）
            self.last_scalar_text = None;
            return self.apply_props(props, Value::Null);
        }
        let value = self.parse_inline_value(parent_indent)?;
        self.apply_props(props, value)
    }

    /// 解析 `key: ` / `- ` 之后同一行上的值（节点属性由调用方先处理）。
    ///
    /// `parent_indent` 是所在块集合的缩进，传给 flow 上下文与引号/plain scalar 的
    /// 续行缩进检查。空输入返回 `Null`（`key:` 后直接换行的情况由调用方另行处理，
    /// 这里只兜底 EOF）。
    pub(super) fn parse_inline_value(
        &mut self,
        parent_indent: usize,
    ) -> Result<Value, FrontmatterError> {
        self.last_scalar_text = None;
        match self.peek() {
            None => Ok(Value::Null),
            Some('[') | Some('{') => {
                let value =
                    self.parse_flow_node(FlowContext::block(parent_indent), FlowKind::Sequence)?;
                self.expect_end_of_inline_value()?;
                Ok(value)
            }
            Some('|') | Some('>') => self.parse_block_scalar(parent_indent, false),
            Some('"') | Some('\'') => {
                let value = Value::String(self.parse_quoted_scalar(Some(parent_indent))?);
                self.expect_end_of_inline_value()?;
                Ok(value)
            }
            Some('*') => self.parse_alias(),
            Some(_) => {
                let start = self.position();
                self.parse_plain_scalar(parent_indent + 1, start)
            }
        }
    }

    /// 内联值结束后：只允许行内空白、注释或行尾。
    pub(super) fn expect_end_of_inline_value(&mut self) -> Result<(), FrontmatterError> {
        self.skip_inline_spaces();
        match self.peek() {
            None | Some('\n') => Ok(()),
            Some('#') => {
                self.skip_to_line_end();
                Ok(())
            }
            Some(_) => {
                let position = self.position();
                let (message, end) = self.unexpected_token_at(position, false);
                Err(self.error_span(message, position, end))
            }
        }
    }
}
