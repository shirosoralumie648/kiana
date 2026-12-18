//! Retains raw session JSON alongside parsed fields used for indexing and projection.

use indexmap::IndexMap;
use kiana_ai::types::{JsonObject, JsonValue};

use super::entry::normalize_role_to_custom;
use super::{FileEntry, SessionEntry, SessionHeader, js_to_string, js_truthy, to_serde_map};

/// TS 的 `entry.parentId` 原值分类：`undefined`（属性缺省）与 `null` 在 `getTree` / 追加时
/// 行为不同，因此必须区分。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ParentIdRef<'a> {
    /// 属性缺省（`undefined`）。
    Undefined,
    /// 显式 `null`。
    Null,
    /// 字符串 id。
    Str(&'a str),
    /// 其它原始值（数字/布尔/对象/数组）。
    Other,
}

/// 从文件加载的条目：`entry` 是供逻辑使用的带类型视图，`raw` 是 `JSON.parse` 得到的原始
/// 对象。
///
/// TS 在内存里保存解析后的普通对象，`_rewriteFile` / `forkFrom` / `createBranchedSession` /
/// 导出都对该对象做 `JSON.stringify`，因此未知字段与键序会原样保留；`raw` 复刻这一点。
/// 通过 append API 新建的条目没有 `raw`（序列化 typed 视图即可，键序与 TS 字面量一致）。
///
/// 不变量：`raw` 存在时必须与 `entry` 表示同一条记录，所有迁移/修改函数都要同时更新两边。
/// 查询/投影走 typed 视图，落盘与导出走 `raw`；只改一边会让内存状态与再次读盘的结果分叉。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct StoredFileEntry {
    pub(super) entry: FileEntry,
    pub(super) raw: Option<JsonObject>,
}

impl StoredFileEntry {
    /// A supplied session name is local to a project. Keep the storage identity
    /// in the header so resuming a session or moving its file does not change it.
    pub(super) fn session_header(header: SessionHeader, named: bool) -> Self {
        let mut stored = Self::new(FileEntry::Header(header));
        if named && let JsonValue::Object(mut map) = stored.to_json_value() {
            map.insert(
                "workStorageId".into(),
                JsonValue::String(super::create_session_id()),
            );
            stored.raw = Some(kiana_ai::utils::json_parse::json_object_from_map(map));
        }
        stored
    }

    /// 新建条目（无原始对象）。
    pub(super) fn new(entry: FileEntry) -> Self {
        StoredFileEntry { entry, raw: None }
    }

    /// 落盘用的 JSON 值：有原始对象时逐字回放，否则序列化 typed 视图。
    ///
    /// 新建条目的 `message` 由 TS 的运行时对象构造，`JSON.stringify` 按插入顺序输出
    /// （provider 字面量 + 后续赋值），与 Rust 结构体声明序不同。这里对整条记录做一次
    /// 递归键序还原；原始对象分支已带有 TS 键序，保持逐字回放。
    pub(super) fn to_json_value(&self) -> JsonValue {
        match &self.raw {
            Some(raw) => JsonValue::Object(to_serde_map(raw)),
            None => {
                let mut value = kiana_agent_core::wire_keys::to_wire_value(&self.entry)
                    .unwrap_or(JsonValue::Null);
                kiana_agent_core::wire_keys::reorder_wire_keys(&mut value);
                value
            }
        }
    }

    /// `JSON.stringify(entry)`。
    pub(super) fn json_string(&self) -> String {
        kiana_ai::utils::error_body::safe_json_stringify(&self.to_json_value())
    }

    pub(super) fn kind(&self) -> &str {
        self.entry.kind()
    }

    pub(super) fn id(&self) -> &str {
        self.entry.id()
    }

    /// TS 的 `entry.id` 原值：对象条目取 `JSON.parse` 结果的 `id` 属性（可能是任意 JSON
    /// 值或缺省），非对象值没有该属性（`undefined`）。
    pub(super) fn raw_id_value(&self) -> Option<&JsonValue> {
        match (&self.entry, &self.raw) {
            (FileEntry::Raw(_), _) => None,
            (_, Some(raw)) => raw.get("id"),
            (_, None) => None,
        }
    }

