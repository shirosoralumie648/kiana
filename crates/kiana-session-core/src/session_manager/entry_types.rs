//! Typed records stored in a session JSONL file, including its versioned header.

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonObject, JsonValue, SystemMessage, Usage};
use serde::{Deserialize, Serialize};

use super::js::{
    deserialize_lenient_bool_option, deserialize_lenient_js_number, deserialize_lenient_js_string,
    deserialize_lenient_number_option, deserialize_lenient_option,
    deserialize_lenient_option_string, deserialize_lenient_version, deserialize_present_json,
};

// ---------------------------------------------------------------------------
// 条目类型
// ---------------------------------------------------------------------------

macro_rules! entry_type_marker {
    ($name:ident, $lit:literal) => {
        /// 条目 `type` 字面量判别式。
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
        /// TS: session-manager.ts#SessionEntry.type
        pub enum $name {
            /// 固定字面量。
            #[default]
            #[serde(rename = $lit)]
            Marker,
        }
    };
}

entry_type_marker!(SessionTypeMarker, "session");
entry_type_marker!(SessionMessageType, "message");
entry_type_marker!(ThinkingLevelChangeType, "thinking_level_change");
entry_type_marker!(ModelChangeType, "model_change");
entry_type_marker!(UsageEntryType, "usage");
entry_type_marker!(CompactionType, "compaction");
entry_type_marker!(BranchSummaryType, "branch_summary");
entry_type_marker!(CustomEntryType, "custom");
entry_type_marker!(CustomMessageType, "custom_message");
entry_type_marker!(ContextEditType, "context_edit");
entry_type_marker!(LabelType, "label");
entry_type_marker!(SessionInfoType, "session_info");

/// 会话文件头（第一行）。
///
/// 键序 `type, version?, id, timestamp, cwd, parentSession?`。
///
/// 有效性判定只要求 `type == "session"` 且 `id` 能反序列化为字符串；`version` 与其它
/// 可选字段都是宽松解析：`version` 缺失或为 JSON `null` 时是 `None`，其余值按 JS
/// `Number()` 转成 `f64`，字符串/数组/对象等无法转换的值成为 `NaN`（`NaN` 与任何版本
/// 比较都为 false，因此不会执行迁移步骤；但 `migrate_to_current_version` 仍返回“有迁移、
/// 需写回”）。`timestamp`/`cwd`/`parentSession` 等非字符串值才降级为 `None`。因此旧文件/
/// 手工编辑的文件仍能识别为会话。`type` 或 `id` 不合法时整个文件不会被视为会话文件。
///
/// TS: `session-manager.ts#SessionHeader`
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHeader {
    /// 恒为 `"session"`。
    #[serde(rename = "type")]
    pub kind: SessionTypeMarker,
    /// v1 会话没有该字段。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_version"
    )]
    pub version: Option<f64>,
    /// 会话 id（UUIDv7 或自定义 id）。
    pub id: String,
    /// ISO 8601 时间戳。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_option_string"
    )]
    pub timestamp: Option<String>,
    /// 会话启动时的 cwd。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_option_string"
    )]
    pub cwd: Option<String>,
    /// fork 来源会话文件。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_option_string"
    )]
    pub parent_session: Option<String>,
}

/// `NewSessionOptions`。
///
/// TS: `session-manager.ts#NewSessionOptions`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewSessionOptions {
    /// 指定会话 id（必须通过 [`assert_valid_session_id`](super::assert_valid_session_id)）。
    pub id: Option<String>,
    /// 父会话文件路径。
    pub parent_session: Option<String>,
}

impl SessionHeader {
    /// header 的 `id`。
    /// TS: session-manager.ts#idString
    pub fn id_string(&self) -> &str {
        &self.id
    }

    /// `getSessionHeaderCwd`：`typeof cwd === "string" ? cwd : undefined`。
    /// TS: session-manager.ts#getSessionHeaderCwd
    pub fn cwd_string(&self) -> Option<&str> {
        self.cwd.as_deref()
    }
}

/// `message` 条目。
///
/// TS: `session-manager.ts#SessionMessageEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessageEntry {
    /// 恒为 `"message"`。
    #[serde(rename = "type")]
    pub kind: SessionMessageType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id（root 为 `null`）。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 消息本体。
    pub message: AgentMessage,
    /// `JSON.parse` 得到的原始消息对象（仅从文件加载时保留）。
    ///
    /// TS 的 `sessionEntryToContextMessages` 原样返回消息对象；当原始对象带有 typed
    /// [`AgentMessage`] 之外的额外键时，投影会回放这个原始对象（见
    /// [`session_entry_to_context_messages`](super::session_entry_to_context_messages)）。通过 append API 新建的条目没有原始对象。
    #[serde(skip)]
    pub raw_message: Option<JsonObject>,
}

