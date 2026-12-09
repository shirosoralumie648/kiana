//! 宽松反序列化的共享字段规则、已知键与 serde 宏。
//!
//! TS 的这些接口只是编译期声明：运行期客户端只校验一个子集（`client.ts` 的
//! `isTool`/`isResource`/…），其余字段原样传递。若 Rust 用派生的 `Deserialize` 要求字段类型
//! 严格匹配，服务器发来的 `{"uri":"file:///a"}`（缺 `name`，`client.ts` 明确容忍）或
//! `description: 5` 就会整体失败，而 TS 会照收不误。因此这些结构体不派生 `Deserialize`，
//! 统一用下面的宽松规则：
//!
//! - 字符串字段：缺失/`null` → `None`，非字符串按 `String()` 转换（模板字面量语义）；
//! - 对象/数组字段类型不符 → 字段归 `None`，原值留在 `extra` 里；
//! - 未知键一律进 `extra`（逐字往返）。

use serde::Deserialize;
use serde_json::{Map, Value};

/// 取一个对象字段；缺失与显式 `null` 同等对待（TS 的 `?? undefined`）。
fn field<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|value| !value.is_null())
}

/// `String(value)` 形式的字符串字段。
pub(super) fn string_field(map: &Map<String, Value>, key: &str) -> Option<String> {
    field(map, key).map(|value| kiana_json::js_string::js_string(Some(value)))
}

/// 必填字符串：缺失时为空串（TS 运行期不校验）。
pub(super) fn required_string(map: &Map<String, Value>, key: &str) -> String {
    string_field(map, key).unwrap_or_default()
}

/// **可选**字符串字段：只有真正的字符串才进类型化字段。
///
/// TS 的接口不做运行期校验，`mimeType: 5` 会原样往返；`Option<String>` 只能按 `String()` 写成
/// `"5"`（伪造了一个值）。因此非字符串值 → `None`，原值由调用方的 `restore_unconsumed`
/// 放进 `extra`，序列化时 `skip_serializing_if` 让类型化字段缺席、`extra` 写出原值。
pub(super) fn optional_string(map: &Map<String, Value>, key: &str) -> Option<String> {
    field(map, key).and_then(Value::as_str).map(str::to_owned)
}

/// 布尔字段（`null`/非布尔 → `None`）。与 `optional_string` 一样只做类型判断，不负责保留
/// 原值：需要逐字往返的调用方要把 `(key, field.is_some())` 传给 `restore_unconsumed`。
pub(super) fn bool_field(map: &Map<String, Value>, key: &str) -> Option<bool> {
    field(map, key).and_then(Value::as_bool)
}

/// 数字字段（`null`/非数字 → `None`）。
pub(super) fn number_field(map: &Map<String, Value>, key: &str) -> Option<f64> {
    field(map, key).and_then(Value::as_f64)
}

/// 子对象字段：非对象值不算（原值留在 `extra`）。
pub(super) fn typed_field<T>(
    map: &Map<String, Value>,
    key: &str,
    convert: impl Fn(&Value) -> Option<T>,
) -> Option<T> {
    field(map, key)
        .filter(|value| value.is_object())
        .and_then(convert)
}

/// `Record<string, unknown>` 字段。
pub(super) fn map_field(map: &Map<String, Value>, key: &str) -> Option<Map<String, Value>> {
    field(map, key).and_then(|value| value.as_object().cloned())
}

/// 未消费的键 → `extra`（保持插入序）。
pub(super) fn extra_fields(map: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    map.iter()
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// 类型不符、没能塞进类型化字段的**已知**键也要原样保留（TS 的接口不做运行期校验，
/// `_meta: 1` 会照原样留在对象里）。`checks` 是 `(键, 是否已消费)`。
pub(super) fn restore_unconsumed(
    extra: &mut Map<String, Value>,
    map: &Map<String, Value>,
    checks: &[(&str, bool)],
) {
    for (key, consumed) in checks {
        if !consumed
            && let Some(value) = map.get(*key)
            && !value.is_null()
        {
            extra.insert((*key).to_owned(), value.clone());
        }
    }
}

/// 反序列化对象；非对象报错（这些结构体都要求对象）。
pub(super) fn object_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Map<String, Value>, D::Error> {
    use serde::de::Error;
    match Value::deserialize(deserializer)? {
        Value::Object(map) => Ok(map),
        other => Err(D::Error::custom(format!(
            "expected an object, found {}",
            kiana_json::js_string::js_typeof(&other).as_str()
        ))),
    }
}

/// 数组字段：非数组为空；元素转换返回 `None` 时被**跳过**（例如 `tools: [1]` 得到空列表而
/// 不是错误）。`client.rs` 的校验函数（`validateListPage`、`validate_read_resource_result`
/// 等）在调用这些 `from_value` 之前已校验过元素形状；直接调用 `from_value` 的代码没有这层保护。
pub(super) fn list_of<T>(
    map: &Map<String, Value>,
    key: &str,
    convert: impl Fn(&Value) -> Option<T>,
) -> Vec<T> {
    map.get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(convert).collect())
        .unwrap_or_default()
}