    /// `byId` 的字符串键：`entry.id` 是字符串时返回它。
    ///
    /// 没有原始对象的新建条目（`inMemory(entries)` 的调用方构造、append API）的 `id`
    /// 在 TS 里总是字符串，因此回退到 typed id。
    pub(super) fn string_id(&self) -> Option<&str> {
        match (&self.entry, &self.raw) {
            (FileEntry::Raw(_), _) => None,
            (_, Some(raw)) => raw.get("id").and_then(JsonValue::as_str),
            (_, None) => Some(self.entry.id()),
        }
    }

    /// TS 的 `entry.parentId` 原值分类（`None` 表示属性缺省 / `undefined`）。
    pub(super) fn parent_id_ref(&self) -> ParentIdRef<'_> {
        match (&self.entry, &self.raw) {
            (FileEntry::Raw(_), _) => ParentIdRef::Undefined,
            (_, Some(raw)) => match raw.get("parentId") {
                None => ParentIdRef::Undefined,
                Some(JsonValue::Null) => ParentIdRef::Null,
                Some(JsonValue::String(id)) => ParentIdRef::Str(id),
                Some(_) => ParentIdRef::Other,
            },
            // 没有原始对象的新建条目：typed `None` 对应 TS 对象字面量里的 `null`
            // （append API 总是写入 `parentId` 键）。
            (FileEntry::Entry(entry), None) => match entry.parent_id() {
                Some(id) => ParentIdRef::Str(id),
                None => ParentIdRef::Null,
            },
            (FileEntry::Header(_), None) => ParentIdRef::Undefined,
        }
    }

    pub(super) fn as_header(&self) -> Option<&SessionHeader> {
        self.entry.as_header()
    }

    /// 条目的 `timestamp` 字符串（非对象值/缺省为 `None`）。
    pub(super) fn timestamp(&self) -> Option<&str> {
        match &self.entry {
            FileEntry::Entry(entry) => entry.timestamp(),
            FileEntry::Header(_) | FileEntry::Raw(_) => None,
        }
    }

    /// 迁移用：设置 header 版本（原始对象保持键位置；新键追加到末尾）。
    pub(super) fn set_version(&mut self, version: f64) {
        if let Some(raw) = &mut self.raw {
            raw.insert(
                "version".to_string(),
                serde_json::Number::from_f64(version)
                    .map(JsonValue::Number)
                    .unwrap_or(JsonValue::Null),
            );
        }
        self.entry.set_version(version);
    }

    /// 迁移用：设置条目 id（原始对象保持键位置；新键追加到末尾）。
    pub(super) fn set_id(&mut self, id: String) {
        if let Some(raw) = &mut self.raw {
            raw.insert("id".to_string(), JsonValue::String(id.clone()));
        }
        self.entry.set_id(id);
    }

    /// 迁移用：设置 parentId。
    pub(super) fn set_parent_id(&mut self, parent_id: Option<String>) {
        if let Some(raw) = &mut self.raw {
            raw.insert(
                "parentId".to_string(),
                match &parent_id {
                    Some(id) => JsonValue::String(id.clone()),
                    None => JsonValue::Null,
                },
            );
        }
        self.entry.set_parent_id(parent_id);
    }

    /// 迁移用：`firstKeptEntryIndex` → `firstKeptEntryId` 并删除旧键。
    ///
    /// TS 只在 `typeof firstKeptEntryIndex === "number"` 时转换并删除；非数字值原样保留。
    pub(super) fn convert_first_kept_entry_index(&mut self, target_id: Option<String>) {
        if self.first_kept_entry_index().is_none() {
            return;
        }
        if let Some(raw) = &mut self.raw {
            if let Some(target_id) = &target_id {
                raw.insert(
                    "firstKeptEntryId".to_string(),
                    JsonValue::String(target_id.clone()),
                );
            }
            raw.shift_remove("firstKeptEntryIndex");
        }
        self.entry.convert_first_kept_entry_index(target_id);
    }

    /// 迁移用：把原始消息对象的 `role: "hookMessage"` 改为 `"custom"`。
    pub(super) fn migrate_hook_message_role(&mut self) {
        if self.kind() != "message" {
            return;
        }
        if let Some(raw) = &mut self.raw
            && let Some(JsonValue::Object(message)) = raw.get_mut("message")
            && message.get("role").and_then(JsonValue::as_str) == Some("hookMessage")
        {
            message.insert("role".to_string(), JsonValue::String("custom".to_string()));
        }
        if let FileEntry::Entry(SessionEntry::Message(message_entry)) = &mut self.entry
            && message_entry.message.role() == "hookMessage"
        {
            normalize_role_to_custom(&mut message_entry.message);
        }
    }

    /// v1 迁移用：原始对象上的 `firstKeptEntryIndex`（数字）。
    pub(super) fn first_kept_entry_index(&self) -> Option<f64> {
        match (&self.raw, &self.entry) {
            (Some(raw), _) => raw.get("firstKeptEntryIndex").and_then(JsonValue::as_f64),
            (None, FileEntry::Entry(SessionEntry::Compaction(compaction))) => {
                compaction.first_kept_entry_index
            }
            _ => None,
        }
    }

    /// 条目的原始 `id`（非对象值没有 `id` 属性）。
    pub(super) fn id_option(&self) -> Option<&str> {
        match &self.entry {
            FileEntry::Raw(_) => None,
            _ => Some(self.entry.id()),
        }
    }
}

