//! Converts the result shapes of the nine LSP tool operations into typed values.

mod messages;
mod symbol_position;
mod wire;
pub(crate) use messages::operation_name;
pub use symbol_position::resolve_symbol_position;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LspError;
use wire::*;

/// Supported language-server operations with typed response normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LspOperation {
    /// textDocument/definition：跳到定义位置。
    GoToDefinition,
    /// textDocument/references：查找所有引用。
    FindReferences,
    /// textDocument/hover：读取悬停信息。
    Hover,
    /// textDocument/documentSymbol：列出文档内符号。
    DocumentSymbol,
    /// workspace/symbol：在工作区范围搜索符号。
    WorkspaceSymbol,
    /// textDocument/implementation：找实现位置。
    GoToImplementation,
    /// textDocument/prepareCallHierarchy：准备调用层次项。
    PrepareCallHierarchy,
    /// callHierarchy/incomingCalls：查入站调用。
    IncomingCalls,
    /// callHierarchy/outgoingCalls：查出站调用。
    OutgoingCalls,
}

impl LspOperation {
    /// The document URI supplies the source for hierarchical document symbols.
    pub fn normalize(self, value: Value, document_uri: &str) -> Result<LspResponse, LspError> {
        self.decode(value, document_uri)
            .map_err(|error| LspError::InvalidResponse {
                method: self.method(),
                message: error.to_string(),
            })
    }

    fn decode(self, value: Value, document_uri: &str) -> serde_json::Result<LspResponse> {
        Ok(match self {
            Self::GoToDefinition | Self::FindReferences | Self::GoToImplementation => {
                LspResponse::Locations(decode_locations(value)?)
            }
            Self::Hover => {
                let hover: Option<WireHover> = serde_json::from_value(value)?;
                LspResponse::Hover(hover.map(Into::into))
            }
            Self::DocumentSymbol => LspResponse::DocumentSymbols(
                list::<WireDocumentSymbol>(value)?
                    .into_iter()
                    .map(|item| item.normalize(document_uri))
                    .collect(),
            ),
            Self::WorkspaceSymbol => LspResponse::WorkspaceSymbols(list(value)?),
            Self::PrepareCallHierarchy => LspResponse::CallHierarchyItems(list(value)?),
            Self::IncomingCalls => LspResponse::IncomingCalls(list(value)?),
            Self::OutgoingCalls => LspResponse::OutgoingCalls(list(value)?),
        })
    }
}

pub(crate) fn decode_locations(value: Value) -> serde_json::Result<Vec<Location>> {
    let result: Option<OneOrMany<WireLocation>> = serde_json::from_value(value)?;
    Ok(match result {
        None => Vec::new(),
        Some(OneOrMany::One(item)) => vec![item.into()],
        Some(OneOrMany::Many(items)) => items.into_iter().map(Into::into).collect(),
    })
}
/// Normalized result of a supported language-server operation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum LspResponse {
    /// 定义、引用或实现位置列表。
    Locations(Vec<Location>),
    /// 悬停信息；服务器没有可给的内容时为 `None`。
    Hover(Option<Hover>),
    /// 文档符号树。
    DocumentSymbols(Vec<DocumentSymbol>),
    /// 工作区符号列表。
    WorkspaceSymbols(Vec<SymbolInformation>),
    /// 可继续查询调用关系的层次项。
    CallHierarchyItems(Vec<CallHierarchyItem>),
    /// 入站调用列表。
    IncomingCalls(Vec<IncomingCall>),
    /// 出站调用列表。
    OutgoingCalls(Vec<OutgoingCall>),
}
/// LSP 坐标：行号从 0 起算、按换行符划分，与字符编码无关；`character` 按 UTF-16 码元计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// 从 0 起算的行号，按换行符划分，与字符编码无关。
    pub line: u32,
    /// 该行内的 UTF-16 码元偏移（从 0 起算）。
    pub character: u32,
}
/// A start-inclusive, end-exclusive LSP span measured in UTF-16 code units within each line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    /// 范围的起点（含）。
    pub start: Position,
    /// 范围的终点（不含）。
    pub end: Position,
}
/// A document URI and the source range it identifies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// 文档的 URI。
    pub uri: String,
    /// 该 URI 里被指向的范围。
    pub range: Range,
}

