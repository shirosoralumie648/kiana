//! modes/rpc/rpc-types.ts：RPC 协议的 wire 模型（纯类型，无 I/O）。
//!
//! TS: `packages/coding-agent/src/modes/rpc/rpc-types.ts`（spec §2.5）。
//!
//! # 这个文件解决什么问题
//!
//! RPC 模式（[`crate::rpc_mode`]）与客户端（[`crate::rpc_client`]）之间靠 stdin/stdout 上的
//! JSON 行通信。客户端用字段名和字段是否存在区分响应状态，例如 `null` 与缺键含义不同。
//! 这里用带 `serde` 属性的 enum 和 struct 建模，以便服务端与客户端共享同一字段约定。
//! 写出端的快照测试固定键序和字节表示，可检查序列化改动是否改变已有客户端收到的记录。
//!
//! # 在 crate 中的位置与使用方式
//!
//! - 服务端（[`crate::rpc_mode`]）写 `success` / `error` 记录用 [`RpcResponse`]，写扩展 UI 请求
//!   用 [`RpcExtensionUIRequest`]；但命令分发本身操作的是原始 [`Value`]，连
//!   `extension_ui_response` 也是按 `type`/`id` 原样 resolve 回 oneshot（见下“设计约束”最后
//!   一条）。
//! - 客户端（[`crate::rpc_client`]）把子进程 stdout 上的响应对象经 `response_from_value`
//!   转成 [`RpcResponse`]，把 `get_state` 的 `data` 反序列化成 [`RpcSessionState`]。
//! - 再导出面：[`crate::rpc_mode`] 与 [`crate::index`] 各再导出其中 5 个类型（`RpcCommand`、
//!   `RpcExtensionUIRequest`、`RpcExtensionUIResponse`、`RpcResponse`、`RpcSessionState`）；
//!   crate 根的 `pub use rpc_types::*` 暴露本文件的全部公开项，`kiana-coding-agent` 的
//!   `sdk_exports` 再把那 5 个名字暴露给 SDK 用户，因此本文件的类型是公开契约的一部分。
//!
//! 本文件不做任何 I/O。写出时不要直接 `serde_json 的直接字符串序列化`：stdout 记录须经
//! [`crate::json_event::serialize_wire_line`] / [`crate::json_event::serialize_event_line`]，
//! 需要跨进程发往子进程 stdin 的 JSON 行用 [`crate::jsonl::serialize_json_line`]（见 crate 根
//! 的写出纪律）。这层统一负责既有客户端收到的数字格式、字符串转义和键序。
//!
//! 导出符号 8 个：`RpcCommand`（36 个 `type` 分支）、`RpcSlashCommand`、`RpcSessionState`、
//! `RpcResponse`、`RpcExtensionUIRequest`（9 种 method）、`RpcExtensionUIResponse`（3 种）、
//! `RpcCommandType`。
//!
//! ## 设计约束
//!
//! - **不使用 `#[serde(flatten)]`**：serde 的 flatten 用中间 `Content` 重排键，破坏 wire 键序。
//!   [`RpcExtensionUIRequest`] 因此用“所有 method 字段的超集结构 + 单一插入顺序”表达
//!   §2.5.5 的 9 种形状（每个 method 的键序都恰好是声明序的子序列）。
//!   另外本节所有“声明序即输出序”的说法都依赖工作区启用的 `serde_json` 的
//!   `preserve_order` 特性（根 `Cargo.toml`）；没有它，`Value`/`Map` 会把键按字典序重排。
//! - `id` 在 [`RpcCommand`] 的每个分支里都是**最后一个**字段并跳过 `None`（TS 的 `id?: string`
//!   在 `JSON.stringify` 时被省略）。
//! - [`RpcResponse`] 的 `id`/`command`/`data` 用 [`Value`]：显式 `null`、非字符串 id/command、
//!   `data: null` 与 `data: undefined` 的区别都必须原样保留（`Option<Value>` 的 `None` 表示
//!   键缺失，`Some(Value::Null)` 表示键存在且为 `null`）。`error: ""` 也必须保留。
//! - 服务端本身解析原始 [`Value`]（`handleInputLine`），不会反序列化成这些类型；`RpcSessionState`
//!   与 `RpcExtensionUIResponse` 的写出同理（服务端手工构造 `Map` 以控制键序）。这些 `derive`
//!   服务于公开契约、客户端实现与测试。因此本文件的 `Deserialize` 实现不做字段校验——缺失
//!   必需字段在 TS 里表现为运行期 `undefined`（随后在业务代码里抛 TypeError），Rust 侧则在
//!   `serde` 层报错；实际的服务端分发路径不经过这里（spec §2.5.1）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use kiana_agent_core::QueueMode;
use kiana_agent_core::ThinkingLevel;
use kiana_ai::types::Model;

