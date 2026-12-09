//! Converts the result shapes of the nine LSP tool operations into typed values.

mod messages;
mod symbol_position;
pub(crate) use messages::operation_name;
pub use symbol_position::resolve_symbol_position;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LspError;
/// Supported language-server operations with typed response normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LspOperation {
    GoToDefinition,
    FindReferences,
    Hover,
    DocumentSymbol,
    WorkspaceSymbol,
    GoToImplementation,
    PrepareCallHierarchy,
    IncomingCalls,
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
    Locations(Vec<Location>),
    Hover(Option<Hover>),
    DocumentSymbols(Vec<DocumentSymbol>),
    WorkspaceSymbols(Vec<SymbolInformation>),
    CallHierarchyItems(Vec<CallHierarchyItem>),
    IncomingCalls(Vec<IncomingCall>),
    OutgoingCalls(Vec<OutgoingCall>),
}
/// LSP coordinates stay zero-based and use the server's character encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}
/// A start-inclusive, end-exclusive LSP span measured in UTF-16 code units within each line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}
/// A document URI and the source range it identifies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub uri: String,
    pub range: Range,
}

/// Hover content together with the optional source range to highlight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hover {
    pub contents: Vec<HoverContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// Text forms used for language-server hover content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HoverContent {
    PlainText { value: String },
    Markdown { value: String },
    Code { language: String, value: String },
}

/// A symbol declared in a document, with selection and enclosing ranges and optional children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    pub location: Location,
    pub selection_range: Range,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Self>,
}

/// A symbol result with metadata and a location payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolInformation<L = SymbolLocation> {
    pub name: String,
    pub kind: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    pub location: L,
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
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// Use the complete item, including server-provided data, in follow-up calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallHierarchyItem {
    pub name: String,
    pub kind: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub uri: String,
    pub range: Range,
    pub selection_range: Range,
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
    pub from: CallHierarchyItem,
    pub from_ranges: Vec<Range>,
}

/// A callee and the source ranges of calls to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingCall {
    pub to: CallHierarchyItem,
    pub from_ranges: Vec<Range>,
}

fn list<T: DeserializeOwned>(value: Value) -> serde_json::Result<Vec<T>> {
    Ok(serde_json::from_value::<Option<Vec<T>>>(value)?.unwrap_or_default())
}

fn optional_data<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireLocation {
    Location(Location),
    Link(LocationLink),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocationLink {
    target_uri: String,
    target_range: Range,
    target_selection_range: Option<Range>,
}

impl From<WireLocation> for Location {
    fn from(value: WireLocation) -> Self {
        match value {
            WireLocation::Location(location) => location,
            WireLocation::Link(link) => Self {
                uri: link.target_uri,
                range: link.target_selection_range.unwrap_or(link.target_range),
            },
        }
    }
}

#[derive(Deserialize)]
struct WireHover {
    contents: WireHoverContents,
    range: Option<Range>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireHoverContents {
    Markup { kind: MarkupKind, value: String },
    Marked(OneOrMany<MarkedString>),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MarkupKind {
    Plaintext,
    Markdown,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MarkedString {
    Markdown(String),
    Code { language: String, value: String },
}

impl From<MarkedString> for HoverContent {
    fn from(value: MarkedString) -> Self {
        match value {
            MarkedString::Markdown(value) => Self::Markdown { value },
            MarkedString::Code { language, value } => Self::Code { language, value },
        }
    }
}

impl From<WireHover> for Hover {
    fn from(value: WireHover) -> Self {
        let contents = match value.contents {
            WireHoverContents::Markup { kind, value } => vec![match kind {
                MarkupKind::Plaintext => HoverContent::PlainText { value },
                MarkupKind::Markdown => HoverContent::Markdown { value },
            }],
            WireHoverContents::Marked(OneOrMany::One(item)) => vec![item.into()],
            WireHoverContents::Marked(OneOrMany::Many(items)) => {
                items.into_iter().map(Into::into).collect()
            }
        };
        Self {
            contents,
            range: value.range,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireDocumentSymbol {
    Hierarchical(HierarchicalSymbol),
    Flat(SymbolInformation<Location>),
}

impl WireDocumentSymbol {
    fn normalize(self, document_uri: &str) -> DocumentSymbol {
        match self {
            Self::Hierarchical(symbol) => symbol.normalize(document_uri),
            Self::Flat(symbol) => DocumentSymbol {
                name: symbol.name,
                kind: symbol.kind,
                detail: None,
                container_name: symbol.container_name,
                tags: symbol.tags,
                deprecated: symbol.deprecated,
                selection_range: symbol.location.range,
                location: symbol.location,
                children: Vec::new(),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HierarchicalSymbol {
    name: String,
    kind: u32,
    detail: Option<String>,
    #[serde(default)]
    tags: Vec<u32>,
    #[serde(default)]
    deprecated: bool,
    range: Range,
    selection_range: Range,
    #[serde(default)]
    children: Vec<Self>,
}

impl HierarchicalSymbol {
    fn normalize(self, document_uri: &str) -> DocumentSymbol {
        DocumentSymbol {
            name: self.name,
            kind: self.kind,
            detail: self.detail,
            container_name: None,
            tags: self.tags,
            deprecated: self.deprecated,
            location: Location {
                uri: document_uri.to_owned(),
                range: self.range,
            },
            selection_range: self.selection_range,
            children: self
                .children
                .into_iter()
                .map(|child| child.normalize(document_uri))
                .collect(),
        }
    }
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