/// Hover content together with the optional source range to highlight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hover {
    /// 悬停内容块列表，按服务器给的顺序排列。
    pub contents: Vec<HoverContent>,
    /// 要高亮的源范围；服务器没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// Text forms used for language-server hover content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HoverContent {
    /// 纯文本悬停内容；来自服务器 `MarkupContent` 的 `kind: plaintext`。
    PlainText {
        /// 服务器返回的原样文本，不含 Markdown 标记。
        value: String,
    },
    /// Markdown 悬停内容；来自 `MarkupContent`（`kind: markdown`）或 `MarkedString` 的字符串形式。
    Markdown {
        /// 服务器返回的 Markdown 源文本，原样保留。
        value: String,
    },
    /// 带语言标记的代码块悬停内容。
    Code {
        /// 代码块的语言标识，如 `rust`。
        language: String,
        /// 代码块正文。
        value: String,
    },
}

/// A symbol declared in a document, with selection and enclosing ranges and optional children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSymbol {
    /// 符号名。
    pub name: String,
    /// LSP SymbolKind 的数值编码。
    pub kind: u32,
    /// 附加说明；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 所在容器的名字；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    /// 符号标签的数值编码。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    /// 是否已弃用。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    /// 符号所在的完整位置。
    pub location: Location,
    /// 符号名的精确范围。
    pub selection_range: Range,
    /// 嵌套的子符号。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Self>,
}

/// A symbol result with metadata and a location payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolInformation<L = SymbolLocation> {
    /// 符号名。
    pub name: String,
    /// LSP SymbolKind 的数值编码。
    pub kind: u32,
    /// 所在容器的名字；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    /// 符号标签的数值编码。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    /// 是否已弃用。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    /// 符号的位置载荷，默认是 `SymbolLocation`。
    pub location: L,
    /// 服务器附带的附加数据，供后续请求原样回传。
    #[serde(
        default,
        deserialize_with = "optional_data",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<Value>,
}

/// The document URI and optional range returned for a symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolLocation {
    /// 符号所在文档的 URI。
    pub uri: String,
    /// 符号的范围；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// Use the complete item, including server-provided data, in follow-up calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallHierarchyItem {
    /// 调用层次项的名字。
    pub name: String,
    /// LSP SymbolKind 的数值编码。
    pub kind: u32,
    /// 符号标签的数值编码。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    /// 附加说明；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 该项所在文档的 URI。
    pub uri: String,
    /// 该项覆盖的完整范围。
    pub range: Range,
    /// 该项名字的精确范围。
    pub selection_range: Range,
    /// 服务器附带的附加数据，后续调用要原样回传。
    #[serde(
        default,
        deserialize_with = "optional_data",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<Value>,
}

/// A caller and its source ranges for one incoming call hierarchy edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingCall {
    /// 调用方对应的层次项。
    pub from: CallHierarchyItem,
    /// 调用方发起调用的各个源范围。
    pub from_ranges: Vec<Range>,
}