/// `RpcSlashCommand`：可直接通过 `prompt` 触发的命令。
///
/// TS: `rpc-types.ts#RpcSlashCommand`。与 `core/slash-commands.ts#SlashCommandInfo` 结构相同，
/// 按 `docs/wiki/reference/ARCHITECTURE.md` §3.5 直接复用 `kiana-core` 的唯一定义（不复制第二份）。
///
/// 它是 `get_commands` 响应 `data.commands[]` 的元素类型。被复用的类型本身带
/// `rename_all = "camelCase"`，字段顺序为 `name`、`description`、`source`、`sourceInfo`
/// （`description` 为 `None` 时省略键）。不过服务端并不序列化这个别名：`rpc_mode.rs` 的
/// `slash_command_value` 手工构造 `Map` 得到同样的键序，因为 `source` 在那里是运行时字符串。
/// 改动 `kiana-core` 的定义会直接改变本别名的 wire 形状，属跨 crate 的冻结契约。
pub use kiana_core::slash_commands::SlashCommandInfo as RpcSlashCommand;

mod command_type;
pub use command_type::RpcCommandType;
mod commands;
pub use commands::{CheckpointScope, RpcCommand};

/// `RpcResponse`：stdout 上的响应记录。
///
/// TS: `rpc-types.ts#RpcResponse`（33 个成功分支 + 1 个通用错误分支）。所有可选键在
/// `None` 时省略；`Some(Value::Null)` 保留显式 `null`。反序列化同样保留“键存在且为
/// `null`”与“键缺失”的区别（`deserialize_present_json`，见本文件末尾的私有辅助函数）：
/// 客户端拿到的 `data: null` 与 `undefined` 在 TS 里语义不同（`getData` 返回 `null` vs
/// `undefined`）；`rpc_client.rs` 的 `optional_data` 把“无 `data` 键”与 `data: null` 都归为
/// `None`，而 `get_data` 仍保留二者区别。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    /// 请求 id（客户端原样带回；解析错误记录没有 id）。
    ///
    /// 用 [`Value`] 而非 `String`：TS 客户端发来的 `id` 可以是任意 JSON 值，
    /// 服务端只负责原样回带，不校验类型。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub id: Option<Value>,
    /// 固定为 `"response"`。
    #[serde(rename = "type")]
    pub kind: RpcResponseType,
    /// 命令名；解析错误为 `"parse"`，未知命令为未知的 `type` 字符串。同样不限于字符串：
    /// 顶层非对象时 TS 的 `command.type` 是 `undefined`，回带的 `command` 键被省略。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub command: Option<Value>,
    /// 是否成功。
    pub success: bool,
    /// 成功时的数据（`None` = 无 `data` 键；`Some(Null)` = `"data":null`）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub data: Option<Value>,
    /// 失败时的错误文本（`Some("")` 也保留）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 已序列化的一整行 JSON（含结尾 `\n`）。
    ///
    /// 用于 `get_tree`/`get_entries`/`get_messages` 这类可能包含任意深嵌套会话数据的
    /// 响应：这些值在 64 MiB 栈的线程上构造、重排并序列化，主线程只拿到一行浅字符串，
    /// 避免深 `Value` 的递归 `Drop` 打爆默认栈。`handle_input_line` 检测到该字段时直接
    /// 写出，不再走 `serialize_wire_line`。
    #[serde(skip)]
    pub raw_line: Option<String>,
}

impl RpcResponse {
    /// 成功响应。`data` 为 `None` 时不写 `data` 键（TS 的 `data: undefined`），
    /// `Some(Value::Null)` 写出 `"data":null`——两者在 wire 上不同（见 [`RpcResponse`] 文档）。
    pub fn success(id: Option<Value>, command: Option<Value>, data: Option<Value>) -> Self {
        Self {
            id,
            kind: RpcResponseType::Response,
            command,
            success: true,
            data,
            error: None,
            raw_line: None,
        }
    }