/// `thinking_level_change` 条目。
///
/// `thinkingLevel` 在 TS 里是未校验的任意值；Rust 的 `String` 字段用 JS `String(value)`
/// 承载非字符串值（数字 `5` → `"5"`）。
///
/// TS: `session-manager.ts#ThinkingLevelChangeEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingLevelChangeEntry {
    /// 恒为 `"thinking_level_change"`。
    #[serde(rename = "type")]
    pub kind: ThinkingLevelChangeType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// thinking level。
    #[serde(default, deserialize_with = "deserialize_lenient_js_string")]
    pub thinking_level: String,
}

/// `model_change` 条目。
///
/// `provider`/`modelId` 在 TS 里是未校验的任意值；Rust 的 `String` 字段用 JS
/// `String(value)` 承载非字符串值。
///
/// TS: `session-manager.ts#ModelChangeEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChangeEntry {
    /// 恒为 `"model_change"`。
    #[serde(rename = "type")]
    pub kind: ModelChangeType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// provider id。
    #[serde(default, deserialize_with = "deserialize_lenient_js_string")]
    pub provider: String,
    /// model id。
    #[serde(default, deserialize_with = "deserialize_lenient_js_string")]
    pub model_id: String,
}

/// `usage` 条目（模型归属的用量，不进入 LLM 上下文）。
///
/// TS: `session-manager.ts#UsageEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageEntry {
    /// 恒为 `"usage"`。
    #[serde(rename = "type")]
    pub kind: UsageEntryType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 用量类别（如 `"cache_warm"`）。
    #[serde(default, rename = "kind")]
    pub kind_name: String,
    /// provider id。
    #[serde(default)]
    pub provider: String,
    /// model id。
    #[serde(default)]
    pub model: String,
    /// 用量。
    #[serde(default)]
    pub usage: Usage,
    /// 人类可读的限定说明（空串不写键）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// `JSON.parse` 得到的原始条目对象（仅从文件加载时保留）。
    ///
    /// TS 直接读取原始 `provider` / `model` / `usage`：缺省字段在模板插值里是
    /// `"undefined"`（Rust 的 typed `String` 默认值会变成空串），因此按模型分组的
    /// key 必须从原始对象读取。
    #[serde(skip)]
    pub raw_entry: Option<JsonObject>,
}

/// `compaction` 条目。
///
/// 键序 `type,id,parentId,timestamp,summary,firstKeptEntryId,tokensBefore,details?,
/// usage?,fromHook?,systemMessage?`（v1 遗留的 `firstKeptEntryIndex` 在迁移时删除）。
///
/// TS: `session-manager.ts#CompactionEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionEntry {
    /// 恒为 `"compaction"`。
    #[serde(rename = "type")]
    pub kind: CompactionType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 摘要文本。
    ///
    /// TS 不校验字段类型；投影读取原始对象（[`CompactionEntry::raw_entry`]），这里用
    /// JS `String(value)` 承载，保证畸形条目仍能识别为 `compaction`。
    #[serde(default, deserialize_with = "deserialize_lenient_js_string")]
    pub summary: String,
    /// 保留区起点（retain-none 时为自身 id）。
    #[serde(default, deserialize_with = "deserialize_lenient_js_string")]
    pub first_kept_entry_id: String,
    /// 压缩前 token 数。
    #[serde(default, deserialize_with = "deserialize_lenient_js_number")]
    pub tokens_before: f64,
    /// 扩展私有数据。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub details: Option<JsonValue>,
    /// 生成摘要的 LLM 调用用量。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_option"
    )]
    pub usage: Option<Usage>,
    /// 是否由扩展生成。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_bool_option"
    )]
    pub from_hook: Option<bool>,
    /// 压缩边界处的完整 system 消息（timestamp 被替换为条目时间）。
    ///
    /// 字段类型不合法时按 `undefined`（TS 的投影仍会原样返回原始对象，见
    /// [`session_entry_to_context_messages`](super::session_entry_to_context_messages)）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_option"
    )]
    pub system_message: Option<SystemMessage>,
    /// v1 遗留字段：`firstKeptEntryIndex`（迁移时转换为 id 并删除）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "firstKeptEntryIndex",
        deserialize_with = "deserialize_lenient_number_option"
    )]
    pub first_kept_entry_index: Option<f64>,
    /// `JSON.parse` 得到的原始条目对象（仅从文件加载时保留）。
    ///
    /// TS 的 `sessionEntryToContextMessages` 直接读取原始字段：`summary` / `tokensBefore`
    /// 缺省时生成的 `compactionSummary` 消息省略对应键（而不是空串 / 0）。
    #[serde(skip)]
    pub raw_entry: Option<JsonObject>,
}

