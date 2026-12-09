//! 协议版本、握手参数与会话通知。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::jsonrpc::JsonRpcId;

use super::json_serde::{serialize_js_number, serialize_js_number_opt};
use super::lenient::{
    bool_field, extra_fields, keys, lenient_deserialize, lenient_deserialize_object, map_field,
    number_field, optional_string, required_string, restore_unconsumed, typed_field,
};
use super::tasks::ServerTaskCapabilities;

/// `LATEST_PROTOCOL_VERSION`：客户端默认请求的协议版本。
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// `SUPPORTED_PROTOCOL_VERSIONS`：客户端接受的服务器版本。
///
/// 服务器若不支持请求的版本，会用自己的最新版本作答，所以旧版本仍要接受
/// （对方是用旧 SDK 建的）。
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] = [
    LATEST_PROTOCOL_VERSION,
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

/// `SupportedProtocolVersion`（`typeof SUPPORTED_PROTOCOL_VERSIONS[number]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SupportedProtocolVersion {
    #[serde(rename = "2025-11-25")]
    V2025_11_25,
    #[serde(rename = "2025-06-18")]
    V2025_06_18,
    #[serde(rename = "2025-03-26")]
    V2025_03_26,
    #[serde(rename = "2024-11-05")]
    V2024_11_05,
}

impl SupportedProtocolVersion {
    /// 线上字符串（逐字）。
    pub fn as_str(self) -> &'static str {
        match self {
            SupportedProtocolVersion::V2025_11_25 => "2025-11-25",
            SupportedProtocolVersion::V2025_06_18 => "2025-06-18",
            SupportedProtocolVersion::V2025_03_26 => "2025-03-26",
            SupportedProtocolVersion::V2024_11_05 => "2024-11-05",
        }
    }

    /// 全部受支持版本，顺序与 [`SUPPORTED_PROTOCOL_VERSIONS`] 一致。
    pub const ALL: [SupportedProtocolVersion; 4] = [
        SupportedProtocolVersion::V2025_11_25,
        SupportedProtocolVersion::V2025_06_18,
        SupportedProtocolVersion::V2025_03_26,
        SupportedProtocolVersion::V2024_11_05,
    ];
}

impl std::fmt::Display for SupportedProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for SupportedProtocolVersion {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        SupportedProtocolVersion::ALL
            .into_iter()
            .find(|version| version.as_str() == value)
            .ok_or(())
    }
}

/// `SUPPORTED_PROTOCOL_VERSIONS.includes(value)`（`client.connect` 的校验）。
pub fn is_supported_protocol_version(value: &str) -> bool {
    SUPPORTED_PROTOCOL_VERSIONS.contains(&value)
}

/// `Implementation`（clientInfo / serverInfo）。
///
/// `name`/`version` 在线上是必填字段。宽松反序列化（`Implementation::from_value`）不对它们
/// 做类型校验：缺失/`null`/非字符串一律按 `String()` 或空串写入（模块文档的必填字段偏差）。
/// `client.rs` 的 `validate_initialize_result` 会在调用 `from_value` 之前先校验 `serverInfo`
/// 的这两个字段。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Implementation {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 未知字段原样保留。
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Implementation {
    /// `{ name, version }`。
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Implementation {
            name: name.into(),
            version: version.into(),
            title: None,
            extra: Map::new(),
        }
    }
}