    /// 成功响应，但数据已经由大栈线程序列化成完整的一行 JSON（含 `\n`）。
    ///
    /// `raw_line` 里的文本必须已经包含 `id`/`type`/`command`/`success`/`data` 全部字段；
    /// 写出路径会原样发送，不再做键序重排或 `JSON.stringify`。
    pub fn success_raw_line(line: String) -> Self {
        Self {
            id: None,
            kind: RpcResponseType::Response,
            command: None,
            success: true,
            data: None,
            error: None,
            raw_line: Some(line),
        }
    }

    /// 失败响应。`error` 接受空串并原样保留——客户端的 `get_data` 直接用该文本构造错误，
    /// TS 侧 `Error.message` 也可以是空串，不能把它当成“无错误”而丢弃。
    /// 服务端实际走的是 `rpc_mode.rs` 里直接构造本结构体的 `error_response`，参数来源有两类：
    /// JSON 解析失败为 `(None, Some("parse"))`，命令处理返回 `Err` 时为原始 `id`/`type`
    /// （顶层非对象时二者可能都是 `None`）。
    pub fn error(id: Option<Value>, command: Option<Value>, error: impl Into<String>) -> Self {
        Self {
            id,
            kind: RpcResponseType::Response,
            command,
            success: false,
            data: None,
            error: Some(error.into()),
            raw_line: None,
        }
    }
}

/// `RpcResponse.type` 的固定字面量。
///
/// 只有一个变体，却仍写成 `enum`：`Serialize`/`Deserialize` 需要一个只接受 `"response"`
/// 的类型来占住 `type` 键（TS 字面量 `"response"`），`#[serde(rename = "response")]` 也把反
/// 序列化限制在该字面量上。`derive(Default)` + `#[default]` 只提供
/// `RpcResponseType::default() == RpcResponseType::Response`；仓库内可见的构造点——例如
/// `rpc_mode.rs` 的 `error_response`、`rpc_client.rs` 的 `response_from_value`，以及本文件
/// `RpcResponse::success`/`RpcResponse::error`——都显式写
/// `RpcResponseType::Response`。不要把它泛化成多变体枚举——wire 上只有一种响应记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RpcResponseType {
    /// `"response"`。
    #[default]
    #[serde(rename = "response")]
    Response,
}

/// `RpcSessionState`：`get_state` 的 `data`。
///
/// TS: `rpc-types.ts#RpcSessionState`，字段顺序 = 声明序 = 构造字面量序；
/// `model` / `sessionFile` / `sessionName` 为 `undefined` 时键缺失。
///
/// 注意分工：服务端（`rpc_mode.rs` 的 `session_state_value`）手工构造 `serde_json::Map`
/// 以精确控制键序，并处理 `Deserialize` 无法表达的特例：`steeringMode` / `followUpMode`
/// 在 setter 被显式设为 `undefined` 时**省略键**，其余情况写会话 getter 的值。
/// 它也**不经过本结构体**；客户端（`rpc_client.rs` 的 `get_state`）才用 [`Deserialize`] 把
/// `data` 还原成 [`RpcSessionState`]。因此修改字段顺序时两处都要核对。
///
/// 失败模式：反序列化要求全部非 `Option` 字段都存在且类型正确，否则客户端的 `get_state`
/// 返回 `Invalid response for get_state: ...`（`rpc_client.rs` 的 `deserialize_data` 包装了
/// `serde_json` 的错误）。服务端给自己的响应不会触发该路径，但手写/伪造的响应会。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcSessionState {
    /// 当前模型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Model>,
    /// thinking level。
    ///
    /// 这里的 [`ThinkingLevel`] 是 `kiana_agent_core` 的重导出，实际指向
    /// `kiana_ai::types::ModelThinkingLevel`（含 `"off"`，序列化为小写），与
    /// `set_thinking_level` 的 `level` 同一类型；不要与不含 `off` 的
    /// `kiana_ai::types::ThinkingLevel` 混淆。
    pub thinking_level: ThinkingLevel,
    /// 是否正在流式输出。
    pub is_streaming: bool,
    /// 是否正在压缩。
    pub is_compacting: bool,
    /// steering 队列模式。
    pub steering_mode: QueueMode,
    /// follow-up 队列模式。
    pub follow_up_mode: QueueMode,
    /// 当前会话文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// 会话 id。
    pub session_id: String,
    /// 会话名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    /// 是否启用自动压缩。
    pub auto_compaction_enabled: bool,
    /// 消息数量。
    pub message_count: u64,
    /// 待处理消息数量。
    pub pending_message_count: u64,
}

