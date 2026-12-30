//! Private wire shapes and conversions used by response normalization.

use serde::de::DeserializeOwned;

use super::*;

pub(super) fn list<T: DeserializeOwned>(value: Value) -> serde_json::Result<Vec<T>> {
    Ok(serde_json::from_value::<Option<Vec<T>>>(value)?.unwrap_or_default())
}

pub(super) fn optional_data<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum WireLocation {
    Location(Location),
    Link(LocationLink),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LocationLink {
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
pub(super) struct WireHover {
    contents: WireHoverContents,
    range: Option<Range>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum WireHoverContents {
    Markup { kind: MarkupKind, value: String },
    Marked(OneOrMany<MarkedString>),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum MarkupKind {
    Plaintext,
    Markdown,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum MarkedString {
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
pub(super) enum WireDocumentSymbol {
    Hierarchical(HierarchicalSymbol),
    Flat(SymbolInformation<Location>),
}

impl WireDocumentSymbol {
    pub(super) fn normalize(self, document_uri: &str) -> DocumentSymbol {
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
pub(super) struct HierarchicalSymbol {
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
    pub(super) fn normalize(self, document_uri: &str) -> DocumentSymbol {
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
