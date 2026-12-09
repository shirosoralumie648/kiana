//! 协议内容块、注解与未知内容块的保留规则。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::json_serde::serialize_js_number_opt;
use super::lenient::{
    extra_fields, keys, map_field, number_field, object_of, optional_string, required_string,
    restore_unconsumed, typed_field,
};
use super::resources::{ResourceContents, resource_contents_from_value};

/// `ContentAnnotations`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContentAnnotations {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<Vec<Audience>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_js_number_opt"
    )]
    pub priority: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ContentAnnotations.audience` 的元素。
///
/// 经父结构体的宽松反序列化（`Resource`/`ResourceTemplate` 等的 `annotations` 字段）时走私有的
/// `ContentAnnotations::from_object`：数组里只识别 `"user"` / `"assistant"`，其他成员被丢弃
/// （不会进 `extra`）；`audience` 不是数组时整体读成 `None`，**非 `null`** 的原值由
/// `restore_unconsumed` 放回 `extra`。该函数在 `!value.is_null()` 处显式跳过 `null`，所以显式
/// `audience: null` 会被当作缺失、`from_object`/`from_value` 路径不会保留它；客户端路径由
/// `client.rs` 的 `patch_content_annotations`/`patch_nulls` 另行补回。注意直接对
/// `ContentAnnotations` 使用派生 `Deserialize` 是严格模式，未知成员会报错——两条路径行为不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audience {
    User,
    Assistant,
}

/// `TextContent`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TextContent {
    #[serde(rename = "type")]
    pub kind: TextKind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `TextContent.type` 的字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TextKind {
    #[default]
    #[serde(rename = "text")]
    Text,
}

impl TextContent {
    /// `{ type: "text", text }`。
    pub fn new(text: impl Into<String>) -> Self {
        TextContent {
            kind: TextKind::Text,
            text: text.into(),
            ..TextContent::default()
        }
    }
}

/// `ImageContent`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImageContent {
    #[serde(rename = "type")]
    pub kind: ImageKind,
    pub data: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ImageContent.type` 的字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ImageKind {
    #[default]
    #[serde(rename = "image")]
    Image,
}

impl ImageContent {
    /// `{ type: "image", data, mimeType }`。
    pub fn new(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        ImageContent {
            kind: ImageKind::Image,
            data: data.into(),
            mime_type: mime_type.into(),
            ..ImageContent::default()
        }
    }
}

/// `AudioContent`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AudioContent {
    #[serde(rename = "type")]
    pub kind: AudioKind,
    pub data: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `AudioContent.type` 的字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AudioKind {
    #[default]
    #[serde(rename = "audio")]
    Audio,
}

impl AudioContent {
    /// `{ type: "audio", data, mimeType }`。
    pub fn new(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        AudioContent {
            kind: AudioKind::Audio,
            data: data.into(),
            mime_type: mime_type.into(),
            ..AudioContent::default()
        }
    }
}

/// `ResourceLinkContent`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLinkContent {
    #[serde(rename = "type")]
    pub kind: ResourceLinkKind,
    pub uri: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_js_number_opt"
    )]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ResourceLinkContent.type` 的字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ResourceLinkKind {
    #[default]
    #[serde(rename = "resource_link")]
    ResourceLink,
}

impl ResourceLinkContent {
    /// `{ type: "resource_link", uri, name }`。
    pub fn new(uri: impl Into<String>, name: impl Into<String>) -> Self {
        ResourceLinkContent {
            kind: ResourceLinkKind::ResourceLink,
            uri: uri.into(),
            name: name.into(),
            ..ResourceLinkContent::default()
        }
    }
}

/// `EmbeddedResourceContent`。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedResourceContent {
    #[serde(rename = "type")]
    pub kind: EmbeddedResourceKind,
    pub resource: ResourceContents,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `EmbeddedResourceContent.type` 的字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EmbeddedResourceKind {
    #[default]
    #[serde(rename = "resource")]
    Resource,
}

/// `ContentBlock`：`TextContent | ImageContent | AudioContent | ResourceLinkContent |
/// EmbeddedResourceContent`，外加未知/畸形块的兜底。
///
/// 手写的 `Deserialize`（私有函数 `content_block_from_value`）按 `type` 字符串分派，与 TS 的
/// `switch (block.type)` 等价；枚举上的 `untagged` 只影响序列化，变体排列顺序仅作阅读提示。
/// 字段不符合已知变体（例如 `{type:"text"}` 缺 `text`）时落到 [`ContentBlock::Other`]，
/// `to_llm_content` 仍按原始 `type` 分派。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ContentBlock {
    Text(TextContent),
    Image(ImageContent),
    Audio(AudioContent),
    ResourceLink(ResourceLinkContent),
    EmbeddedResource(EmbeddedResourceContent),
    Other(Value),
}