/// `RpcExtensionUIRequest.method`：9 种 UI 请求。
///
/// RPC 客户端按 `setStatus`、`setWidget`、`setTitle`、`set_editor_text` 等方法名分发，
/// 因此序列化名称保留原有拼写。TS 源：`rpc-types.ts#RpcExtensionUIRequest`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RpcExtensionUIMethod {
    /// `"select"`。
    #[serde(rename = "select")]
    Select,
    /// `"confirm"`。
    #[serde(rename = "confirm")]
    Confirm,
    /// `"input"`。
    #[serde(rename = "input")]
    Input,
    /// `"editor"`。
    #[serde(rename = "editor")]
    Editor,
    /// `"notify"`。
    #[serde(rename = "notify")]
    Notify,
    /// `"setStatus"`。
    #[serde(rename = "setStatus")]
    SetStatus,
    /// `"setWidget"`。
    #[serde(rename = "setWidget")]
    SetWidget,
    /// `"setTitle"`。
    #[serde(rename = "setTitle")]
    SetTitle,
    /// `"set_editor_text"`。
    #[serde(rename = "set_editor_text")]
    SetEditorText,
}

impl RpcExtensionUIMethod {
    /// wire 上的 `method` 字面量。
    pub fn as_str(self) -> &'static str {
        match self {
            RpcExtensionUIMethod::Select => "select",
            RpcExtensionUIMethod::Confirm => "confirm",
            RpcExtensionUIMethod::Input => "input",
            RpcExtensionUIMethod::Editor => "editor",
            RpcExtensionUIMethod::Notify => "notify",
            RpcExtensionUIMethod::SetStatus => "setStatus",
            RpcExtensionUIMethod::SetWidget => "setWidget",
            RpcExtensionUIMethod::SetTitle => "setTitle",
            RpcExtensionUIMethod::SetEditorText => "set_editor_text",
        }
    }
}

impl std::fmt::Display for RpcExtensionUIMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// `notify` 的 `notifyType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RpcNotifyType {
    /// `"info"`。
    Info,
    /// `"warning"`。
    Warning,
    /// `"error"`。
    Error,
}

/// `setWidget` 的 `widgetPlacement`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RpcWidgetPlacement {
    /// `"aboveEditor"`。
    AboveEditor,
    /// `"belowEditor"`。
    BelowEditor,
}

/// `RpcExtensionUIRequest.type` 的固定字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RpcExtensionUIRequestType {
    /// `"extension_ui_request"`。
    #[default]
    #[serde(rename = "extension_ui_request")]
    Request,
}

