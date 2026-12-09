use serde_json::Value;

use super::super::keys::{KeyInfo, key_info_from_value, resolve_plain_scalar_key};
use super::{FlowContext, FlowKind, FrontmatterError, NodeProps, Parser, Position};

impl Parser<'_> {
    /// 尝试解析 `key:`。成功时消费 key 与 `:` 并返回键信息（JS 文案 + YAML 值身份）；
    /// 该行不是 mapping 项时返回 `None`（调用方负责恢复状态）。
    ///
    /// `parent_indent` 是所在块集合的缩进（quoted key 的跨行续行缩进基准）。
    pub(super) fn try_parse_mapping_key(
        &mut self,
        parent_indent: usize,
    ) -> Result<Option<KeyInfo>, FrontmatterError> {
        let state = self.state();
        self.skip_inline_spaces();
        let props = self.parse_properties()?;
        self.skip_inline_spaces();
        self.reject_alias_props(&props)?;
        // keyStart：有属性时是属性之后，否则若上一对的值为空，则是上一行行尾的换行。
        let mut key_position = self.position();
        if props.is_none()
            && let Some((pending, pending_indent)) = self.pending_key_start
            && pending_indent == parent_indent
            && pending.0 + 1 == self.line
        {
            key_position = pending;
            self.pending_key_start = None;
        }
        self.last_scalar_text = None;

        let mut plain_info: Option<KeyInfo> = None;
        let mut multiline = false;
        let key_value: Value = match self.peek() {
            Some('"') | Some('\'') => {
                let text = self.parse_quoted_scalar(Some(parent_indent))?;
                multiline = self.last_quoted_multiline;
                Value::String(text)
            }
            Some('*') => self.parse_alias()?,
            Some('[') | Some('{') => {
                // flow 集合作为块映射的隐式 key（`[1]: v`）。yaml 要求隐式 key 单行，
                // 多行 flow 在 parse_block_mapping 里报 MULTILINE_IMPLICIT_KEY。
                let kind = if self.peek() == Some('[') {
                    FlowKind::Sequence
                } else {
                    FlowKind::Map
                };
                let start_line = self.line;
                let context = FlowContext::block(parent_indent);
                match self.parse_flow_node(context, kind) {
                    Ok(value) => {
                        if self.line != start_line {
                            multiline = true;
                        }
                        value
                    }
                    Err(_) => {
                        // 让调用方的普通 flow 解析路径报错（flow 上下文与文案一致）。
                        self.restore(state);
                        return Ok(None);
                    }
                }
            }
            Some(']') | Some('}') => {
                // 不是 mapping key：把位置留给 plain scalar 的 flow-end 错误
                // （`]foo: 1` 在 yaml 里是 "Unexpected flow-seq-end token ..."）。
                self.restore(state);
                return Ok(None);
            }
            // `? ` 是显式 key 指示符，不是隐式 key 的一部分。但 `: ` 在块映射条目
            // 开头是**空 key** 的隐式 key（`---\n: 1` → `{"": 1}`，`---\n: : v` →
            // Nested mappings，位置在内层 `:`），必须走下面的 `Some(_)` 扫描：
            // 冒号位于起点时 raw 为空串，得到 null key。
            Some('?') if matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n')) => {
                self.restore(state);
                return Ok(None);
            }
            Some(_) => {
                let Some((value, info)) = self.try_parse_plain_mapping_key(key_position)? else {
                    self.restore(state);
                    return Ok(None);
                };
                plain_info = Some(info);
                value
            }
            None => {
                self.restore(state);
                return Ok(None);
            }
        };

        self.skip_inline_spaces();
        if self.peek() != Some(':') {
            self.restore(state);
            return Ok(None);
        }
        self.advance(); // ':'
        // 与 key 同一行的节点属性（`&x a: 1`）在源码顺序上排在这个 key 自己的属性之前。
        let pending = self.pending_node_props.take();
        let props = self.merge_key_props(pending, props)?;
        let key_value = self.apply_props(props.clone(), key_value)?;
        let mut key_info = match (props.is_some(), plain_info) {
            (false, Some(info)) => info,
            _ => key_info_from_value(&key_value),
        };
        key_info.multiline = multiline;
        key_info.position = key_position;
        Ok(Some(key_info))
    }

    fn try_parse_plain_mapping_key(
        &mut self,
        key_position: Position,
    ) -> Result<Option<(Value, KeyInfo)>, FrontmatterError> {
        // 预留字符错误在 yaml 里要等 token 扫完才报；若这一行不是 key（没有 `: `），
        // 由值路径（parse_plain_scalar）报，可能先变成 MULTILINE/Nested 错误。
        let reserved: Option<String> = match self.peek() {
            Some('@') => Some("Plain value cannot start with reserved character @".to_string()),
            Some('`') => Some("Plain value cannot start with reserved character `".to_string()),
            Some('%') => {
                Some("Plain value cannot start with directive indicator character %".to_string())
            }
            Some(',') => {
                Some("Plain value cannot start with flow indicator character ,".to_string())
            }
            _ => None,
        };
        let start = self.pos;
        let mut colon = None;
        loop {
            match self.peek() {
                None | Some('\n') => break,
                Some('#')
                    if self.pos == start
                        || matches!(self.chars.get(self.pos - 1), Some(' ') | Some('\t')) =>
                {
                    break;
                }
                Some(':')
                    if matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n')) =>
                {
                    colon = Some(self.pos);
                    break;
                }
                Some(_) => {
                    self.advance();
                }
            }
        }
        let Some(colon) = colon else {
            return Ok(None);
        };
        if let Some(message) = reserved {
            return Err(self.error(message, key_position));
        }
        let raw: String = self.chars[start..colon].iter().collect();
        let raw = raw.trim_end_matches([' ', '\t']).to_string();
        let (value, info) = resolve_plain_scalar_key(&raw);
        self.last_scalar_text = Some(raw);
        Ok(Some((value, info)))
    }

    /// 合并块节点属性（同一行、在第一个 key 之前）与该 key 自己的属性。
    /// yaml 的 `resolveProps` 按源码顺序处理，重复的锚点/标签报在**后出现**的 token 上。
    fn merge_key_props(
        &self,
        first: Option<NodeProps>,
        second: Option<NodeProps>,
    ) -> Result<Option<NodeProps>, FrontmatterError> {
        match (first, second) {
            (None, other) | (other, None) => Ok(other),
            (Some(mut first), Some(second)) => {
                if let Some(anchor) = second.anchor {
                    if first.anchor.is_some() {
                        return Err(self.error_span(
                            "A node can have at most one anchor",
                            anchor.position,
                            (anchor.position.0, anchor.position.1 + anchor.length),
                        ));
                    }
                    first.anchor = Some(anchor);
                }
                if let Some(tag) = second.tag {
                    if first.tag.is_some() {
                        return Err(self.error_span(
                            "A node can have at most one tag",
                            tag.1,
                            (tag.1.0, tag.1.1 + tag.2),
                        ));
                    }
                    first.tag = Some(tag);
                }
                Ok(Some(first))
            }
        }
    }

    /// yaml 的显式 key 指示符 `?`（后跟空白 / EOL / EOF）。
    pub(super) fn at_explicit_key_start(&self) -> bool {
        self.peek() == Some('?')
            && matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n'))
    }

    fn at_map_value_indicator(&self) -> bool {
        self.peek() == Some(':')
            && matches!(self.peek_at(1), None | Some(' ') | Some('\t') | Some('\n'))
    }

    /// 解析 `? <key>` 里的 key 节点（不含 value 指示符）。
    ///
    /// key 可以是任意块节点：标量（含续行）、引号标量、flow 集合、block scalar、
    /// 紧凑映射（`? a: b` → key 是 `{ a: b }`）或缩进的块序列/映射。
    pub(super) fn parse_explicit_key(
        &mut self,
        indent: usize,
    ) -> Result<KeyInfo, FrontmatterError> {
        let key_position = self.position();
        self.pending_key_start = None;
        self.advance(); // '?'
        self.skip_inline_spaces();
        let key_value = if self.eof() || matches!(self.peek(), Some('\n') | Some('#')) {
            self.last_scalar_text = None;
            Value::Null
        } else {
            // key 是 `? ` 之后的一个块节点。plain scalar 的续行缩进基准是 map 缩进 + 1
            // （`? a\n b` → "a b"），而不是 key 的起始列。
            let key_indent = self.current_indent();
            let saved = self.explicit_key_plain;
            self.explicit_key_plain = true;
            let parsed = self.parse_block_node(key_indent, Some(indent), indent + 1, false);
            self.explicit_key_plain = saved;
            parsed?
        };
        let mut info = key_info_from_value(&key_value);
        info.position = key_position;
        Ok(info)
    }

    /// 显式 key 的 value：`:` 指示符可以在同一行或后续行（缩进 >= map 缩进），
    /// 没有指示符时 value 为 null（`? a` → `{a: null}`）。
    pub(super) fn parse_explicit_key_value(
        &mut self,
        indent: usize,
    ) -> Result<Value, FrontmatterError> {
        // plain scalar key 停在续行行首的 `: ` 上时，位置已经在指示符处。
        if self.at_map_value_indicator() && self.current_indent() >= indent {
            self.advance();
            return self.parse_mapping_value(indent, true);
        }
        // key 的续行结束时 plain_continuation 已经吃掉了换行：此时不能再
        // `skip_to_line_end`（否则会把下一行的第一个 token 当作 key 的残留吞掉，
        // `? a\nb` 的 `b` 会消失）。
        if !self.at_line_start() {
            self.skip_to_line_end();
        }
        self.skip_blank_and_comment_lines(indent)?;
        if self.eof() {
            self.last_scalar_text = None;
            return Ok(Value::Null);
        }
        if self.current_indent() >= indent && self.at_map_value_indicator() {
            self.advance();
            return self.parse_mapping_value(indent, true);
        }
        self.last_scalar_text = None;
        Ok(Value::Null)
    }

    /// 当前是否位于行首（上一个消费的字符是换行，或位于输入开头）。
    pub(super) fn at_line_start(&self) -> bool {
        self.pos == 0 || self.chars.get(self.pos - 1) == Some(&'\n')
    }
}