impl ContentBlock {
    /// `block.type`（缺失或非字符串时为 `None`；`to_llm_content` 用 `String()` 版本）。
    pub fn type_name(&self) -> Option<&str> {
        match self {
            ContentBlock::Text(_) => Some("text"),
            ContentBlock::Image(_) => Some("image"),
            ContentBlock::Audio(_) => Some("audio"),
            ContentBlock::ResourceLink(_) => Some("resource_link"),
            ContentBlock::EmbeddedResource(_) => Some("resource"),
            ContentBlock::Other(value) => value.get("type").and_then(Value::as_str),
        }
    }

    /// 原始 JSON 视图（`to_llm_content` 对 `Other` 变体需要）。
    ///
    /// 类型化变体是**重新序列化**得到的对象（键序为字段声明序、`None` 字段省略），不是服务器
    /// 的原始字节；`Other` 才逐字返回。下游按原始字段分派（如
    /// `kiana-extensions::builtins` 的 `block_to_content`）依赖的就是这一视图。
    pub fn as_value(&self) -> Value {
        match self {
            ContentBlock::Text(text) => serde_json::to_value(text).unwrap_or(Value::Null),
            ContentBlock::Image(image) => serde_json::to_value(image).unwrap_or(Value::Null),
            ContentBlock::Audio(audio) => serde_json::to_value(audio).unwrap_or(Value::Null),
            ContentBlock::ResourceLink(link) => serde_json::to_value(link).unwrap_or(Value::Null),
            ContentBlock::EmbeddedResource(resource) => {
                serde_json::to_value(resource).unwrap_or(Value::Null)
            }
            ContentBlock::Other(value) => value.clone(),
        }
    }
}

impl ContentAnnotations {
    pub(super) fn from_object(map: &Map<String, Value>) -> Self {
        let audience = map.get("audience").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(|item| match item.as_str() {
                    Some("user") => Some(Audience::User),
                    Some("assistant") => Some(Audience::Assistant),
                    _ => None,
                })
                .collect()
        });
        let priority = number_field(map, "priority");
        let last_modified = optional_string(map, "lastModified");
        let mut extra = extra_fields(map, keys::CONTENT_ANNOTATIONS);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("audience", audience.is_some()),
                ("priority", priority.is_some()),
                ("lastModified", last_modified.is_some()),
            ],
        );
        ContentAnnotations {
            audience,
            priority,
            last_modified,
            extra,
        }
    }
}

impl TextContent {
    fn from_object(map: &Map<String, Value>) -> Self {
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let extra = extra_with_annotations_and_meta(
            map,
            keys::TEXT_CONTENT,
            annotations.is_some(),
            meta.is_some(),
        );
        TextContent {
            kind: TextKind::Text,
            text: required_string(map, "text"),
            annotations,
            meta,
            extra,
        }
    }
}

impl ImageContent {
    fn from_object(map: &Map<String, Value>) -> Self {
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let extra = extra_with_annotations_and_meta(
            map,
            keys::IMAGE_CONTENT,
            annotations.is_some(),
            meta.is_some(),
        );
        ImageContent {
            kind: ImageKind::Image,
            data: required_string(map, "data"),
            mime_type: required_string(map, "mimeType"),
            annotations,
            meta,
            extra,
        }
    }
}

impl AudioContent {
    fn from_object(map: &Map<String, Value>) -> Self {
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let extra = extra_with_annotations_and_meta(
            map,
            keys::AUDIO_CONTENT,
            annotations.is_some(),
            meta.is_some(),
        );
        AudioContent {
            kind: AudioKind::Audio,
            data: required_string(map, "data"),
            mime_type: required_string(map, "mimeType"),
            annotations,
            meta,
            extra,
        }
    }
}

impl ResourceLinkContent {
    fn from_object(map: &Map<String, Value>) -> Self {
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let size = number_field(map, "size");
        let title = optional_string(map, "title");
        let description = optional_string(map, "description");
        let mime_type = optional_string(map, "mimeType");
        let mut extra = extra_fields(map, keys::RESOURCE_LINK);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("annotations", annotations.is_some()),
                ("_meta", meta.is_some()),
                ("size", size.is_some()),
                ("title", title.is_some()),
                ("description", description.is_some()),
                ("mimeType", mime_type.is_some()),
            ],
        );
        ResourceLinkContent {
            kind: ResourceLinkKind::ResourceLink,
            uri: required_string(map, "uri"),
            name: required_string(map, "name"),
            title,
            description,
            mime_type,
            size,
            annotations,
            meta,
            extra,
        }
    }
}