/// `RpcExtensionUIRequest`：stdout 上的扩展 UI 请求。
///
/// TS: `rpc-types.ts#RpcExtensionUIRequest`（9 种 method 的联合）。Rust 侧用一个“字段超集 +
/// 固定顺序”的 struct：`type`、`id`、`method` 之后按 §2.5.5 的顺序排列，未用到的字段为
/// `None` 并被省略。这样每个 method 的输出键序都恰好是文档顺序：
///
/// - `select`：`title`、`options`、`timeout?`
/// - `confirm`：`title`、`message`、`timeout?`
/// - `input`：`title`、`placeholder?`、`timeout?`
/// - `editor`：`title`、`prefill?`
/// - `notify`：`message`、`notifyType?`
/// - `setStatus`：`statusKey`、`statusText`
/// - `setWidget`：`widgetKey`、`widgetLines`、`widgetPlacement?`
/// - `setTitle`：`title`
/// - `set_editor_text`：`text`
///
/// 约束与失败模式：结构体本身**不校验 method 与字段的搭配**。用 `new` 手工填字段时若填错
/// （例如 `Select` 却没填 `options`），序列化不会报错，只会产出一条客户端无法正确解析的
/// 请求；正常路径应使用下面的构造函数。服务端写这条记录走 `rpc_mode.rs` 的
/// `RpcUiContext::send` -> `write_record` -> [`crate::json_event::serialize_wire_line`]。
///
/// `timeout: Some(0)` 也会写出该键（TS 只用 truthy 判定是否设置定时器，但请求对象里仍带 0）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcExtensionUIRequest {
    /// 固定为 `"extension_ui_request"`。
    #[serde(rename = "type")]
    pub kind: RpcExtensionUIRequestType,
    /// 请求 id。
    pub id: String,
    /// 请求方法。
    pub method: RpcExtensionUIMethod,
    /// `select`/`confirm`/`input`/`editor`/`setTitle` 的标题。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `select` 的选项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    /// `confirm`/`notify` 的消息正文。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `input` 的占位文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// `select`/`confirm`/`input` 的超时毫秒数。
    ///
    /// 用 `f64` 对齐 TS 的 `number`（可以是小数）。整数值按 JS 数字规则写成无小数点形式
    /// （`extension_ui_request_key_order_per_method` 测试锁定 `"timeout":10000`）；这个格式
    /// 由 wire 层的 `kiana_json::js_num::format_js_number` 决定，不是 `serde_json` 的默认
    /// 数字格式，所以写出必须经 [`crate::json_event::serialize_wire_line`]。不要改成整数类型，
    /// 否则小数超时会被截断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
    /// `editor` 的预填文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    /// `notify` 的类别。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_type: Option<RpcNotifyType>,
    /// `setStatus` 的状态键。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_key: Option<String>,
    /// `setStatus` 的状态文本（`undefined` -> 键缺失）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    /// `setWidget` 的部件键。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_key: Option<String>,
    /// `setWidget` 的部件行（`undefined` -> 键缺失）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_lines: Option<Vec<String>>,
    /// `setWidget` 的位置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_placement: Option<RpcWidgetPlacement>,
    /// `setTitle` / `set_editor_text` 的文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl RpcExtensionUIRequest {
    /// 只有 `type`/`id`/`method` 的空请求；其余字段用公开字段赋值。
    pub fn new(id: impl Into<String>, method: RpcExtensionUIMethod) -> Self {
        Self {
            kind: RpcExtensionUIRequestType::Request,
            id: id.into(),
            method,
            title: None,
            options: None,
            message: None,
            placeholder: None,
            timeout: None,
            prefill: None,
            notify_type: None,
            status_key: None,
            status_text: None,
            widget_key: None,
            widget_lines: None,
            widget_placement: None,
            text: None,
        }
    }

    /// `select` 请求。
    pub fn select(
        id: impl Into<String>,
        title: impl Into<String>,
        options: Vec<String>,
        timeout: Option<f64>,
    ) -> Self {
        Self {
            title: Some(title.into()),
            options: Some(options),
            timeout,
            ..Self::new(id, RpcExtensionUIMethod::Select)
        }
    }

    /// `confirm` 请求。
    pub fn confirm(
        id: impl Into<String>,
        title: impl Into<String>,
        message: impl Into<String>,
        timeout: Option<f64>,
    ) -> Self {
        Self {
            title: Some(title.into()),
            message: Some(message.into()),
            timeout,
            ..Self::new(id, RpcExtensionUIMethod::Confirm)
        }
    }

    /// `input` 请求。
    pub fn input(
        id: impl Into<String>,
        title: impl Into<String>,
        placeholder: Option<String>,
        timeout: Option<f64>,
    ) -> Self {
        Self {
            title: Some(title.into()),
            placeholder,
            timeout,
            ..Self::new(id, RpcExtensionUIMethod::Input)
        }
    }

    /// `editor` 请求（无 timeout）。
    pub fn editor(
        id: impl Into<String>,
        title: impl Into<String>,
        prefill: Option<String>,
    ) -> Self {
        Self {
            title: Some(title.into()),
            prefill,
            ..Self::new(id, RpcExtensionUIMethod::Editor)
        }
    }

    /// `notify` 请求。
    pub fn notify(
        id: impl Into<String>,
        message: impl Into<String>,
        notify_type: Option<RpcNotifyType>,
    ) -> Self {
        Self {
            message: Some(message.into()),
            notify_type,
            ..Self::new(id, RpcExtensionUIMethod::Notify)
        }
    }

    /// `setStatus` 请求。
    pub fn set_status(
        id: impl Into<String>,
        status_key: impl Into<String>,
        status_text: Option<String>,
    ) -> Self {
        Self {
            status_key: Some(status_key.into()),
            status_text,
            ..Self::new(id, RpcExtensionUIMethod::SetStatus)
        }
    }

    /// `setWidget` 请求。
    pub fn set_widget(
        id: impl Into<String>,
        widget_key: impl Into<String>,
        widget_lines: Option<Vec<String>>,
        widget_placement: Option<RpcWidgetPlacement>,
    ) -> Self {
        Self {
            widget_key: Some(widget_key.into()),
            widget_lines,
            widget_placement,
            ..Self::new(id, RpcExtensionUIMethod::SetWidget)
        }
    }

    /// `setTitle` 请求。
    pub fn set_title(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            title: Some(title.into()),
            ..Self::new(id, RpcExtensionUIMethod::SetTitle)
        }
    }

    /// `set_editor_text` 请求。
    pub fn set_editor_text(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::new(id, RpcExtensionUIMethod::SetEditorText)
        }
    }
}