impl From<FileEntry> for StoredFileEntry {
    fn from(entry: FileEntry) -> Self {
        StoredFileEntry::new(entry)
    }
}

/// `_buildIndex` 的 label 分支：从原始对象读取 `targetId` / `label` / `timestamp`；
/// label 为真值时写入/覆盖，假值（含缺失）时删除该目标的标签。
///
/// （原注释块开头的 “`generateId(byId)` …” 与本函数无关，已原样移到 `generate_id` 的
/// 定义处——那段文字描述的正是 `generate_id`。）
///
/// TS 直接读取 `JSON.parse` 得到的原始对象：`if (entry.label)` 为真值 → 原样存入
/// `labelsById` / `labelTimestampsById`，否则删除该目标的标签。label/timestamp 的原始值
/// 可以是任意类型；Rust 的映射值是 `String`，非字符串按 JS `String(value)` 承载
/// （`targetId` 非字符串时 TS 以非字符串为 Map 键，字符串查询永远取不到，这里直接跳过）。
pub(super) fn apply_label_entry(
    stored: &StoredFileEntry,
    entry: &SessionEntry,
    labels_by_id: &mut IndexMap<String, String>,
    label_timestamps_by_id: &mut IndexMap<String, Option<JsonValue>>,
) {
    let fallback = match entry {
        SessionEntry::Label(label_entry) => Some(label_entry),
        _ => None,
    };
    let raw = stored.raw.as_ref();
    let target_id = raw
        .and_then(|object| object.get("targetId"))
        .and_then(JsonValue::as_str)
        .or_else(|| fallback.map(|label_entry| label_entry.target_id.as_str()));
    let Some(target_id) = target_id else {
        return;
    };
    let label_value = match raw {
        Some(object) => object.get("label").cloned(),
        None => fallback
            .and_then(|label_entry| label_entry.label.clone())
            .map(JsonValue::String),
    };
    if label_value.as_ref().is_some_and(js_truthy) {
        let label = js_to_string(label_value.as_ref());
        labels_by_id.insert(target_id.to_string(), label);
        // `labelTimestampsById.set(targetId, entry.timestamp)`：属性缺省时值为 `undefined`
        // （键存在）；其余原始值原样保留（`null`、数字等）。
        match raw {
            Some(object) => {
                label_timestamps_by_id
                    .insert(target_id.to_string(), object.get("timestamp").cloned());
            }
            None => {
                if let Some(label_entry) = fallback {
                    label_timestamps_by_id.insert(
                        target_id.to_string(),
                        Some(JsonValue::String(label_entry.timestamp.clone())),
                    );
                }
            }
        }
    } else {
        labels_by_id.shift_remove(target_id);
        label_timestamps_by_id.shift_remove(target_id);
    }
}