/// `branch_summary` 条目。
///
/// TS: `session-manager.ts#BranchSummaryEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchSummaryEntry {
    /// 恒为 `"branch_summary"`。
    #[serde(rename = "type")]
    pub kind: BranchSummaryType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 被放弃分支的 leaf id（或字面量 `"root"`）。
    #[serde(default)]
    pub from_id: String,
    /// 摘要文本。
    #[serde(default)]
    pub summary: String,
    /// 扩展私有数据（不进入 LLM）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub details: Option<JsonValue>,
    /// 生成摘要的 LLM 用量。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// 是否由扩展生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_hook: Option<bool>,
    /// `JSON.parse` 得到的原始条目对象（仅从文件加载时保留）。
    ///
    /// TS 的 `sessionEntryToContextMessages` 直接读取原始 `summary` / `fromId` / `timestamp`。
    #[serde(skip)]
    pub raw_entry: Option<JsonObject>,
}

/// 扩展私有 `custom` 条目（不进入 LLM 上下文）。
///
/// 键序 `type,customType,data?,id,parentId,timestamp`（**不是** base 前置；与
/// `appendCustomEntry` 的对象字面量一致）。
///
/// TS: `session-manager.ts#CustomEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEntry {
    /// 恒为 `"custom"`。
    #[serde(rename = "type")]
    pub kind: CustomEntryType,
    /// 扩展标识。
    #[serde(default)]
    pub custom_type: String,
    /// 扩展数据。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub data: Option<JsonValue>,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
}

/// 参与 LLM 上下文的自定义消息条目。
///
/// 键序 `type,customType,content,display,details,id,parentId,timestamp`（**不是** base 前置）。
///
/// TS: `session-manager.ts#CustomMessageEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomMessageEntry {
    /// 恒为 `"custom_message"`。
    #[serde(rename = "type")]
    pub kind: CustomMessageType,
    /// 扩展标识。
    #[serde(default)]
    pub custom_type: String,
    /// 字符串或内容块数组（宽松保存任意 JSON；`null` 在投影时归一化为 `[]`）。
    #[serde(default)]
    pub content: JsonValue,
    /// TUI 是否显示。
    #[serde(default)]
    pub display: bool,
    /// 扩展私有元数据。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub details: Option<JsonValue>,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// `JSON.parse` 得到的原始条目对象（仅从文件加载时保留）。
    ///
    /// TS 的 `sessionEntryToContextMessages` 用 `entry.customType` / `entry.content ?? []` /
    /// `entry.display` / `entry.details` / `entry.timestamp` 重新构造消息：未校验的类型原样
    /// 保留，缺省字段在 `JSON.stringify` 时被省略。typed 视图无法表达这些（`String`/`bool`
    /// 默认值会物化空串与 `false`），因此从文件加载时回放原始字段。
    #[serde(skip)]
    pub raw_entry: Option<JsonObject>,
}

/// `context_edit` 的替换内容：`{ content }`。
///
/// TS: `session-manager.ts#ContextEditEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextEditReplacement {
    /// 替换后的内容（字符串或内容块数组）。
    #[serde(default)]
    pub content: JsonValue,
}

/// 追加式的上下文编辑条目（只影响模型投影）。
///
/// TS: `session-manager.ts#ContextEditEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextEditEntry {
    /// 恒为 `"context_edit"`。
    #[serde(rename = "type")]
    pub kind: ContextEditType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 被编辑的条目 id。
    #[serde(default)]
    pub target_id: String,
    /// `null` 表示从模型上下文省略目标。
    #[serde(default)]
    pub replacement: Option<ContextEditReplacement>,
    /// 原始 JSON 条目（仅从文件加载时保留）。
    ///
    /// TS 不校验字段类型；`entry.replacement === null` 与「缺少 `replacement` 键」
    /// （`undefined`）语义不同。typed 视图里两者都是 `None`，所以回放原始字段。
    #[serde(skip)]
    pub raw_entry: Option<JsonObject>,
}

/// 用户书签 / 标记。
///
/// TS: `session-manager.ts#LabelEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelEntry {
    /// 恒为 `"label"`。
    #[serde(rename = "type")]
    pub kind: LabelType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 目标条目 id。
    #[serde(default)]
    pub target_id: String,
    /// 标签值（`None` 时省略键；空串会写 `"label": ""`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// 会话元数据条目（如显示名）。
///
/// TS: `session-manager.ts#SessionInfoEntry`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfoEntry {
    /// 恒为 `"session_info"`。
    #[serde(rename = "type")]
    pub kind: SessionInfoType,
    /// 条目 id。
    #[serde(default)]
    pub id: String,
    /// 父条目 id。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// ISO 8601 时间戳。
    #[serde(default)]
    pub timestamp: String,
    /// 显示名（空串显式清除标题）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