/// 反序列化“键存在”的 JSON 值：显式 `null` -> `Some(Value::Null)`，键缺失 -> `None`。
///
/// 标准 `Option<Value>` 会把 `null` 也变成 `None`，但 TS 的 `"value" in response` /
/// `"cancelled" in response` 只判断键是否存在（spec §2.5.6 的 `parseResponse`）。
/// 与 `#[serde(default, skip_serializing_if = ...)]` 组合后，这个区别在序列化与反序列化
/// 两个方向上都得以保留（`response_deserialization_preserves_explicit_null_presence` 测试
/// 锁定往返行为）。注意：这也意味着 `"id": "x"` 之外任何 JSON 值（数字、对象）都会被接受，
/// 与 TS 的“不校验类型”一致。
fn deserialize_present_json<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// `RpcExtensionUIResponse.type` 的固定字面量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RpcExtensionUIResponseType {
    /// `"extension_ui_response"`。
    #[default]
    #[serde(rename = "extension_ui_response")]
    Response,
}

/// `RpcExtensionUIResponse`：stdin 上回给服务端的 UI 响应。
///
/// TS: `rpc-types.ts#RpcExtensionUIResponse`（3 种）。服务端把整个对象原样 `resolve`，
/// 由 `parseResponse` 按 `in` 判定字段是否存在；因此三个载荷字段都用 `Option<Value>` +
/// “存在性”反序列化。
///
/// 注意：服务端（`rpc_mode.rs` 的 `handle_input_line`）实际按 `type`/`id` 把**原始
/// [`Value`]** 原样 resolve 给 pending 的 oneshot 通道，不经过本类型的 `Deserialize`；
/// 本类型（与 `RpcCommand` 一样）服务于公开契约、客户端侧与测试，序列化路径上的键由
/// `skip_serializing_if` 省略规则决定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcExtensionUIResponse {
    /// 固定为 `"extension_ui_response"`。
    #[serde(rename = "type")]
    pub kind: RpcExtensionUIResponseType,
    /// 对应请求的 id。
    pub id: String,
    /// `select`/`input`/`editor` 的返回值。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub value: Option<Value>,
    /// `confirm` 的返回值。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub confirmed: Option<Value>,
    /// 是否取消。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub cancelled: Option<Value>,
}

impl RpcExtensionUIResponse {
    /// 构造一条响应；三个载荷字段为 `None` 时不写键。
    ///
    /// 两个参数层次不要混淆：`None` -> 键缺失（TS 的 `undefined`），`Some(Value::Null)` ->
    /// 写出 `null`。`parseResponse`（spec §2.5.6）对二者的处理并不一致：
    /// `"value" in r ? r.value : undefined` 会把显式 `null` 原样返回、键缺失才得到
    /// `undefined`；而 `"cancelled" in r && r.cancelled` 只看真值，`null` 与缺键同为假。
    /// 构造时请按 TS 侧实际要表达的值选择。
    pub fn new(
        id: impl Into<String>,
        value: Option<Value>,
        confirmed: Option<Value>,
        cancelled: Option<Value>,
    ) -> Self {
        Self {
            kind: RpcExtensionUIResponseType::Response,
            id: id.into(),
            value,
            confirmed,
            cancelled,
        }
    }
}

#[cfg(test)]
mod tests;
