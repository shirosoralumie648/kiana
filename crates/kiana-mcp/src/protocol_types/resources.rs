//! 资源描述、模板、列表与读取内容的线格式。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::content::ContentAnnotations;
use super::json_serde::serialize_js_number_opt;
use super::lenient::{
    extra_fields, keys, lenient_deserialize, list_of, map_field, number_field, optional_string,
    required_string, restore_unconsumed, string_field, typed_field,
};

/// `Resource`（`resources/list` 的元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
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

/// `ResourceTemplate`（`resources/templates/list` 的元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResourceTemplate {
    pub uri_template: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ContentAnnotations>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ListResourcesResult`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListResourcesResult {
    pub resources: Vec<Resource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ListResourceTemplatesResult`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListResourceTemplatesResult {
    pub resource_templates: Vec<ResourceTemplate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ReadResourceResult`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReadResourceResult {
    pub contents: Vec<ResourceContents>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `TextResourceContents`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TextResourceContents {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub text: String,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `BlobResourceContents`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BlobResourceContents {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub blob: String,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `TextResourceContents | BlobResourceContents`（外加畸形值的兜底）。
///
/// TS 用 `"text" in resource` 判别（**键存在**即可，即使值是 `undefined`）；手写的
/// `Deserialize`（私有函数 `resource_contents_from_value`）同样 text 优先，字段类型不符时
/// 落到 [`ResourceContents::Other`] 保留原值。枚举上的 `untagged` 只影响序列化，不参与判别。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ResourceContents {
    Text(TextResourceContents),
    Blob(BlobResourceContents),
    Other(Value),
}

impl ResourceContents {
    /// `uri`（三种变体都有；非对象时为 `None`）。
    pub fn uri(&self) -> Option<&str> {
        match self {
            ResourceContents::Text(text) => Some(&text.uri),
            ResourceContents::Blob(blob) => Some(&blob.uri),
            ResourceContents::Other(value) => value.get("uri").and_then(Value::as_str),
        }
    }

    /// 原始 JSON 视图（`Other` 变体返回自身）。
    ///
    /// 类型化变体是**重新序列化**得到的对象：键序是结构体字段声明序，`None` 字段被省略，
    /// 与服务器原始字节/键序可能不同；需要逐字原样时必须用 `Other`。序列化失败时按
    /// `Value::Null` 兜底（`unwrap_or`）。
    pub fn as_value(&self) -> Value {
        match self {
            ResourceContents::Text(text) => serde_json::to_value(text).unwrap_or(Value::Null),
            ResourceContents::Blob(blob) => serde_json::to_value(blob).unwrap_or(Value::Null),
            ResourceContents::Other(value) => value.clone(),
        }
    }
}

impl Resource {
    /// 宽松构造。
    ///
    /// `name` 缺失/`null` 时按 `client.ts` 的 `toResource` 语义用 `uri` 回填
    /// （`item.name ?? item.uri`）：有些服务器不填 `name`，而 TS 客户端明确容忍。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let uri = required_string(map, "uri");
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let size = number_field(map, "size");
        let mut extra = extra_fields(map, keys::RESOURCE);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("annotations", annotations.is_some()),
                ("_meta", meta.is_some()),
                ("size", size.is_some()),
            ],
        );
        let title = optional_string(map, "title");
        let description = optional_string(map, "description");
        let mime_type = optional_string(map, "mimeType");
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("title", title.is_some()),
                ("description", description.is_some()),
                ("mimeType", mime_type.is_some()),
            ],
        );
        Some(Resource {
            uri: uri.clone(),
            name: string_field(map, "name").unwrap_or_else(|| uri.clone()),
            title,
            description,
            mime_type,
            size,
            annotations,
            meta,
            extra,
        })
    }
}

impl ResourceTemplate {
    /// 宽松构造（`name` 缺失/`null` 时用 `uriTemplate` 回填，同 `toResourceTemplate`）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let uri_template = required_string(map, "uriTemplate");
        let annotations = typed_field(map, "annotations", |value| {
            value.as_object().map(ContentAnnotations::from_object)
        });
        let meta = map_field(map, "_meta");
        let mut extra = extra_fields(map, keys::RESOURCE_TEMPLATE);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("annotations", annotations.is_some()),
                ("_meta", meta.is_some()),
            ],
        );
        let title = optional_string(map, "title");
        let description = optional_string(map, "description");
        let mime_type = optional_string(map, "mimeType");
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("title", title.is_some()),
                ("description", description.is_some()),
                ("mimeType", mime_type.is_some()),
            ],
        );
        Some(ResourceTemplate {
            uri_template: uri_template.clone(),
            name: string_field(map, "name").unwrap_or_else(|| uri_template.clone()),
            title,
            description,
            mime_type,
            annotations,
            meta,
            extra,
        })
    }
}

impl ListResourcesResult {
    /// 宽松构造（非对象 → `None`）：`resources` 非数组 → 空列表，元素不是对象时被跳过；
    /// `nextCursor` 的**非 `null`** 且非字符串原值留在 `extra`。显式 `nextCursor: null` 被
    /// `field()` 当作缺失、`from_value` 路径不会保留它；`client.rs` 走的是 `validate_list_page`
    /// 而不是本函数，那里把 `null` 与空串都视为最后一页（见其文档）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let next_cursor = optional_string(map, "nextCursor");
        let mut extra = extra_fields(map, keys::LIST_RESOURCES);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("_meta", meta.is_some()),
                ("nextCursor", next_cursor.is_some()),
            ],
        );
        Some(ListResourcesResult {
            resources: list_of(map, "resources", Resource::from_value),
            next_cursor,
            meta,
            extra,
        })
    }
}

impl ListResourceTemplatesResult {
    /// 宽松构造（非对象 → `None`）：`resourceTemplates` 非数组 → 空列表，元素不是对象时被
    /// 跳过；`nextCursor` 的**非 `null`** 且非字符串原值留在 `extra`。显式 `nextCursor: null`
    /// 被 `field()` 当作缺失、`from_value` 路径不会保留它；`client.rs` 走的是
    /// `validate_list_page` 而不是本函数，那里把 `null` 与空串都视为最后一页（见其文档）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let next_cursor = optional_string(map, "nextCursor");
        let mut extra = extra_fields(map, keys::LIST_RESOURCE_TEMPLATES);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("_meta", meta.is_some()),
                ("nextCursor", next_cursor.is_some()),
            ],
        );
        Some(ListResourceTemplatesResult {
            resource_templates: list_of(map, "resourceTemplates", ResourceTemplate::from_value),
            next_cursor,
            meta,
            extra,
        })
    }
}

impl ReadResourceResult {
    /// 宽松构造（非对象 → `None`）：`contents` 非数组 → 空列表；每个元素按私有的
    /// `resource_contents_from_value` 判别，无法类型化时保留为 [`ResourceContents::Other`]。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let meta = map_field(map, "_meta");
        let mut extra = extra_fields(map, keys::READ_RESOURCE);
        restore_unconsumed(&mut extra, map, &[("_meta", meta.is_some())]);
        Some(ReadResourceResult {
            contents: list_of(map, "contents", |value| {
                Some(resource_contents_from_value(value))
            }),
            meta,
            extra,
        })
    }
}

impl TextResourceContents {
    fn from_object(map: &Map<String, Value>) -> Self {
        let meta = map_field(map, "_meta");
        let mime_type = optional_string(map, "mimeType");
        let mut extra = extra_fields(map, keys::TEXT_RESOURCE);
        restore_unconsumed(
            &mut extra,
            map,
            &[("_meta", meta.is_some()), ("mimeType", mime_type.is_some())],
        );
        TextResourceContents {
            uri: required_string(map, "uri"),
            mime_type,
            text: required_string(map, "text"),
            meta,
            extra,
        }
    }
}

impl BlobResourceContents {
    fn from_object(map: &Map<String, Value>) -> Self {
        let meta = map_field(map, "_meta");
        let mime_type = optional_string(map, "mimeType");
        let mut extra = extra_fields(map, keys::BLOB_RESOURCE);
        restore_unconsumed(
            &mut extra,
            map,
            &[("_meta", meta.is_some()), ("mimeType", mime_type.is_some())],
        );
        BlobResourceContents {
            uri: required_string(map, "uri"),
            mime_type,
            blob: required_string(map, "blob"),
            meta,
            extra,
        }
    }
}

/// `"text" in resource` 的分支选择（§30.12：**键存在**即可，与值的类型无关）。
///
/// 这正是 TS 与"按字段类型猜测"的区别：`{uri, text: null, mimeType:"image/png", blob:"b"}`
/// 在 TS 里走文本分支（`text` 原样是 `null`），而不是图片分支。见 `resource_to_llm_content`。
///
/// `blob` 分支只在能**逐字**表达时才用类型化的 [`BlobResourceContents`]：`uri` 与 `blob` 都
/// 必须是字符串、`mimeType` 必须是缺失/`null`/字符串。否则（`uri` 缺失或非字符串、`mimeType` 是数字/对象…）
/// 落到 [`ResourceContents::Other`]，由 `resource_value_to_llm_content` 按 TS 的模板字面量与
/// 可选链语义处理：
/// - `uri` 缺失 → `"[binary resource undefined …]"`、`uri: null` → `"… null …"`
///   （类型化的 `uri: String` 只能给出空串，评审 finding #1）；
/// - `mimeType` 非字符串时 TS 抛 `TypeError: resource.mimeType?.startsWith is not a function`
///   （评审 finding #4），类型化字段的 `String()` 强制转换会伪造一个占位值。
pub(super) fn resource_contents_from_value(value: &Value) -> ResourceContents {
    if let Some(map) = value.as_object() {
        // `"text" in resource` 优先**且互斥**：有 `text` 键就只能是文本资源（类型化或原样保留），
        // 绝不能因为 `text` 不是字符串而落到 `blob` 分支。
        if map.contains_key("text") {
            return if can_use_typed_text_resource(map) {
                ResourceContents::Text(TextResourceContents::from_object(map))
            } else {
                ResourceContents::Other(value.clone())
            };
        }
        if map.contains_key("blob") && can_use_typed_blob(map) {
            return ResourceContents::Blob(BlobResourceContents::from_object(map));
        }
    }
    ResourceContents::Other(value.clone())
}

/// `TextResourceContents` 能否逐字表达这个对象：`uri` 与 `text` 都必须是字符串。
///
/// TS 的接口不做运行期校验，`{uri:"u", text: 5}` 会原样往返；类型化的 `text: String` 只能按
/// `String()` 写成 `"5"`，因此这类对象落到 [`ResourceContents::Other`] 保留原值（评审
/// finding #6）。`to_llm_content` 仍然按 `"text" in resource` 走文本分支。
fn can_use_typed_text_resource(map: &Map<String, Value>) -> bool {
    map.get("uri").is_some_and(Value::is_string) && map.get("text").is_some_and(Value::is_string)
}

/// `BlobResourceContents` 能否逐字表达这个对象（见 [`resource_contents_from_value`]）。
///
/// `blob` 也必须是字符串：`required_string` 会把 `{blob: 5}` 写成 `"5"`、把 `{blob: {}}`
/// 写成 `"[object Object]"`（评审 finding #1 的同类问题）。类型化字段是 `String`，非字符串值
/// 只能落到 [`ResourceContents::Other`] 才能逐字往返；`to_llm_content` 那边 `Other` 分支仍按
/// 模板字面量给出同样的文本。
fn can_use_typed_blob(map: &Map<String, Value>) -> bool {
    map.get("uri").is_some_and(Value::is_string)
        && map.get("blob").is_some_and(Value::is_string)
        && matches!(
            map.get("mimeType"),
            None | Some(Value::Null) | Some(Value::String(_))
        )
}

/// `ResourceContents` 的宽松反序列化（**键存在**即选分支，见 §30.12）。
impl<'de> serde::Deserialize<'de> for ResourceContents {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(resource_contents_from_value(&value))
    }
}

lenient_deserialize!(
    Resource,
    ResourceTemplate,
    ListResourcesResult,
    ListResourceTemplatesResult,
    ReadResourceResult,
);