impl EmbeddedResourceContent {
    fn from_object(map: &Map<String, Value>) -> Self {
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let extra = extra_with_annotations_and_meta(
            map,
            keys::EMBEDDED_RESOURCE,
            annotations.is_some(),
            meta.is_some(),
        );
        EmbeddedResourceContent {
            kind: EmbeddedResourceKind::Resource,
            resource: map
                .get("resource")
                .map(resource_contents_from_value)
                .unwrap_or_else(|| ResourceContents::Other(Value::Null)),
            annotations,
            meta,
            extra,
        }
    }
}

/// 按 `type` 判别内容块（`switch (block.type)` 的分支集合）。
///
/// `"audio"` 与 `"resource_link"` 需要**模板字面量插值**的字段（`mimeType`、`name`/`uri`）：
/// TS 在这些位置直接做 `` `${block.mimeType}` ``，缺失读作 `"undefined"`。类型化变体把它们存成
/// `String`，无法表达"缺失"，所以只有当这些字段确实是字符串时才落到类型化变体，否则保留
/// [`ContentBlock::Other`] 的原始 JSON，由 `other_block_to_llm_content` 按 `String()` 语义
/// 生成占位文本（`[audio undefined omitted]`、`undefined: undefined`）。
pub(super) fn content_block_from_value(value: &Value) -> ContentBlock {
    let Some(map) = value.as_object() else {
        return ContentBlock::Other(value.clone());
    };
    match map.get("type").and_then(Value::as_str) {
        // 类型化变体的必填字符串字段只有在**确实是字符串**时才能逐字往返；否则保留原始
        // `Value`（[`ContentBlock::Other`]），由 `other_block_to_llm_content` 按原始
        // `type` 分派。TS 的接口不做运行期校验，`{type:"text", text: 5}` 会原样通过。
        Some("text") if map.get("text").is_some_and(Value::is_string) => {
            ContentBlock::Text(TextContent::from_object(map))
        }
        Some("image")
            if map.get("data").is_some_and(Value::is_string)
                && map.get("mimeType").is_some_and(Value::is_string) =>
        {
            ContentBlock::Image(ImageContent::from_object(map))
        }
        Some("audio")
            if map.get("data").is_some_and(Value::is_string)
                && map.get("mimeType").is_some_and(Value::is_string) =>
        {
            ContentBlock::Audio(AudioContent::from_object(map))
        }
        Some("resource_link")
            if map.get("name").is_some_and(Value::is_string)
                && map.get("uri").is_some_and(Value::is_string) =>
        {
            ContentBlock::ResourceLink(ResourceLinkContent::from_object(map))
        }
        // `resource` 键缺失时保留原始 `Value`：TS 的 `"text" in undefined` 抛的是
        // `… in undefined`，显式 `resource: null` 抛 `… in null`，两者必须可区分。
        Some("resource") if map.contains_key("resource") => {
            ContentBlock::EmbeddedResource(EmbeddedResourceContent::from_object(map))
        }
        _ => ContentBlock::Other(value.clone()),
    }
}

/// `EmbeddedResourceContent` 的宽松反序列化。
impl<'de> serde::Deserialize<'de> for EmbeddedResourceContent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = object_of(deserializer)?;
        Ok(EmbeddedResourceContent::from_object(&map))
    }
}

/// `ContentBlock` 的宽松反序列化（按 `type` 分派，未知块保留原值）。
impl<'de> serde::Deserialize<'de> for ContentBlock {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(content_block_from_value(&value))
    }
}

/// 内容块的 `extra`：未知键 + 没能塞进 `annotations`/`_meta` 的原值（类型不符时 TS 原样保留）。
fn extra_with_annotations_and_meta(
    map: &Map<String, Value>,
    known: &[&str],
    annotations_consumed: bool,
    meta_consumed: bool,
) -> Map<String, Value> {
    let mut extra = extra_fields(map, known);
    restore_unconsumed(
        &mut extra,
        map,
        &[
            ("annotations", annotations_consumed),
            ("_meta", meta_consumed),
        ],
    );
    extra
}
