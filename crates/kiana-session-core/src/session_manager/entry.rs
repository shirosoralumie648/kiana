//! Decodes tagged session entries and preserves unknown records for round trips.

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonObject, JsonValue};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::js::js_version_number;
use super::{
    BranchSummaryEntry, CompactionEntry, ContextEditEntry, CustomEntry, CustomMessageEntry,
    LabelEntry, ModelChangeEntry, SessionHeader, SessionInfoEntry, SessionMessageEntry,
    ThinkingLevelChangeEntry, UsageEntry, json_object_from_value, json_stringify_js, to_serde_map,
};

/// 会话条目联合。
///
/// 已知类型用带固定字段顺序的结构体（序列化字节与 TS 对象字面量一致）；未知类型保留
/// 原始 JSON 对象，保证 `_rewriteFile` / fork / copy 能原样回写。
///
/// TS: `session-manager.ts#SessionEntry`
///
/// 变体大小差异来自 TS 条目形状本身（`CompactionEntry` 字段最多）；装箱会改变所有下游
/// match，因此保留直接嵌套并关闭该 lint。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEntry {
    /// `type: "message"`。
    Message(SessionMessageEntry),
    /// `type: "thinking_level_change"`。
    ThinkingLevelChange(ThinkingLevelChangeEntry),
    /// `type: "model_change"`。
    ModelChange(ModelChangeEntry),
    /// `type: "usage"`。
    Usage(UsageEntry),
    /// `type: "compaction"`。
    Compaction(CompactionEntry),
    /// `type: "branch_summary"`。
    BranchSummary(BranchSummaryEntry),
    /// `type: "custom"`。
    Custom(CustomEntry),
    /// `type: "custom_message"`。
    CustomMessage(CustomMessageEntry),
    /// `type: "context_edit"`。
    ContextEdit(ContextEditEntry),
    /// `type: "label"`。
    Label(LabelEntry),
    /// `type: "session_info"`。
    SessionInfo(SessionInfoEntry),
    /// 未知 / 无法解析的条目（保留原始对象）。
    Unknown(JsonObject),
}

impl Serialize for SessionEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            SessionEntry::Message(entry) => entry.serialize(serializer),
            SessionEntry::ThinkingLevelChange(entry) => entry.serialize(serializer),
            SessionEntry::ModelChange(entry) => entry.serialize(serializer),
            SessionEntry::Usage(entry) => entry.serialize(serializer),
            SessionEntry::Compaction(entry) => entry.serialize(serializer),
            SessionEntry::BranchSummary(entry) => entry.serialize(serializer),
            SessionEntry::Custom(entry) => entry.serialize(serializer),
            SessionEntry::CustomMessage(entry) => entry.serialize(serializer),
            SessionEntry::ContextEdit(entry) => entry.serialize(serializer),
            SessionEntry::Label(entry) => entry.serialize(serializer),
            SessionEntry::SessionInfo(entry) => entry.serialize(serializer),
            SessionEntry::Unknown(object) => object.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SessionEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = JsonValue::deserialize(deserializer)?;
        let Some(object) = json_object_from_value(value) else {
            return Err(serde::de::Error::custom("session entry must be an object"));
        };
        Ok(parse_entry_object(object))
    }
}

