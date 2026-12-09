use serde_json::{Map, Value};

use super::super::keys::{KeyId, KeyInfo, js_order_object};
use super::{ErrorKind, FrontmatterError, Parser};

impl Parser<'_> {
    /// 解析一个块映射（缩进为 `indent`）。`first_key` 是调用方已经消费掉的第一个
    /// 键（紧凑映射 `- a: 1`、`[1]: v` 等）；为 `None` 时从当前位置开始取键。
    ///
    /// 每轮：取键（隐式或 `? ` 显式）→ 按 YAML 值身份查重 → 解析值 → 跳过空行/注释
    /// → 判定下一个 token：缩进相同则继续本映射，缩进更小或遇到文档标记则结束，
    /// 缩进更大则报错。错误插入符通常定位在**上一个值的结束行**（块标量用
    /// `last_block_scalar_end`，行内值用 `inline_value_end_line`），因此块标量结尾的
    /// 空行不会把位置带到下一行。
    ///
    /// 返回值经 `js_order_object` 调整为 JS 对象的键序。
    pub(super) fn parse_block_mapping(
        &mut self,
        indent: usize,
        first_key: Option<KeyInfo>,
    ) -> Result<Value, FrontmatterError> {
        let mut map: Map<String, Value> = Map::new();
        let mut seen_keys: Vec<KeyId> = Vec::new();
        let mut next_key = first_key;
        let mut previous_value_end_line = self.line;

        loop {
            let (key, explicit_value) = match next_key.take() {
                Some(key) => (key, None),
                None => {
                    if self.at_explicit_key_start() {
                        let key = self.parse_explicit_key(indent)?;
                        let value = self.parse_explicit_key_value(indent)?;
                        (key, Some(value))
                    } else if self.line_starts_sequence_entry() {
                        let position = (previous_value_end_line, 1);
                        // 只有第 0 列、上一值是行内值且序列行紧跟其后时，块序列 token 的
                        // start 才含换行（containsNewline → MULTILINE），否则是 BLOCK_AS_IMPLICIT_KEY。
                        let multiline = indent == 0
                            && !self.last_value_block
                            && self.line == previous_value_end_line;
                        let message = if multiline {
                            "Implicit keys need to be on a single line"
                        } else {
                            "A block sequence may not be used as an implicit map key"
                        };
                        return Err(self.error(message, position));
                    } else {
                        (self.parse_required_mapping_key(indent)?, None)
                    }
                }
            };

            if key.multiline {
                return Err(self.error("Implicit keys need to be on a single line", key.position));
            }

            // yaml 包按 YAML 值身份查重（`null` 与 `""`、`1` 与 `"1"` 不同；`NaN` 永不相等）。
            if seen_keys.contains(&key.id) {
                return Err(self.error("Map keys must be unique", key.position));
            }
            seen_keys.push(key.id);

            let value = match explicit_value {
                Some(value) => value,
                None => self.parse_mapping_value(indent, false)?,
            };
            map.insert(key.text, value);
            let value_end_line = self
                .last_block_scalar_end
                .take()
                .unwrap_or_else(|| self.inline_value_end_line());
            previous_value_end_line = value_end_line;

            self.skip_blank_and_comment_lines(indent)?;
            if self.eof() {
                break;
            }
            let current = self.current_indent();
            if current == 0 && (self.at_document_start_marker() || self.at_document_end_marker()) {
                break;
            }
            if current < indent {
                break;
            }
            if current > indent {
                // yaml 包把错误定位在**上一个值的结束偏移**：block scalar 是最后一行内容之后，
                // 中间的空行/注释行不算（见 `parse_block_scalar` 的 `last_block_scalar_end`）。
                let position = (value_end_line, 1);
                if self.line_starts_sequence_entry() {
                    return Err(self.error(
                        "A block sequence may not be used as an implicit map key",
                        position,
                    ));
                }
                return Err(self.error("All mapping items must start at the same column", position));
            }
        }

        Ok(Value::Object(js_order_object(map)))
    }

    fn parse_required_mapping_key(&mut self, indent: usize) -> Result<KeyInfo, FrontmatterError> {
        if let Some(key) = self.try_parse_mapping_key(indent)? {
            return Ok(key);
        }

        // yaml 会先把该位置当作隐式 key 组合出来；若它跨行（或属性后换行），
        // 报 MULTILINE_IMPLICIT_KEY，否则才是 “key 没有值”。key 的位置在
        // 属性之后（yaml 的 keyProps.end）。
        let state = self.state();
        let _props = self.parse_properties()?;
        self.skip_inline_spaces();
        if matches!(self.peek(), None | Some('\n') | Some('#')) {
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(indent)?;
            let position = self.position();
            self.restore(state);
            return Err(self.error("Implicit keys need to be on a single line", position));
        }
        let start = self.position();
        let start_index = self.pos;
        // yaml 的 parseLineStart：只有当行首第二个字符非空时，才会把
        // indentNext 降到本行缩进；否则沿用上层（近似为 map 缩进 + 1）。
        let lowered = !matches!(
            self.chars.get(self.pos + 1).copied(),
            None | Some(' ') | Some('\t') | Some('\n')
        );
        let min_indent = if lowered { indent } else { indent + 1 };
        let parsed = self.parse_plain_scalar(min_indent, start);
        let multiline = self.last_plain_scalar_multiline;
        let end_position = self.position();
        self.restore(state);
        self.last_plain_scalar_multiline = false;
        match parsed {
            Ok(_) if multiline => Err(self.error_span(
                "Implicit keys need to be on a single line",
                start,
                end_position,
            )),
            Err(_) if multiline => Err(self.error_span(
                "Implicit keys need to be on a single line",
                start,
                end_position,
            )),
            // 评审回归：yaml 在 “key 没有值” 之前先报 token 自身的错误
            // （`]`/`}` 的 flow-end、预留字符 `@`/`` ` ``/`%`/`,` 等）。
            Err(error) => Err(error),
            Ok(_) => {
                let token_end = self.plain_token_end_at(start_index, start);
                Err(self.error_span(
                    "Implicit map keys need to be followed by map values",
                    start,
                    token_end,
                ))
            }
        }
    }

    /// 解析 `key:` / `? key\n:` 之后的 value。
    ///
    /// `allow_same_line_sequence`：显式 key 的 `:` 在行首时，`:` 后的 `- ` 是合法的
    /// 块序列（`? a\n: - 1\n  - 2`）；隐式 key 的 `a: - 1` 仍报
    /// `Unexpected block-seq-ind on same line with key`。
    pub(super) fn parse_mapping_value(
        &mut self,
        indent: usize,
        allow_same_line_sequence: bool,
    ) -> Result<Value, FrontmatterError> {
        self.last_block_scalar_end = None;
        self.pending_key_start = None;
        self.last_value_block = false;
        self.skip_inline_spaces();
        let props = self.parse_properties()?;
        self.skip_inline_spaces();
        self.reject_alias_props(&props)?;

        if self.eof() || self.peek() == Some('\n') || self.peek() == Some('#') {
            if self.peek() == Some('\n') {
                self.pending_key_start = Some((self.position(), indent));
            }
            self.skip_to_line_end();
            self.skip_blank_and_comment_lines(indent)?;
            self.reject_alias_props(&props)?;
            if self.eof() {
                self.last_scalar_text = None;
                return self.apply_props(props, Value::Null);
            }
            let current = self.current_indent();
            if current > indent {
                // 嵌套块节点有自己的 token 起点：上一行行尾的换行不属于它的 key。
                self.pending_key_start = None;
                // 独占一行的 block scalar：yaml token 的 indent 是**所在块集合**的缩进，
                // 隐式缩进指示符以此为基准（见 `parse_block_scalar`）。
                let value = if matches!(self.peek(), Some('|') | Some('>')) {
                    self.parse_block_scalar(indent, false)?
                } else {
                    self.parse_block_node(current, Some(indent), indent + 1, false)?
                };
                self.last_value_block = true;
                return self.apply_props(props, value);
            }
            if current == indent && self.line_starts_sequence_entry() {
                self.pending_key_start = None;
                let value = self.parse_block_sequence(indent)?;
                self.last_value_block = true;
                return self.apply_props(props, value);
            }
            self.last_scalar_text = None;
            return self.apply_props(props, Value::Null);
        }

        let value_position = self.position();
        match self.peek() {
            Some('-') if self.line_starts_sequence_entry() => {
                if allow_same_line_sequence {
                    let item_indent = self.current_indent();
                    self.pending_key_start = None;
                    let value = self.parse_block_sequence(item_indent)?;
                    self.last_value_block = true;
                    return self.apply_props(props, value);
                }
                Err(self.error(
                    "Unexpected block-seq-ind on same line with key",
                    value_position,
                ))
            }
            Some('?') | Some(':')
                if matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n')) =>
            {
                Err(self.error(
                    "Nested mappings are not allowed in compact mappings",
                    value_position,
                ))
            }
            _ => {
                let value = self.parse_inline_value(indent)?;
                self.apply_props(props, value)
            }
        }
    }

    // -- sequence -----------------------------------------------------------

    /// 解析块序列（每项以 `- ` 开始，缩进为 `indent`）。
    ///
    /// 项的形态：`-` 后无内容 → null；缩进更深的块节点或 block scalar；同一行紧跟的
    /// `- `（`- - a` 的紧凑嵌套序列，内层缩进取 `current_indent()`，即外层 indent + 2）；
    /// flow 集合；紧凑映射（`- a: 1`）。最后一种失败且错误是 “Nested mappings”、
    /// 同时 plain scalar 跨行时，改报 yaml 的 MULTILINE_IMPLICIT_KEY 文案（见分支内注释）。
    ///
    /// 结束前清空 `last_block_scalar_end`：序列本身不是块标量，不能让最后一项的
    /// 结束行泄漏给外层映射的错误定位。
    pub(super) fn parse_block_sequence(
        &mut self,
        indent: usize,
    ) -> Result<Value, FrontmatterError> {
        let mut items: Vec<Value> = Vec::new();

        loop {
            // 当前位置是 '-'（缩进 == indent）。
            self.advance(); // '-'
            self.skip_inline_spaces();

            if self.eof() || self.peek() == Some('\n') || self.peek() == Some('#') {
                self.skip_to_line_end();
                self.skip_blank_and_comment_lines(indent)?;
                if self.eof() {
                    items.push(Value::Null);
                    break;
                }
                let current = self.current_indent();
                if current > indent {
                    if matches!(self.peek(), Some('|') | Some('>')) {
                        items.push(self.parse_block_scalar(indent, false)?);
                    } else {
                        items.push(self.parse_block_node(
                            current,
                            Some(indent),
                            indent + 1,
                            false,
                        )?);
                    }
                } else {
                    items.push(Value::Null);
                }
            } else if self.line_starts_sequence_entry() {
                let item_indent = self.current_indent();
                items.push(self.parse_block_sequence(item_indent)?);
            } else if matches!(self.peek(), Some('[') | Some('{')) {
                // flow 集合可以作为 compact mapping 的隐式 key（`- [1]: v`）；
                // 后面没有 `:` 时整体是一个序列项。
                let item_indent = self.current_indent();
                let state = self.state();
                if let Some(key) = self.try_parse_mapping_key(indent)? {
                    items.push(self.parse_block_mapping(item_indent, Some(key))?);
                } else {
                    self.restore(state);
                    items.push(self.parse_inline_node(indent)?);
                }
            } else {
                let item_indent = self.current_indent();
                let state = self.state();
                if let Some(key) = self.try_parse_mapping_key(indent)? {
                    items.push(self.parse_block_mapping(item_indent, Some(key))?);
                } else {
                    self.restore(state);
                    match self.parse_inline_node(indent) {
                        Ok(value) => items.push(value),
                        Err(error)
                            if error.kind == ErrorKind::NestedMapping
                                && self.last_plain_scalar_multiline =>
                        {
                            // 序列项里跨行的 plain scalar 被 yaml 当作 compact mapping 的
                            // 隐式 key → MULTILINE_IMPLICIT_KEY（而不是 Nested mappings）。
                            return Err(self.error(
                                "Implicit keys need to be on a single line",
                                (error.line, error.column),
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }

            let item_end_line = self
                .last_block_scalar_end
                .take()
                .unwrap_or_else(|| self.inline_value_end_line());
            self.skip_blank_and_comment_lines(indent)?;
            if self.eof() {
                break;
            }
            let current = self.current_indent();
            if current == 0 && (self.at_document_start_marker() || self.at_document_end_marker()) {
                break;
            }
            if current < indent {
                break;
            }
            if current > indent {
                if self.line_starts_sequence_entry() {
                    return Err(self.error(
                        "All sequence items must start at the same column",
                        self.position(),
                    ));
                }
                return Err(self.error("Sequence item without - indicator", (item_end_line, 1)));
            }
            if !self.line_starts_sequence_entry() {
                break;
            }
        }

        // 序列不是 block scalar，别把最后一个元素留下的结束行泄漏给外层 mapping。
        self.last_block_scalar_end = None;
        Ok(Value::Array(items))
    }
}
