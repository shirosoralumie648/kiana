//! 极简只读 XML 解析器：只覆盖 Office Open XML 用到的子集。
//!
//! 不做命名空间解析（元素和属性名按本地名匹配），不解析 DTD（遇到 `<!DOCTYPE` 直接
//! 报错），只解码 5 个预定义实体和数字字符引用。节点数和嵌套深度有上限，防止恶意
//! 文档拖垮解析。

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    Element(Element),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XmlError(pub(crate) String);

impl std::fmt::Display for XmlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for XmlError {}

const MAX_DEPTH: usize = 256;
const MAX_NODES: usize = 500_000;

/// 去掉命名空间前缀后的本地名（`w:val` → `val`）。
pub(crate) fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

impl Element {
    /// 按完整名或本地名取属性值。
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        let wanted = local_name(name);
        self.attrs
            .iter()
            .find(|(key, _)| key == name || local_name(key) == wanted)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn children(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    pub(crate) fn children_named<'a>(
        &'a self,
        name: &str,
    ) -> impl Iterator<Item = &'a Element> + 'a {
        let wanted = local_name(name).to_string();
        self.children()
            .filter(move |element| local_name(&element.name) == wanted)
    }

    pub(crate) fn first_named(&self, name: &str) -> Option<&Element> {
        self.children_named(name).next()
    }

    /// 所有文本子节点拼起来的字符串。
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for node in &self.children {
            match node {
                Node::Text(text) => out.push_str(text),
                Node::Element(element) => out.push_str(&element.text()),
            }
        }
        out
    }
}

/// 深度优先找第一个本地名匹配的后代（不含自己）。
pub(crate) fn find_descendant<'a>(element: &'a Element, name: &str) -> Option<&'a Element> {
    let wanted = local_name(name);
    for child in element.children() {
        if local_name(&child.name) == wanted {
            return Some(child);
        }
        if let Some(found) = find_descendant(child, wanted) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn parse(input: &[u8]) -> Result<Element, XmlError> {
    let text =
        std::str::from_utf8(input).map_err(|_| XmlError("XML 不是有效的 UTF-8".to_string()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut parser = Parser {
        src: text,
        pos: 0,
        depth: 0,
        nodes: 0,
    };
    parser.skip_prolog()?;
    let element = parser.parse_element()?;
    parser.skip_misc()?;
    if parser.pos != parser.src.len() {
        return Err(parser.error("XML 根元素之后还有多余内容"));
    }
    Ok(element)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> XmlError {
        XmlError(format!("{message}（位置 {}）", self.pos))
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_whitespace()) {
            self.bump();
        }
    }

    fn expect(&mut self, text: &str) -> Result<(), XmlError> {
        if self.rest().starts_with(text) {
            self.pos += text.len();
            Ok(())
        } else {
            Err(self.error(&format!("期待 {text}")))
        }
    }

    fn skip_until(&mut self, end: &str) -> Result<(), XmlError> {
        match self.rest().find(end) {
            Some(index) => {
                self.pos += index + end.len();
                Ok(())
            }
            None => Err(self.error(&format!("缺少 {end}"))),
        }
    }

    fn skip_prolog(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_ws();
            if self.rest().starts_with("<?") {
                self.skip_until("?>")?;
            } else if self.rest().starts_with("<!--") {
                self.skip_until("-->")?;
            } else if self.rest().starts_with("<!") {
                return Err(self.error("不支持 DOCTYPE 或 DTD"));
            } else {
                return Ok(());
            }
        }
    }

    fn skip_misc(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_ws();
            if self.rest().starts_with("<!--") {
                self.skip_until("-->")?;
            } else if self.rest().starts_with("<?") {
                self.skip_until("?>")?;
            } else {
                return Ok(());
            }
        }
    }

    fn read_name(&mut self) -> Result<String, XmlError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || matches!(c, '=' | '/' | '>' | '<' | '"' | '\'') {
                break;
            }
            self.bump();
        }
        if self.pos == start {
            return Err(self.error("缺少名字"));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn read_attr_value(&mut self) -> Result<String, XmlError> {
        let quote = match self.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.error("属性值缺少引号")),
        };
        self.bump();
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == quote {
                break;
            }
            self.bump();
        }
        if self.peek() != Some(quote) {
            return Err(self.error("属性值未闭合"));
        }
        let raw = &self.src[start..self.pos];
        self.bump();
        decode_entities(raw)
    }

    fn parse_element(&mut self) -> Result<Element, XmlError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error("XML 嵌套过深"));
        }
        self.expect("<")?;
        let name = self.read_name()?;
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            self.skip_ws();
            match self.peek() {
                None => return Err(self.error("标签未闭合")),
                Some('>') => {
                    self.bump();
                    break;
                }
                Some('/') => {
                    self.bump();
                    self.expect(">")?;
                    self_closing = true;
                    break;
                }
                Some(_) => {
                    let key = self.read_name()?;
                    self.skip_ws();
                    self.expect("=")?;
                    self.skip_ws();
                    let value = self.read_attr_value()?;
                    attrs.push((key, value));
                }
            }
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.error("XML 节点过多"));
        }
        if self_closing {
            return Ok(Element {
                name,
                attrs,
                children: Vec::new(),
            });
        }
        self.depth += 1;
        let mut children = Vec::new();
        loop {
            if self.pos >= self.src.len() {
                return Err(self.error("XML 标签未闭合"));
            }
            if self.rest().starts_with("</") {
                self.pos += 2;
                let end_name = self.read_name()?;
                if local_name(&end_name) != local_name(&name) {
                    return Err(self.error("结束标签与开始标签不匹配"));
                }
                self.skip_ws();
                self.expect(">")?;
                break;
            }
            if self.rest().starts_with("<!--") {
                self.skip_until("-->")?;
                continue;
            }
            if self.rest().starts_with("<![CDATA[") {
                self.pos += "<![CDATA[".len();
                let end = self
                    .rest()
                    .find("]]>")
                    .ok_or_else(|| self.error("CDATA 未闭合"))?;
                let text = self.src[self.pos..self.pos + end].to_string();
                self.pos += end + 3;
                children.push(Node::Text(text));
                continue;
            }
            if self.rest().starts_with("<?") {
                self.skip_until("?>")?;
                continue;
            }
            if self.rest().starts_with("<!") {
                return Err(self.error("不支持 DOCTYPE 或 DTD"));
            }
            if self.rest().starts_with("<") {
                let child = self.parse_element()?;
                children.push(Node::Element(child));
            } else {
                let text = self.read_text()?;
                if !text.is_empty() {
                    children.push(Node::Text(text));
                }
            }
        }
        self.depth -= 1;
        Ok(Element {
            name,
            attrs,
            children,
        })
    }

    fn read_text(&mut self) -> Result<String, XmlError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == '<' {
                break;
            }
            self.bump();
        }
        decode_entities(&self.src[start..self.pos])
    }
}

fn decode_entities(raw: &str) -> Result<String, XmlError> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let semi = after
            .find(';')
            .ok_or_else(|| XmlError("实体未闭合".to_string()))?;
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok()
                } else {
                    None
                };
                match code.and_then(char::from_u32) {
                    Some(c) => c,
                    None => return Err(XmlError(format!("未知实体 &{entity};"))),
                }
            }
        };
        out.push(decoded);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}