/// 按 `type` 分派解析条目；无法解析的已知识别值退化为 [`SessionEntry::Unknown`]。
fn parse_entry_object(object: JsonObject) -> SessionEntry {
    let kind = object
        .get("type")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_string();
    let parsed = match kind.as_str() {
        "message" => from_object::<SessionMessageEntry>(&object).map(|mut entry| {
            // 保留原始消息对象；投影时若它带有 typed 视图之外的键，按 TS 原样回放。
            entry.raw_message = object
                .get("message")
                .and_then(|value| json_object_from_value(value.clone()));
            SessionEntry::Message(entry)
        }),
        "thinking_level_change" => {
            from_object::<ThinkingLevelChangeEntry>(&object).map(SessionEntry::ThinkingLevelChange)
        }
        "model_change" => from_object::<ModelChangeEntry>(&object).map(SessionEntry::ModelChange),
        "usage" => from_object::<UsageEntry>(&object).map(|mut entry| {
            entry.raw_entry = Some(object.clone());
            SessionEntry::Usage(entry)
        }),
        "compaction" => from_object::<CompactionEntry>(&object).map(|mut entry| {
            entry.raw_entry = Some(object.clone());
            SessionEntry::Compaction(entry)
        }),
        "branch_summary" => from_object::<BranchSummaryEntry>(&object).map(|mut entry| {
            entry.raw_entry = Some(object.clone());
            SessionEntry::BranchSummary(entry)
        }),
        "custom" => from_object::<CustomEntry>(&object).map(SessionEntry::Custom),
        "custom_message" => from_object::<CustomMessageEntry>(&object).map(|mut entry| {
            entry.raw_entry = Some(object.clone());
            SessionEntry::CustomMessage(entry)
        }),
        "context_edit" => from_object::<ContextEditEntry>(&object).map(|mut entry| {
            entry.raw_entry = Some(object.clone());
            SessionEntry::ContextEdit(entry)
        }),
        "label" => from_object::<LabelEntry>(&object).map(SessionEntry::Label),
        "session_info" => from_object::<SessionInfoEntry>(&object).map(SessionEntry::SessionInfo),
        _ => None,
    };
    parsed.unwrap_or(SessionEntry::Unknown(object))
}

/// 从保留插入序的对象反序列化。
pub(super) fn from_object<T: DeserializeOwned>(object: &JsonObject) -> Option<T> {
    serde_json::from_value(JsonValue::Object(to_serde_map(object))).ok()
}

impl SessionEntry {
    /// 条目 `type`。
    /// TS: session-manager.ts#SessionEntry.type
    pub fn kind(&self) -> &str {
        match self {
            SessionEntry::Message(_) => "message",
            SessionEntry::ThinkingLevelChange(_) => "thinking_level_change",
            SessionEntry::ModelChange(_) => "model_change",
            SessionEntry::Usage(_) => "usage",
            SessionEntry::Compaction(_) => "compaction",
            SessionEntry::BranchSummary(_) => "branch_summary",
            SessionEntry::Custom(_) => "custom",
            SessionEntry::CustomMessage(_) => "custom_message",
            SessionEntry::ContextEdit(_) => "context_edit",
            SessionEntry::Label(_) => "label",
            SessionEntry::SessionInfo(_) => "session_info",
            SessionEntry::Unknown(object) => object
                .get("type")
                .and_then(JsonValue::as_str)
                .unwrap_or_default(),
        }
    }

    /// 条目 `id`。
    /// TS: session-manager.ts#SessionEntry.id
    pub fn id(&self) -> &str {
        match self {
            SessionEntry::Message(entry) => &entry.id,
            SessionEntry::ThinkingLevelChange(entry) => &entry.id,
            SessionEntry::ModelChange(entry) => &entry.id,
            SessionEntry::Usage(entry) => &entry.id,
            SessionEntry::Compaction(entry) => &entry.id,
            SessionEntry::BranchSummary(entry) => &entry.id,
            SessionEntry::Custom(entry) => &entry.id,
            SessionEntry::CustomMessage(entry) => &entry.id,
            SessionEntry::ContextEdit(entry) => &entry.id,
            SessionEntry::Label(entry) => &entry.id,
            SessionEntry::SessionInfo(entry) => &entry.id,
            SessionEntry::Unknown(object) => object
                .get("id")
                .and_then(JsonValue::as_str)
                .unwrap_or_default(),
        }
    }