/// 已知键清单（用于把未知键收进 `extra`）。
///
/// 数组里的名字是**线上**（camelCase）键名，必须与结构体字段的 `rename`/`rename_all` 一致：
/// 若新增类型化字段却漏登记，该键会先被 `extra_fields` 保留，再与类型化字段一起被
/// `serde(flatten)` 写出，产生重复键。这些常量只在私有模块内使用，不属于公开 API，因此
/// 不逐个加文档。
pub(super) mod keys {
    pub const IMPLEMENTATION: &[&str] = &["name", "version", "title"];
    pub const ROOT: &[&str] = &["uri", "name"];
    pub const LIST_CHANGED: &[&str] = &["listChanged"];
    pub const RESOURCES_CAPABILITY: &[&str] = &["subscribe", "listChanged"];
    pub const CLIENT_CAPABILITIES: &[&str] = &["experimental", "roots", "sampling", "elicitation"];
    pub const SERVER_CAPABILITIES: &[&str] = &[
        "experimental",
        "logging",
        "prompts",
        "resources",
        "tools",
        "completions",
    ];
    pub const INITIALIZE_PARAMS: &[&str] = &["protocolVersion", "capabilities", "clientInfo"];
    pub const INITIALIZE_RESULT: &[&str] = &[
        "protocolVersion",
        "capabilities",
        "serverInfo",
        "instructions",
    ];
    pub const PROGRESS: &[&str] = &["progressToken", "progress", "total", "message"];
    pub const CANCELLED: &[&str] = &["requestId", "reason"];
    pub const TOOL_ANNOTATIONS: &[&str] = &[
        "title",
        "readOnlyHint",
        "destructiveHint",
        "idempotentHint",
        "openWorldHint",
    ];
    pub const TOOL_EXECUTION: &[&str] = &["taskSupport"];
    pub const TOOL: &[&str] = &[
        "name",
        "title",
        "description",
        "inputSchema",
        "outputSchema",
        "annotations",
        "execution",
        "_meta",
    ];
    pub const LIST_TOOLS: &[&str] = &["tools", "nextCursor", "_meta"];
    pub const PROMPT_ARGUMENT: &[&str] = &["name", "description", "required"];
    pub const PROMPT: &[&str] = &["name", "title", "description", "arguments", "_meta"];
    pub const LIST_PROMPTS: &[&str] = &["prompts", "nextCursor", "_meta"];
    pub const PROMPT_MESSAGE: &[&str] = &["role", "content"];
    pub const GET_PROMPT: &[&str] = &["description", "messages", "_meta"];
    pub const RESOURCE: &[&str] = &[
        "uri",
        "name",
        "title",
        "description",
        "mimeType",
        "size",
        "annotations",
        "_meta",
    ];
    pub const RESOURCE_TEMPLATE: &[&str] = &[
        "uriTemplate",
        "name",
        "title",
        "description",
        "mimeType",
        "annotations",
        "_meta",
    ];
    pub const LIST_RESOURCES: &[&str] = &["resources", "nextCursor", "_meta"];
    pub const LIST_RESOURCE_TEMPLATES: &[&str] = &["resourceTemplates", "nextCursor", "_meta"];
    pub const READ_RESOURCE: &[&str] = &["contents", "_meta"];
    pub const CALL_TOOL_RESULT: &[&str] = &["content", "structuredContent", "isError", "_meta"];
    pub const CONTENT_ANNOTATIONS: &[&str] = &["audience", "priority", "lastModified"];
    pub const TEXT_CONTENT: &[&str] = &["type", "text", "annotations", "_meta"];
    pub const IMAGE_CONTENT: &[&str] = &["type", "data", "mimeType", "annotations", "_meta"];
    pub const AUDIO_CONTENT: &[&str] = &["type", "data", "mimeType", "annotations", "_meta"];
    pub const RESOURCE_LINK: &[&str] = &[
        "type",
        "uri",
        "name",
        "title",
        "description",
        "mimeType",
        "size",
        "annotations",
        "_meta",
    ];
    pub const TEXT_RESOURCE: &[&str] = &["uri", "mimeType", "text", "_meta"];
    pub const BLOB_RESOURCE: &[&str] = &["uri", "mimeType", "blob", "_meta"];
    pub const EMBEDDED_RESOURCE: &[&str] = &["type", "resource", "annotations", "_meta"];
}

/// 为宽松结构体生成 `Deserialize`（统一走 `from_value`）。
///
/// 生成的实现先 `object_of` 整体读入对象，再调用各类型的 `from_value`。错误语义：输入非
/// 对象时返回 `expected an object, found <typeof>`；`from_value` 返回 `None`（如
/// [`CallToolResult`](super::CallToolResult) 的 `content` 非数组、通知的 id 非法）时统一返回 `expected an object`
/// ——这是 serde 错误，不是 [`McpTransportError`](crate::auth_provider::McpTransportError)。
macro_rules! lenient_deserialize {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'de> serde::Deserialize<'de> for $type {
                fn deserialize<D: serde::Deserializer<'de>>(
                    deserializer: D,
                ) -> Result<Self, D::Error> {
                    use serde::de::Error;
                    let map = $crate::protocol_types::lenient::object_of(deserializer)?;
                    <$type>::from_value(&serde_json::Value::Object(map))
                        .ok_or_else(|| D::Error::custom("expected an object"))
                }
            }
        )*
    };
}

/// 只有 `from_object` 的结构体（对象的持有者是父结构体，外部不直接反序列化）。
///
/// 这些类型没有公开的 `from_value`：父结构体先拿到对象 map，再按字段调用私有的
/// `from_object`。生成的 `Deserialize` 只做 `object_of` + `from_object`；非对象输入报
/// `expected an object, found <typeof>`。
macro_rules! lenient_deserialize_object {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'de> serde::Deserialize<'de> for $type {
                fn deserialize<D: serde::Deserializer<'de>>(
                    deserializer: D,
                ) -> Result<Self, D::Error> {
                    let map = $crate::protocol_types::lenient::object_of(deserializer)?;
                    Ok(<$type>::from_object(&map))
                }
            }
        )*
    };
}

pub(super) use {lenient_deserialize, lenient_deserialize_object};