/// A callee and the source ranges of calls to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingCall {
    /// 被调用方对应的层次项。
    pub to: CallHierarchyItem,
    /// 从 `to` 被调用的各个源范围。
    pub from_ranges: Vec<Range>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const URI: &str = "file:///workspace/main.rs";

    fn range(line: u32, start: u32, end: u32) -> Value {
        json!({
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end }
        })
    }

    #[test]
    fn normalizes_definitions_references_and_implementations() {
        let plain = json!({ "uri": URI, "range": range(0, 1, 5) });
        let link = json!({
            "targetUri": "file:///workspace/lib.rs",
            "targetRange": range(2, 0, 15),
            "targetSelectionRange": range(2, 4, 8),
        });
        let LspResponse::Locations(locations) = LspOperation::GoToDefinition
            .normalize(plain.clone(), URI)
            .unwrap()
        else {
            panic!("expected definition location");
        };
        assert_eq!(locations[0].uri, URI);
        assert_eq!(locations[0].range.start.character, 1);

        let references = LspOperation::FindReferences
            .normalize(json!([plain]), URI)
            .unwrap();
        assert_eq!(references, LspResponse::Locations(locations));

        let LspResponse::Locations(locations) = LspOperation::GoToImplementation
            .normalize(json!([link]), URI)
            .unwrap()
        else {
            panic!("expected implementation locations");
        };
        assert_eq!(locations[0].uri, "file:///workspace/lib.rs");
        assert_eq!(locations[0].range.start.character, 4);
        assert_eq!(
            LspOperation::GoToDefinition
                .normalize(Value::Null, URI)
                .unwrap(),
            LspResponse::Locations(vec![])
        );
    }

    #[test]
    fn normalizes_hover_markup_and_marked_strings() {
        let hover = LspOperation::Hover
            .normalize(
                json!({ "contents": ["**docs**", {"language": "rust", "value": "fn main()"}] }),
                URI,
            )
            .unwrap();
        assert_eq!(
            hover,
            LspResponse::Hover(Some(Hover {
                contents: vec![
                    HoverContent::Markdown {
                        value: "**docs**".to_owned()
                    },
                    HoverContent::Code {
                        language: "rust".to_owned(),
                        value: "fn main()".to_owned()
                    },
                ],
                range: None,
            }))
        );
        assert_eq!(
            LspOperation::Hover.normalize(Value::Null, URI).unwrap(),
            LspResponse::Hover(None)
        );
        assert!(matches!(
            LspOperation::Hover.normalize(json!({"contents": false}), URI),
            Err(LspError::InvalidResponse {
                method: "textDocument/hover",
                ..
            })
        ));
    }

    #[test]
    fn normalizes_document_and_workspace_symbols() {
        let LspResponse::DocumentSymbols(symbols) = LspOperation::DocumentSymbol
            .normalize(
                json!([{
                    "name": "module", "kind": 2,
                    "range": range(0, 0, 20), "selectionRange": range(0, 4, 10),
                    "children": [{
                        "name": "method", "kind": 6, "range": range(1, 0, 15),
                        "selectionRange": range(1, 4, 10)
                    }]
                }, {
                    "name": "flat", "kind": 12, "containerName": "other",
                    "location": {"uri": "file:///workspace/lib.rs", "range": range(2, 0, 11)}
                }]),
                URI,
            )
            .unwrap()
        else {
            panic!("expected document symbols");
        };
        assert_eq!(symbols[0].children[0].location.uri, URI);
        assert_eq!(symbols[0].children[0].selection_range.start.character, 4);
        assert_eq!(symbols[1].container_name.as_deref(), Some("other"));
        assert_eq!(symbols[1].location.uri, "file:///workspace/lib.rs");

        let LspResponse::WorkspaceSymbols(symbols) = LspOperation::WorkspaceSymbol
            .normalize(
                json!([{
                    "name": "unresolved", "kind": 12, "location": {"uri": URI},
                    "data": {"symbol": 42},
                }]),
                URI,
            )
            .unwrap()
        else {
            panic!("expected workspace symbols");
        };
        assert_eq!(symbols[0].location.range, None);
        assert_eq!(symbols[0].data, Some(json!({"symbol": 42})));
    }

    #[test]
    fn normalizes_call_hierarchy_and_preserves_follow_up_data() {
        let raw = json!({
            "name": "target", "kind": 12, "uri": URI,
            "range": range(0, 0, 18), "selectionRange": range(0, 4, 10),
            "data": { "opaque": [1, "token"] }
        });
        let LspResponse::CallHierarchyItems(items) = LspOperation::PrepareCallHierarchy
            .normalize(json!([raw]), URI)
            .unwrap()
        else {
            panic!("expected call hierarchy items");
        };
        assert_eq!(serde_json::to_value(&items[0]).unwrap(), raw);
        let incoming = LspOperation::IncomingCalls
            .normalize(
                json!([{ "from": raw, "fromRanges": [range(5, 0, 6)] }]),
                URI,
            )
            .unwrap();
        let outgoing = LspOperation::OutgoingCalls
            .normalize(json!([{ "to": raw, "fromRanges": [range(5, 0, 6)] }]), URI)
            .unwrap();
        let (LspResponse::IncomingCalls(incoming), LspResponse::OutgoingCalls(outgoing)) =
            (incoming, outgoing)
        else {
            panic!("expected incoming and outgoing calls");
        };
        assert_eq!(incoming[0].from, items[0]);
        assert_eq!(outgoing[0].to, items[0]);
        assert_eq!(incoming[0].from_ranges, outgoing[0].from_ranges);
        assert_eq!(incoming[0].from_ranges[0].start.line, 5);

        let mut nullable = raw;
        nullable["data"] = Value::Null;
        let item: CallHierarchyItem = serde_json::from_value(nullable.clone()).unwrap();
        assert_eq!(serde_json::to_value(item).unwrap(), nullable);
    }
}