    /// 条目 `parentId`（`null`/缺失为 `None`）。
    /// TS: session-manager.ts#SessionEntry.parentId
    pub fn parent_id(&self) -> Option<&str> {
        match self {
            SessionEntry::Message(entry) => entry.parent_id.as_deref(),
            SessionEntry::ThinkingLevelChange(entry) => entry.parent_id.as_deref(),
            SessionEntry::ModelChange(entry) => entry.parent_id.as_deref(),
            SessionEntry::Usage(entry) => entry.parent_id.as_deref(),
            SessionEntry::Compaction(entry) => entry.parent_id.as_deref(),
            SessionEntry::BranchSummary(entry) => entry.parent_id.as_deref(),
            SessionEntry::Custom(entry) => entry.parent_id.as_deref(),
            SessionEntry::CustomMessage(entry) => entry.parent_id.as_deref(),
            SessionEntry::ContextEdit(entry) => entry.parent_id.as_deref(),
            SessionEntry::Label(entry) => entry.parent_id.as_deref(),
            SessionEntry::SessionInfo(entry) => entry.parent_id.as_deref(),
            SessionEntry::Unknown(object) => object.get("parentId").and_then(JsonValue::as_str),
        }
    }

    /// 条目 `timestamp`（ISO 字符串）。
    /// TS: session-manager.ts#SessionEntry.timestamp
    pub fn timestamp(&self) -> Option<&str> {
        match self {
            SessionEntry::Message(entry) => Some(&entry.timestamp),
            SessionEntry::ThinkingLevelChange(entry) => Some(&entry.timestamp),
            SessionEntry::ModelChange(entry) => Some(&entry.timestamp),
            SessionEntry::Usage(entry) => Some(&entry.timestamp),
            SessionEntry::Compaction(entry) => Some(&entry.timestamp),
            SessionEntry::BranchSummary(entry) => Some(&entry.timestamp),
            SessionEntry::Custom(entry) => Some(&entry.timestamp),
            SessionEntry::CustomMessage(entry) => Some(&entry.timestamp),
            SessionEntry::ContextEdit(entry) => Some(&entry.timestamp),
            SessionEntry::Label(entry) => Some(&entry.timestamp),
            SessionEntry::SessionInfo(entry) => Some(&entry.timestamp),
            SessionEntry::Unknown(object) => object.get("timestamp").and_then(JsonValue::as_str),
        }
    }

    /// `message` 条目里的消息。
    /// TS: session-manager.ts#SessionEntry.message
    pub fn message(&self) -> Option<&AgentMessage> {
        match self {
            SessionEntry::Message(entry) => Some(&entry.message),
            _ => None,
        }
    }

    /// 修改条目 id（迁移用）。
    fn set_id(&mut self, id: String) {
        match self {
            SessionEntry::Message(entry) => entry.id = id,
            SessionEntry::ThinkingLevelChange(entry) => entry.id = id,
            SessionEntry::ModelChange(entry) => entry.id = id,
            SessionEntry::Usage(entry) => entry.id = id,
            SessionEntry::Compaction(entry) => entry.id = id,
            SessionEntry::BranchSummary(entry) => entry.id = id,
            SessionEntry::Custom(entry) => entry.id = id,
            SessionEntry::CustomMessage(entry) => entry.id = id,
            SessionEntry::ContextEdit(entry) => entry.id = id,
            SessionEntry::Label(entry) => entry.id = id,
            SessionEntry::SessionInfo(entry) => entry.id = id,
            SessionEntry::Unknown(object) => {
                object.insert("id".to_string(), JsonValue::String(id));
            }
        }
    }

    /// 修改条目 parentId（迁移用）。
    pub(super) fn set_parent_id(&mut self, parent_id: Option<String>) {
        match self {
            SessionEntry::Message(entry) => entry.parent_id = parent_id,
            SessionEntry::ThinkingLevelChange(entry) => entry.parent_id = parent_id,
            SessionEntry::ModelChange(entry) => entry.parent_id = parent_id,
            SessionEntry::Usage(entry) => entry.parent_id = parent_id,
            SessionEntry::Compaction(entry) => entry.parent_id = parent_id,
            SessionEntry::BranchSummary(entry) => entry.parent_id = parent_id,
            SessionEntry::Custom(entry) => entry.parent_id = parent_id,
            SessionEntry::CustomMessage(entry) => entry.parent_id = parent_id,
            SessionEntry::ContextEdit(entry) => entry.parent_id = parent_id,
            SessionEntry::Label(entry) => entry.parent_id = parent_id,
            SessionEntry::SessionInfo(entry) => entry.parent_id = parent_id,
            SessionEntry::Unknown(object) => {
                let value = match parent_id {
                    Some(id) => JsonValue::String(id),
                    None => JsonValue::Null,
                };
                object.insert("parentId".to_string(), value);
            }
        }
    }

