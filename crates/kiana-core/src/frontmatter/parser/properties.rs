use serde_json::{Map, Value};

use super::super::keys::stringify_key;
use super::super::scalar::{
    FLOAT_DOT_RE, FLOAT_EXP_RE, INFINITY_RE, INT_DECIMAL_RE, INT_HEX_RE, INT_OCTAL_RE, NAN_RE,
    number_value, parse_radix_digits,
};
use super::super::tagged_scalar::{buffer_value, decode_base64_node, parse_timestamp};
use super::{
    AnchorProp, FrontmatterError, NodeProps, Parser, Position, is_anchor_char, is_tag_char,
};

impl Parser<'_> {
    /// 解析节点前的 `&anchor` / `!tag` 属性（可连续出现、顺序任意、以空白分隔）。
    pub(super) fn parse_properties(&mut self) -> Result<Option<NodeProps>, FrontmatterError> {
        let mut props: Option<NodeProps> = None;
        self.props_start = None;
        loop {
            match self.peek() {
                Some('&') => {
                    let start = self.position();
                    self.props_start.get_or_insert(start);
                    self.advance();
                    let mut name = String::new();
                    while let Some(c) = self.peek() {
                        if is_anchor_char(c) {
                            name.push(c);
                            self.advance();
                        } else {
                            break;
                        }
                    }
                    if name.is_empty() {
                        return Err(self.error("Anchor cannot be an empty string", start));
                    }
                    let length = 1 + name.encode_utf16().count();
                    let props = props.get_or_insert_with(NodeProps::default);
                    if props.anchor.is_some() {
                        return Err(self.error_span(
                            "A node can have at most one anchor",
                            start,
                            (start.0, start.1 + length),
                        ));
                    }
                    props.anchor = Some(AnchorProp {
                        name,
                        position: start,
                        length,
                    });
                }
                Some('!') => {
                    let start = self.position();
                    self.props_start.get_or_insert(start);
                    let raw = self.parse_tag_token();
                    let length = raw.encode_utf16().count();
                    let props = props.get_or_insert_with(NodeProps::default);
                    if props.tag.is_some() {
                        return Err(self.error_span(
                            "A node can have at most one tag",
                            start,
                            (start.0, start.1 + length),
                        ));
                    }
                    props.tag = Some((raw, start, length));
                }
                _ => break,
            }
            self.skip_inline_spaces();
        }
        Ok(props)
    }

    /// 读取一个 tag token（`!<verbatim>`、`!!suffix`、`!handle!suffix`、`!`）。
    ///
    /// verbatim tag 的扫描与 yaml lexer 的 `pushTag` 一致：遇到空白
    /// （空格/tab/换行/回车）或 EOF 就停止，`>` 本身属于 token；所以
    /// `!<tag:yaml.org,2002:str 1` 的 tag token 是 23 个字符，裸 `1` 仍是值。
    fn parse_tag_token(&mut self) -> String {
        if self.peek_at(1) == Some('<') {
            let mut text = String::from("!<");
            self.advance();
            self.advance();
            while let Some(c) = self.peek() {
                if matches!(c, ' ' | '\t' | '\n' | '\r') {
                    break;
                }
                text.push(c);
                self.advance();
                if c == '>' {
                    break;
                }
            }
            return text;
        }
        let mut text = String::from("!");
        self.advance();
        while let Some(c) = self.peek() {
            if is_tag_char(c) {
                text.push(c);
                self.advance();
            } else if c == '%'
                && self.peek_at(1).is_some_and(|next| next.is_ascii_hexdigit())
                && self.peek_at(2).is_some_and(|next| next.is_ascii_hexdigit())
            {
                for _ in 0..3 {
                    if let Some(c) = self.advance() {
                        text.push(c);
                    }
                }
            } else {
                break;
            }
        }
        text
    }

    /// 把节点属性应用到已解析的节点：先用显式 tag 重新解释标量/集合，再把结果以
    /// 锚点名登记（锚点保存**已解析值**，别名解析时 clone）。
    ///
    /// 没有 tag 时清空 `last_scalar_text`，避免上一个标量的原文被后面的 tag 误用；
    /// 显式 tag 解析失败（如非法 `!!timestamp`）在此返回错误。
    pub(super) fn apply_props(
        &mut self,
        props: Option<NodeProps>,
        value: Value,
    ) -> Result<Value, FrontmatterError> {
        let Some(props) = props else {
            return Ok(value);
        };
        let mut value = value;
        if let Some((raw_tag, position, length)) = &props.tag {
            value = self.resolve_tag(raw_tag, *position, *length, value)?;
        } else {
            self.last_scalar_text = None;
        }
        if let Some(anchor) = props.anchor {
            self.anchors.insert(anchor.name, value.clone());
        }
        Ok(value)
    }

    /// yaml `composeNode` 的 ALIAS_PROPS 检查：别名节点不能再带 `&anchor` / `!tag`。
    /// 错误定位在别名 token（`*name`）。
    pub(super) fn reject_alias_props(
        &self,
        props: &Option<NodeProps>,
    ) -> Result<(), FrontmatterError> {
        if props.is_none() || self.peek() != Some('*') {
            return Ok(());
        }
        let start = self.position();
        let width = 1 + self.anchor_name_length_at(1);
        Err(self.error_span(
            "An alias node must not specify any properties",
            start,
            (start.0, start.1 + width),
        ))
    }

    /// `*alias`：查已定义的锚点（yaml 要求锚点先于别名出现）。
    pub(super) fn parse_alias(&mut self) -> Result<Value, FrontmatterError> {
        let start = self.position();
        self.advance(); // '*'
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_anchor_char(c) {
                name.push(c);
                self.advance();
            } else {
                break;
            }
        }
        if name.is_empty() {
            return Err(self.error("Alias cannot be an empty string", start));
        }
        match self.anchors.get(&name) {
            Some(value) => Ok(value.clone()),
            None => {
                if self.unresolved_alias.is_none() {
                    self.unresolved_alias = Some(name);
                }
                Ok(Value::Null)
            }
        }
    }

    /// yaml 的 `directives.tagName`：tag 源码 → 完整 tag 名（或 yaml 的致命错误）。
    ///
    /// 逐字复刻 `yaml` 2.9.0 `doc/directives.js`：
    /// - `!` 是非特定 tag；
    /// - `!<verbatim>` 原样返回内容，但 `!<!>`/`!<!!>` 报错；
    /// - `/^(.*!)([^!]*)$/s` 贪婪取到**最后一个** `!` 作为 handle：`!!suffix` 用默认
    ///   `tag:yaml.org,2002:` 前缀，`!suffix` 是本地 tag，其余未声明的 handle 报
    ///   `Could not resolve tag`；空 suffix 报 `The <tag> tag has no suffix`。
    fn resolve_tag_name(
        &self,
        source: &str,
        position: Position,
        length: usize,
    ) -> Result<String, FrontmatterError> {
        let error =
            |message: String| self.error_span(message, position, (position.0, position.1 + length));
        if source == "!" {
            return Ok("!".to_string());
        }
        if !source.starts_with('!') {
            return Err(error(format!("Not a valid tag: {source}")));
        }
        if source.as_bytes().get(1) == Some(&b'<') {
            // JS 的 `source.slice(2, -1)`：即使没有结尾 `>` 也砍掉最后一个字符。
            let inner = source.get(2..source.len().saturating_sub(1)).unwrap_or("");
            if inner == "!" || inner == "!!" {
                return Err(error(format!(
                    "Verbatim tags aren't resolved, so {source} is invalid."
                )));
            }
            if !source.ends_with('>') {
                return Err(error("Verbatim tags must end with a >".to_string()));
            }
            return Ok(inner.to_string());
        }
        let last = source.rfind('!').expect("tag source starts with '!'");
        let handle = &source[..=last];
        let suffix = &source[last + 1..];
        if suffix.is_empty() {
            return Err(error(format!("The {source} tag has no suffix")));
        }
        match handle {
            // 本地 tag：`!foo` 保持原样（未知 tag 只发 warning，值退化为字符串）。
            "!" => Ok(source.to_string()),
            "!!" => {
                let decoded = percent_encoding::percent_decode_str(suffix)
                    .decode_utf8()
                    .map_err(|_| error("URI malformed".to_string()))?;
                Ok(format!("tag:yaml.org,2002:{decoded}"))
            }
            _ => Err(error(format!("Could not resolve tag: {source}"))),
        }
    }

    /// tag 源码 → 完整 tag 名（`!!str` → `tag:yaml.org,2002:str`）。
    fn resolve_tag(
        &mut self,
        raw_tag: &str,
        position: Position,
        length: usize,
        value: Value,
    ) -> Result<Value, FrontmatterError> {
        let name = self.resolve_tag_name(raw_tag, position, length)?;
        if name.is_empty() {
            // `!<>`：yaml 的 `directives.tagName` 返回空串，而 `composeScalar` /
            // `composeCollection` 都用 falsy 判断（`else if (tagName)`），等价于没有
            // tag —— 标量按默认规则（plain → 数字/布尔/null，引号/block → 字符串）解析。
            // 本解析器在打 tag 之前已经按默认规则得到 `value`，直接原样返回。
            self.last_scalar_text = None;
            return Ok(value);
        }
        match &value {
            Value::Array(_) | Value::Object(_) => {
                self.last_scalar_text = None;
                self.resolve_collection_tag(&name, position, length, value)
            }
            _ => {
                let text = self.last_scalar_text.take().unwrap_or_else(|| {
                    if let Value::String(text) = &value {
                        text.clone()
                    } else {
                        String::new()
                    }
                });
                self.resolve_scalar_tag(&name, &text, position, length)
            }
        }
    }

    /// 显式标量 tag 的解析（`yaml` 包 core schema + knownTags 的行为）。
    fn resolve_scalar_tag(
        &mut self,
        name: &str,
        text: &str,
        position: Position,
        length: usize,
    ) -> Result<Value, FrontmatterError> {
        let string = || Value::String(text.to_string());
        match name {
            "tag:yaml.org,2002:str" | "!" => Ok(string()),
            "tag:yaml.org,2002:int" => {
                if INT_OCTAL_RE.is_match(text) {
                    Ok(number_value(parse_radix_digits(&text[2..], 8)))
                } else if INT_HEX_RE.is_match(text) {
                    Ok(number_value(parse_radix_digits(&text[2..], 16)))
                } else if INT_DECIMAL_RE.is_match(text) {
                    Ok(text
                        .parse::<f64>()
                        .map(number_value)
                        .unwrap_or_else(|_| string()))
                } else {
                    Ok(string())
                }
            }
            "tag:yaml.org,2002:float" => {
                // `findScalarTagByName` 只认 floatNaN / floatExp / float 三个 tag 的 test：
                // `!!float 1` 不匹配任何一个（没有小数点/指数），tag 无法解析（仅 warning），
                // 值保持字符串。旧实现用合并后的 FLOAT_RE 把裸整数也解析成了数字。
                if INFINITY_RE.is_match(text) || NAN_RE.is_match(text) {
                    Ok(Value::Null)
                } else if FLOAT_EXP_RE.is_match(text) || FLOAT_DOT_RE.is_match(text) {
                    Ok(text
                        .parse::<f64>()
                        .map(number_value)
                        .unwrap_or_else(|_| string()))
                } else {
                    Ok(string())
                }
            }
            "tag:yaml.org,2002:bool" => {
                if matches!(text, "true" | "True" | "TRUE") {
                    Ok(Value::Bool(true))
                } else if matches!(text, "false" | "False" | "FALSE") {
                    Ok(Value::Bool(false))
                } else {
                    Ok(string())
                }
            }
            "tag:yaml.org,2002:null" => {
                if text.is_empty() || matches!(text, "~" | "null" | "Null" | "NULL") {
                    Ok(Value::Null)
                } else {
                    Ok(string())
                }
            }
            "tag:yaml.org,2002:binary" => Ok(buffer_value(&decode_base64_node(text))),
            "tag:yaml.org,2002:timestamp" => match parse_timestamp(text) {
                Some(iso) => Ok(Value::String(iso)),
                None => Err(self.error_span(
                    "!!timestamp expects a date, starting with yyyy-mm-dd",
                    position,
                    (position.0, position.1 + length),
                )),
            },
            // 未知 tag / 无法解析的显式 tag：yaml 只发 warning，值退化为字符串。
            _ => Ok(string()),
        }
    }

    /// 集合上的显式 tag：`!!map`/`!!seq`/`!!merge`/自定义 tag 不改变值；
    /// `!!set`/`!!omap`/`!!pairs` 按 yaml 的 knownTags 语义处理（JSON 视角）。
    fn resolve_collection_tag(
        &mut self,
        name: &str,
        position: Position,
        length: usize,
        value: Value,
    ) -> Result<Value, FrontmatterError> {
        match name {
            "tag:yaml.org,2002:set" => {
                if let Value::Object(map) = &value {
                    if map.values().any(|value| !value.is_null()) {
                        return Err(self.error_span(
                            "Set items must all have null values",
                            position,
                            (position.0, position.1 + length),
                        ));
                    }
                    // JS 的 Set → JSON.stringify → {}（空对象）。
                    return Ok(Value::Object(Map::new()));
                }
                Ok(value)
            }
            "tag:yaml.org,2002:omap" => {
                // JS 的 Map → JSON.stringify → {}（空对象）。
                Ok(Value::Object(Map::new()))
            }
            "tag:yaml.org,2002:pairs" => {
                // yaml 的 `resolvePairs`：序列的每一项变成单个 Pair。Pair 的 key 若是
                // 集合节点，JS 键用节点自身的流式表示（`[ 1, 2 ]`）；value 恒为 null。
                let Value::Array(items) = value else {
                    // 非序列：composeCollection 只发 BAD_COLLECTION_TYPE warning，值不变。
                    return Ok(value);
                };
                let mut pairs = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::Object(map) => {
                            if map.len() > 1 {
                                return Err(self.error_span(
                                    "Each pair must have its own sequence indicator",
                                    position,
                                    (position.0, position.1 + length),
                                ));
                            }
                            if map.is_empty() {
                                // `new Pair(new Scalar(null))` → JS 键 ""。
                                let mut single = Map::new();
                                single.insert(String::new(), Value::Null);
                                pairs.push(Value::Object(single));
                            } else {
                                pairs.push(Value::Object(map));
                            }
                        }
                        other => {
                            let mut single = Map::new();
                            single.insert(stringify_key(&other), Value::Null);
                            pairs.push(Value::Object(single));
                        }
                    }
                }
                Ok(Value::Array(pairs))
            }
            _ => Ok(value),
        }
    }
}