/// `Root`（`roots/list` 的元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Root {
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `{ listChanged?: boolean }`（`ClientCapabilities.roots`、`ServerCapabilities.prompts` 等）。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListChangedCapability {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ServerCapabilities.resources`：`{ subscribe?, listChanged? }`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResourcesCapability {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ClientCapabilities`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roots: Option<ListChangedCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampling: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elicitation: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ServerCapabilities`。
///
/// 宽松反序列化只把**对象**形态的能力读进类型化字段；`capabilities.tools: true` 这类非对象
/// 原值留在 `extra`。因此判断"服务器是否声明了 tools"必须用 [`ServerCapabilities::has_tools`]
/// （JS truthiness），不能只看 `tools.is_some()`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerCapabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logging: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompts: Option<ListChangedCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourcesCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<ListChangedCapability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completions: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ServerCapabilities {
    /// Typed view of the server's experimental task capabilities.
    pub fn task_capabilities(&self) -> Option<ServerTaskCapabilities> {
        serde_json::from_value(self.extra.get("tasks")?.clone()).ok()
    }

    /// `serverCapabilities.tools` 是否为真（coding-agent 用它决定是否调用 `tools/list`，§30.5）。
    ///
    /// TS 的判定是 `client.serverCapabilities?.tools ? ... : ...`——**JS truthiness**，不是
    /// "字段是否存在"：`tools: true`/`[]`/`"x"` 为真，`tools: false`/`0`/`""`/`null` 为假。
    /// 非对象值没进 [`tools`](ServerCapabilities::tools)，而是被宽松反序列化留在 `extra` 里，
    /// 因此这里对 `extra` 里的原值再判一次 truthiness。
    pub fn has_tools(&self) -> bool {
        self.tools.is_some() || kiana_json::js_string::is_truthy(self.extra.get("tools"))
    }
}

/// `InitializeParams`（`initialize` 请求的 params）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: String,
    pub capabilities: ClientCapabilities,
    pub client_info: Implementation,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `InitializeResult`（`initialize` 的 result）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    pub capabilities: ServerCapabilities,
    pub server_info: Implementation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `ProgressNotification`。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressNotification {
    pub progress_token: JsonRpcId,
    /// 进度值。宽松反序列化把缺失/非数字读成 `NaN`（`ProgressNotification::from_value`），
    /// 序列化时经 `serialize_js_number` 写成 `null`（`JSON.stringify` 对 NaN 的行为）。
    #[serde(serialize_with = "serialize_js_number")]
    pub progress: f64,
    /// 总量；缺失/`null`/非数字都读成 `None`（`number_field`）。注意非数字原值不会进
    /// `extra`：`total` 属于已知键，`ProgressNotification::from_value` 也没有为它调用
    /// `restore_unconsumed`，因此该原值在往返中丢失。
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_js_number_opt"
    )]
    pub total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `CancelledNotification`。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelledNotification {
    pub request_id: JsonRpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Implementation {
    /// 宽松构造（非对象 → `None`）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let title = optional_string(map, "title");
        let mut extra = extra_fields(map, keys::IMPLEMENTATION);
        restore_unconsumed(&mut extra, map, &[("title", title.is_some())]);
        Some(Implementation {
            name: required_string(map, "name"),
            version: required_string(map, "version"),
            title,
            extra,
        })
    }
}

impl Root {
    /// 宽松构造。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let name = optional_string(map, "name");
        let mut extra = extra_fields(map, keys::ROOT);
        restore_unconsumed(&mut extra, map, &[("name", name.is_some())]);
        Some(Root {
            uri: required_string(map, "uri"),
            name,
            extra,
        })
    }
}

impl ListChangedCapability {
    fn from_object(map: &Map<String, Value>) -> Self {
        ListChangedCapability {
            list_changed: bool_field(map, "listChanged"),
            extra: extra_fields(map, keys::LIST_CHANGED),
        }
    }
}

impl ResourcesCapability {
    fn from_object(map: &Map<String, Value>) -> Self {
        ResourcesCapability {
            subscribe: bool_field(map, "subscribe"),
            list_changed: bool_field(map, "listChanged"),
            extra: extra_fields(map, keys::RESOURCES_CAPABILITY),
        }
    }
}

impl ClientCapabilities {
    fn from_object(map: &Map<String, Value>) -> Self {
        let experimental = map_field(map, "experimental");
        let roots = typed_field(map, "roots", |value| {
            value.as_object().map(ListChangedCapability::from_object)
        });
        let sampling = map_field(map, "sampling");
        let elicitation = map_field(map, "elicitation");
        let mut extra = extra_fields(map, keys::CLIENT_CAPABILITIES);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("experimental", experimental.is_some()),
                ("roots", roots.is_some()),
                ("sampling", sampling.is_some()),
                ("elicitation", elicitation.is_some()),
            ],
        );
        ClientCapabilities {
            experimental,
            roots,
            sampling,
            elicitation,
            extra,
        }
    }
}

impl ServerCapabilities {
    fn from_object(map: &Map<String, Value>) -> Self {
        let experimental = map_field(map, "experimental");
        let logging = map_field(map, "logging");
        let prompts = typed_field(map, "prompts", |value| {
            value.as_object().map(ListChangedCapability::from_object)
        });
        let resources = typed_field(map, "resources", |value| {
            value.as_object().map(ResourcesCapability::from_object)
        });
        let tools = typed_field(map, "tools", |value| {
            value.as_object().map(ListChangedCapability::from_object)
        });
        let completions = map_field(map, "completions");
        let mut extra = extra_fields(map, keys::SERVER_CAPABILITIES);
        restore_unconsumed(
            &mut extra,
            map,
            &[
                ("experimental", experimental.is_some()),
                ("logging", logging.is_some()),
                ("prompts", prompts.is_some()),
                ("resources", resources.is_some()),
                ("tools", tools.is_some()),
                ("completions", completions.is_some()),
            ],
        );
        ServerCapabilities {
            experimental,
            logging,
            prompts,
            resources,
            tools,
            completions,
            extra,
        }
    }
}

impl InitializeParams {
    /// 宽松构造（非对象 → `None`）。`capabilities`/`clientInfo` 是必填字段：缺失或类型不符
    /// 时退化成默认值，原值也不会进 `extra`（否则 `serde(flatten)` 会写出重复键，见模块文档
    /// 的必填字段偏差）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let capabilities = typed_field(map, "capabilities", |value| {
            value.as_object().map(ClientCapabilities::from_object)
        });
        let client_info = typed_field(map, "clientInfo", Implementation::from_value);
        // `capabilities`/`clientInfo` 是**必填**字段（总是被序列化），不能同时进 `extra`，
        // 否则 `serde(flatten)` 会写出重复键。类型不符时退化成默认值（已知偏差）。
        let extra = extra_fields(map, keys::INITIALIZE_PARAMS);
        Some(InitializeParams {
            protocol_version: required_string(map, "protocolVersion"),
            capabilities: capabilities.unwrap_or_default(),
            client_info: client_info.unwrap_or_default(),
            extra,
        })
    }
}

impl InitializeResult {
    /// 宽松构造（非对象 → `None`）。`capabilities`/`serverInfo` 的必填字段偏差同
    /// [`InitializeParams::from_value`]；`instructions` 只在字符串时进类型化字段，**非 `null`**
    /// 的其他原值由 `restore_unconsumed` 放回 `extra`。显式 `instructions: null` 被 `field()`
    /// 当作缺失，`from_value` 路径会丢失它；`client.rs` 的 `validate_initialize_result` 在调用
    /// 本函数后用 `patch_nulls` 把它补回 `extra`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let capabilities = typed_field(map, "capabilities", |value| {
            value.as_object().map(ServerCapabilities::from_object)
        });
        let server_info = typed_field(map, "serverInfo", Implementation::from_value);
        // `capabilities`/`serverInfo` 是**必填**字段（见 [`Tool::from_value`] 的同类说明）。
        let instructions = optional_string(map, "instructions");
        let mut extra = extra_fields(map, keys::INITIALIZE_RESULT);
        restore_unconsumed(&mut extra, map, &[("instructions", instructions.is_some())]);
        Some(InitializeResult {
            protocol_version: required_string(map, "protocolVersion"),
            capabilities: capabilities.unwrap_or_default(),
            server_info: server_info.unwrap_or_default(),
            instructions,
            extra,
        })
    }
}

impl ProgressNotification {
    /// 宽松构造；非对象、或 `progressToken` 不是合法 id 时返回 `None`（`client.rs` 的
    /// `handle_progress` 对这类通知直接忽略）。`progress` 缺失/非数字 → `NaN`；`message` 的
    /// **非 `null`** 且非字符串的原值由 `restore_unconsumed` 放回 `extra`。显式 `message: null`
    /// 被 `field()` 当作缺失，`from_value` 路径会丢失它；`client.rs` 的 `handle_progress` 不经过
    /// 本函数（它把原始 `Value` 直接交给进度回调），因此没有 `patch_nulls` 之类的补回。
    /// `progress`/`total` 的非数字原值同样不会保留（见字段文档）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let message = optional_string(map, "message");
        let mut extra = extra_fields(map, keys::PROGRESS);
        restore_unconsumed(&mut extra, map, &[("message", message.is_some())]);
        Some(ProgressNotification {
            progress_token: crate::jsonrpc::value_to_json_rpc_id(map.get("progressToken")?)?,
            progress: number_field(map, "progress").unwrap_or(f64::NAN),
            total: number_field(map, "total"),
            message,
            extra,
        })
    }
}

impl CancelledNotification {
    /// 宽松构造；`requestId` 不是合法 id 时返回 `None`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let reason = optional_string(map, "reason");
        let mut extra = extra_fields(map, keys::CANCELLED);
        restore_unconsumed(&mut extra, map, &[("reason", reason.is_some())]);
        Some(CancelledNotification {
            request_id: crate::jsonrpc::value_to_json_rpc_id(map.get("requestId")?)?,
            reason,
            extra,
        })
    }
}

lenient_deserialize!(
    Implementation,
    Root,
    InitializeParams,
    InitializeResult,
    ProgressNotification,
    CancelledNotification,
);
lenient_deserialize_object!(
    ListChangedCapability,
    ResourcesCapability,
    ClientCapabilities,
    ServerCapabilities,
);