    /// 迁移 v1→v2 时转换 `firstKeptEntryIndex`。
    fn convert_first_kept_entry_index(&mut self, target_id: Option<String>) {
        if let SessionEntry::Compaction(entry) = self
            && entry.first_kept_entry_index.is_some()
        {
            if let Some(target_id) = target_id {
                entry.first_kept_entry_id = target_id.clone();
                // 保留的原始对象同样要更新：投影按 TS 读原始 `firstKeptEntryId`。
                if let Some(raw) = &mut entry.raw_entry {
                    raw.insert("firstKeptEntryId".to_string(), JsonValue::String(target_id));
                }
            }
            entry.first_kept_entry_index = None;
            if let Some(raw) = &mut entry.raw_entry {
                raw.shift_remove("firstKeptEntryIndex");
            }
        }
    }
}

/// 会话文件条目：header 或普通条目。
///
/// TS: `session-manager.ts#FileEntry`
///
/// 大小差异来自 `SessionEntry` 的 TS 形状；装箱会让所有 `matches!`/`if let` 下游解构多一层，
/// 因此保留直接嵌套并关闭该 lint。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum FileEntry {
    /// 第一行会话头。
    Header(SessionHeader),
    /// 普通条目。
    Entry(SessionEntry),
    /// `JSON.parse` 得到的非对象真值（数组/非空字符串/非零数字/`true`）。
    ///
    /// （[`parse_session_entries`](super::parse_session_entries) 不丢弃假值，因此它也可能产出 `Raw(null)` / `Raw(false)`
    /// 等；文件加载路径会先过滤假值。）
    ///
    /// TS 不校验行内容，`loadEntriesFromFile` 把解析结果直接放进数组，因此首个条目不是
    /// 对象时整个文件都不是 kiana 会话；这些值在重写/导出时也原样回放。
    ///
    /// 注意：`SessionManager` 的 `byId` / `getEntries()` 仍只处理对象条目（TS 会把非对象值
    /// 以 `id: undefined` 放进 `byId`）；公开的 [`SessionEntry`] 类型无法表示 `undefined` id。
    Raw(JsonValue),
}

impl Serialize for FileEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            FileEntry::Header(header) => header.serialize(serializer),
            FileEntry::Entry(entry) => entry.serialize(serializer),
            FileEntry::Raw(value) => value.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for FileEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = JsonValue::deserialize(deserializer)?;
        Ok(file_entry_from_value(value))
    }
}

impl FileEntry {
    /// 条目 `type`。
    /// TS: session-manager.ts#FileEntry.type
    pub fn kind(&self) -> &str {
        match self {
            FileEntry::Header(_) => "session",
            FileEntry::Entry(entry) => entry.kind(),
            // 非对象值没有 `type` 属性（`entry.type === undefined`）。
            FileEntry::Raw(_) => "",
        }
    }

    /// 条目 id（header 为会话 id）。
    /// TS: session-manager.ts#FileEntry.id
    pub fn id(&self) -> &str {
        match self {
            FileEntry::Header(header) => &header.id,
            FileEntry::Entry(entry) => entry.id(),
            FileEntry::Raw(_) => "",
        }
    }

    /// 是否是会话头。
    /// TS: session-manager.ts#FileEntry.asHeader
    pub fn as_header(&self) -> Option<&SessionHeader> {
        match self {
            FileEntry::Header(header) => Some(header),
            FileEntry::Entry(_) | FileEntry::Raw(_) => None,
        }
    }

    /// 是否是普通条目。
    /// TS: session-manager.ts#FileEntry.asEntry
    pub fn as_entry(&self) -> Option<&SessionEntry> {
        match self {
            FileEntry::Entry(entry) => Some(entry),
            FileEntry::Header(_) | FileEntry::Raw(_) => None,
        }
    }

    /// header（或无法解析成 typed 视图、但 `type` 仍是 `"session"` 的条目）上的
    /// `version`；其它条目返回 `None`。迁移用。
    pub(super) fn version(&self) -> Option<f64> {
        match self {
            FileEntry::Header(header) => header.version,
            FileEntry::Entry(entry) => match entry {
                SessionEntry::Unknown(object) if entry.kind() == "session" => {
                    js_version_number(object.get("version"))
                }
                _ => None,
            },
            FileEntry::Raw(_) => None,
        }
    }

    pub(super) fn set_version(&mut self, version: f64) {
        match self {
            FileEntry::Header(header) => header.version = Some(version),
            FileEntry::Entry(entry) => {
                let SessionEntry::Unknown(object) = entry else {
                    return;
                };
                object.insert(
                    "version".to_string(),
                    serde_json::Number::from_f64(version)
                        .map(JsonValue::Number)
                        .unwrap_or(JsonValue::Null),
                );
            }
            // 对数组/字符串/数字赋值自定义属性不会出现在 JSON.stringify 里。
            FileEntry::Raw(_) => {}
        }
    }

    /// 设置条目 id（迁移用；header 不受影响）。
    pub(super) fn set_id(&mut self, id: String) {
        if let FileEntry::Entry(entry) = self {
            entry.set_id(id);
        }
    }

    /// 设置条目 parentId（迁移用；header 不受影响）。
    pub(super) fn set_parent_id(&mut self, parent_id: Option<String>) {
        if let FileEntry::Entry(entry) = self {
            entry.set_parent_id(parent_id);
        }
    }

    /// 转换 v1 的 `firstKeptEntryIndex`（迁移用）。
    pub(super) fn convert_first_kept_entry_index(&mut self, target_id: Option<String>) {
        if let FileEntry::Entry(entry) = self {
            entry.convert_first_kept_entry_index(target_id);
        }
    }
}

/// 条目序列化：`JSON.stringify(entry)`。
///
/// 内部先 `serde_json::to_value` 再做 JS 语义的 stringify：数字格式、`Option::None`
/// 省略键、键序都按 JS 处理；序列化本身失败时退化为字符串 `"null"`。测试 fixture 与
/// `fork_from` 写 header 都用它构造期望字节。
/// TS: session-manager.ts#FileEntry.entryJsonString
pub fn entry_json_string<T: Serialize>(value: &T) -> String {
    json_stringify_js(value)
}

/// 解析值 → [`FileEntry`]：对象走 header/条目分派，其它值保留为 [`FileEntry::Raw`]。
pub(super) fn file_entry_from_value(value: JsonValue) -> FileEntry {
    match value {
        JsonValue::Object(map) => {
            let object = kiana_ai::utils::json_parse::json_object_from_map(map);
            file_entry_from_object(object)
        }
        other => FileEntry::Raw(other),
    }
}

pub(super) fn file_entry_from_object(object: JsonObject) -> FileEntry {
    if object.get("type").and_then(JsonValue::as_str) == Some("session")
        && let Some(header) = from_object::<SessionHeader>(&object)
    {
        return FileEntry::Header(header);
    }
    FileEntry::Entry(parse_entry_object(object))
}

/// 把 `AgentMessage::Custom` 的 `role` 改为 `"custom"`（键位置保持不变）。
pub(super) fn normalize_role_to_custom(message: &mut AgentMessage) {
    if let AgentMessage::Custom(object) = message {
        object.insert("role".to_string(), JsonValue::String("custom".to_string()));
    }
}
