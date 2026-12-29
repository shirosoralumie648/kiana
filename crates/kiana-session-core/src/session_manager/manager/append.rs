//! Appends typed entries to the active branch and schedules persistence.

#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
use crate::session_writer_lease::SessionWriterLease;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{JsonValue, Usage};

use crate::messages::convert_to_llm;

use super::super::entry_ids::generate_id;
use super::super::js::{now_epoch_millis, now_iso_string};
#[cfg(unix)]
use super::super::node_fs_error;
use super::super::projection_messages::text_block_array;
use super::super::stored_entry::StoredFileEntry;
use super::super::{
    CompactionEntry, CompactionType, ContextEditEntry, ContextEditReplacement, ContextEditType,
    CustomEntry, CustomEntryType, CustomMessageEntry, CustomMessageType, FileEntry, LabelEntry,
    LabelType, ModelChangeEntry, ModelChangeType, SessionEntry, SessionInfoEntry, SessionInfoType,
    SessionManagerError, SessionMessageEntry, SessionMessageType, ThinkingLevelChangeEntry,
    ThinkingLevelChangeType, UsageEntry, UsageEntryType, js_trim,
};
use super::{AppendTransactionMarker, LeafPointer, SessionManager};

impl SessionManager {
    /// 追加已在写入锁内构造的条目。落盘失败时恢复内存中的条目和 leaf。
    pub(super) fn append_entry(
        &mut self,
        entry: SessionEntry,
    ) -> Result<String, SessionManagerError> {
        let id = entry.id().to_string();
        let extends_projection = matches!(&entry, SessionEntry::Message(_))
            && matches!(&self.leaf_id, LeafPointer::Id(parent)
                if !parent.is_empty() && entry.parent_id() == Some(parent.as_str())
                    && self.by_id.contains_key(parent))
            && !self.by_id.contains_key(&id);
        // TS `parentId: this.leafId`：leaf 为 `undefined` 时该键被 `JSON.stringify` 省略，
        // `null` 时写 `"parentId":null`。typed 视图两者都是 `None`，因此 undefined 情形
        // 保存一份去掉 `parentId` 的原始对象用于落盘。
        let stored = if matches!(self.leaf_id, LeafPointer::Undefined | LeafPointer::Other(_))
            && let Ok(JsonValue::Object(mut map)) = serde_json::to_value(&entry)
        {
            map.shift_remove("parentId");
            StoredFileEntry {
                entry: FileEntry::Entry(entry.clone()),
                raw: Some(kiana_ai::utils::json_parse::json_object_from_map(map)),
            }
        } else {
            StoredFileEntry::new(FileEntry::Entry(entry.clone()))
        };
        let previous_leaf = self.leaf_id.clone();
        self.file_entries.push(stored);
        self.by_id.insert(id.clone(), entry);
        self.leaf_id = LeafPointer::Id(id.clone());
        if let Err(error) = self.persist_last_entry() {
            self.by_id.shift_remove(&id);
            self.file_entries.pop();
            self.leaf_id = previous_leaf;
            self.invalidate_projection();
            return Err(error);
        }
        self.update_projection_after_append(extends_projection.then_some(id.as_str()));
        self.leaf_selected = false;
        Ok(id)
    }

    /// 追加消息（`appendMessage`）。
    ///
    /// id 由 `generate_id` 生成（8 位十六进制，对 `by_id` 去重），`parentId` 为当前 leaf，
    /// 时间戳为当前 ISO 时间。返回新条目 id；落盘策略见 `append_entry`。本函数不校验
    /// 消息类型。
    ///
    /// TS: session-manager.ts#SessionManager.appendMessage
    pub fn append_message(&mut self, message: AgentMessage) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            let entry = SessionEntry::Message(SessionMessageEntry {
                kind: SessionMessageType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                message,
                raw_message: None,
            });
            manager.append_entry(entry)
        })
    }

    /// 追加 thinking level 变更（`appendThinkingLevelChange`，不校验取值）。
    /// TS: session-manager.ts#SessionManager.appendThinkingLevelChange
    pub fn append_thinking_level_change(
        &mut self,
        thinking_level: &str,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            let entry = SessionEntry::ThinkingLevelChange(ThinkingLevelChangeEntry {
                kind: ThinkingLevelChangeType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                thinking_level: thinking_level.to_string(),
            });
            manager.append_entry(entry)
        })
    }

    /// 追加模型变更（`appendModelChange`）。
    ///
    /// `provider`/`modelId` 原样写入，不校验是否存在于模型目录。返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendModelChange
    pub fn append_model_change(
        &mut self,
        provider: &str,
        model_id: &str,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            let entry = SessionEntry::ModelChange(ModelChangeEntry {
                kind: ModelChangeType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                provider: provider.to_string(),
                model_id: model_id.to_string(),
            });
            manager.append_entry(entry)
        })
    }

    /// 追加用量（`appendUsage`）：返回追加的条目（不是 id）。
    ///
    /// `note` 为空串时按 `None` 处理，序列化时省略该键（TS 的 `...(note ? {note} : {})`）。
    ///
    /// TS: session-manager.ts#SessionManager.appendUsage
    pub fn append_usage(
        &mut self,
        kind: &str,
        provider: &str,
        model: &str,
        usage: Usage,
        note: Option<&str>,
    ) -> Result<UsageEntry, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            let entry = UsageEntry {
                kind: UsageEntryType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                kind_name: kind.to_string(),
                provider: provider.to_string(),
                model: model.to_string(),
                usage,
                note: note.filter(|note| !note.is_empty()).map(str::to_string),
                raw_entry: None,
            };
            manager.append_entry(SessionEntry::Usage(entry.clone()))?;
            Ok(entry)
        })
    }

    /// 追加压缩摘要（`appendCompaction`）。
    ///
    /// 先从当前投影的 `convert_to_llm` 结果里取当前 system 消息（若存在），把它的
    /// `timestamp` 改成与条目时间相同的毫秒值（TS: `new Date(timestamp).getTime()`），
    /// 作为压缩边界处的完整 system 消息。
    ///
    /// `first_kept_entry_id` 为 `None` 时写成自身 id（retain-none：保留区从压缩条目之后
    /// 开始）。`details`/`usage`/`from_hook` 原样写入。返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendCompaction
    pub fn append_compaction(
        &mut self,
        summary: &str,
        first_kept_entry_id: Option<&str>,
        tokens_before: f64,
        details: Option<JsonValue>,
        from_hook: Option<bool>,
        usage: Option<Usage>,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            manager.append_compaction_to_history(
                summary,
                first_kept_entry_id,
                tokens_before,
                details,
                from_hook,
                usage,
            )
        })
    }

    /// 在持锁并已校验历史的情况下追加压缩条目。
    pub(crate) fn append_compaction_to_history(
        &mut self,
        summary: &str,
        first_kept_entry_id: Option<&str>,
        tokens_before: f64,
        details: Option<JsonValue>,
        from_hook: Option<bool>,
        usage: Option<Usage>,
    ) -> Result<String, SessionManagerError> {
        let epoch_millis = now_epoch_millis();
        let timestamp = kiana_ai::model_catalog::js_date_to_iso_string(epoch_millis);
        let projection = self.build_session_projection();
        let llm_messages = convert_to_llm(&projection.messages);
        let system_message = kiana_ai::utils::transcript::get_current_system_message(&llm_messages)
            .map(|mut system_message| {
                system_message.timestamp = epoch_millis;
                system_message
            });
        let id = generate_id(|id| self.by_id.contains_key(id));
        let entry = CompactionEntry {
            kind: CompactionType::Marker,
            id: id.clone(),
            parent_id: self.leaf_parent_id(),
            timestamp,
            summary: summary.to_string(),
            first_kept_entry_id: first_kept_entry_id
                .map(str::to_string)
                .unwrap_or_else(|| id.clone()),
            tokens_before,
            details,
            usage,
            from_hook,
            system_message,
            first_kept_entry_index: None,
            raw_entry: None,
        };
        self.append_entry(SessionEntry::Compaction(entry))
    }

    // ------------------------------------------------------------------
    // 第 6 周：压缩提交事务
    // ------------------------------------------------------------------

    pub(crate) fn active_leaf(&self) -> &LeafPointer {
        &self.leaf_id
    }

    /// 记录条目数和本地分支位置，供压缩事务回滚时恢复。
    pub(crate) fn append_transaction_marker(&self) -> AppendTransactionMarker {
        AppendTransactionMarker {
            len: self.file_entries.len(),
            leaf: self.leaf_id.clone(),
            leaf_selected: self.leaf_selected,
        }
    }

    /// 只回滚独占文件末尾的事务条目，保留先前采纳的写入和后续并发写入。
    pub(crate) fn rollback_append_transaction(
        &mut self,
        marker: AppendTransactionMarker,
        appended_ids: &[String],
    ) -> Result<(), SessionManagerError> {
        if appended_ids.is_empty() {
            return Ok(());
        }
        self.with_refreshed_writer(|manager| {
            let Some(start) = manager.file_entries.len().checked_sub(appended_ids.len()) else {
                return Ok(());
            };
            if start < marker.len
                || !manager.file_entries[start..]
                    .iter()
                    .map(StoredFileEntry::string_id)
                    .eq(appended_ids.iter().map(|id| Some(id.as_str())))
            {
                return Ok(());
            }
            let transaction_entries = manager.file_entries.split_off(start);
            if manager.flushed
                && let Err(error) = manager.rewrite_current_file()
            {
                manager.file_entries.extend(transaction_entries);
                return Err(error);
            }
            manager.build_index();
            if start == marker.len {
                manager.leaf_id = marker.leaf;
                manager.leaf_selected = marker.leaf_selected;
            }
            Ok(())
        })
    }

    /// 追加扩展自定义条目（`appendCustomEntry`）。
    ///
    /// 不进入 LLM 上下文；键序是 `type,customType,data?,id,parentId,timestamp`（见
    /// [`CustomEntry`]，与其它条目的 base 前置不同）。返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendCustomEntry
    pub fn append_custom_entry(
        &mut self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| manager.append_custom_to_history(custom_type, data))
    }

    /// Check the caller's branch and ownership predicate after adopting any
    /// external changes and under the same writer lease as the append.
    /// A stale snapshot returns `None` without creating an entry.
    pub fn append_custom_if(
        &mut self,
        custom_type: &str,
        data: JsonValue,
        check: impl FnOnce(&Self) -> bool,
    ) -> Result<Option<String>, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            if !check(manager) {
                return Ok(None);
            }
            #[cfg(unix)]
            manager.sync_session_parent_before_append()?;
            manager
                .append_custom_to_history(custom_type, Some(data))
                .map(Some)
        })
    }

    /// Confirm the path of an already-published journal before promising
    /// durability for a caller-guarded append.
    #[cfg(unix)]
    fn sync_session_parent_before_append(&self) -> Result<(), SessionManagerError> {
        if let Some(path) = self.writer_lease.as_ref().map(SessionWriterLease::key) {
            let parent = path
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            std::fs::File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| node_fs_error(error, "fsync", &path.to_string_lossy()))?;
        }
        Ok(())
    }

    /// 在持锁并已校验历史的情况下追加自定义条目。
    pub(crate) fn append_custom_to_history(
        &mut self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> Result<String, SessionManagerError> {
        let entry = CustomEntry {
            kind: CustomEntryType::Marker,
            id: generate_id(|id| self.by_id.contains_key(id)),
            parent_id: self.leaf_parent_id(),
            timestamp: now_iso_string(),
            custom_type: custom_type.to_string(),
            data,
        };
        self.append_entry(SessionEntry::Custom(entry))
    }

    /// 追加会话元数据（显示名）；换行折叠为空格并 trim。
    ///
    /// 连续的 `\r`/`\n` 折叠成一个空格，再用 JS `trim` 去掉首尾空白；空串会作为
    /// `"name":""` 写入（`get_session_name` 随后把它视为“无名字”，用于清空标题）。
    /// 返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendSessionInfo
    pub fn append_session_info(&mut self, name: &str) -> Result<String, SessionManagerError> {
        let mut sanitized = String::with_capacity(name.len());
        let mut last_was_break = false;
        for character in name.chars() {
            if character == '\r' || character == '\n' {
                if !last_was_break {
                    sanitized.push(' ');
                    last_was_break = true;
                }
            } else {
                sanitized.push(character);
                last_was_break = false;
            }
        }
        let sanitized = js_trim(&sanitized).to_string();
        self.with_refreshed_writer(|manager| {
            let entry = SessionInfoEntry {
                kind: SessionInfoType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                name: Some(sanitized),
            };
            manager.append_entry(SessionEntry::SessionInfo(entry))
        })
    }
    /// 追加参与 LLM 上下文的自定义消息条目（`appendCustomMessageEntry`）。
    ///
    /// `content` 原样保存（字符串或内容块数组；`null` 在投影时变成 `[]`），`display`
    /// 控制 TUI 是否显示，`details` 只供扩展读取（不进入 LLM）。返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendCustomMessageEntry
    pub fn append_custom_message_entry(
        &mut self,
        custom_type: &str,
        content: JsonValue,
        display: bool,
        details: Option<JsonValue>,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            let entry = CustomMessageEntry {
                kind: CustomMessageType::Marker,
                custom_type: custom_type.to_string(),
                content,
                display,
                details,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                raw_entry: None,
            };
            manager.append_entry(SessionEntry::CustomMessage(entry))
        })
    }

    /// 追加 context edit（`appendContextEdit`）。
    ///
    /// 校验顺序与错误：
    /// 1. `replacement` 为 `Some` 时其 `content` 必须是字符串或数组，否则
    ///    `InvalidContextEditReplacement`（先于目标查询）；
    /// 2. 目标必须存在于 `by_id`，否则 `EntryNotFound`；
    /// 3. 目标必须在当前分支上，否则 `NotOnActiveBranch`；
    /// 4. 目标必须是 `custom_message` 或 user/assistant/toolResult 的 message，否则
    ///    `NotEditable`。
    ///
    /// 目标角色是 assistant/toolResult 且替换内容是字符串时，追加前就转成单个 text 块；
    /// 投影侧对导入的旧数据做同样的转换。
    ///
    /// 表示能力边界：目标条目是 `type: "message"` 但 `message` 为 `null`/非对象时，TS 读取
    /// `target.message.role` 会抛 TypeError；Rust 的该条目是 [`SessionEntry::Unknown`]，
    /// 返回 `Entry {id} does not contribute editable model content`。
    ///
    /// TS: session-manager.ts#SessionManager.appendContextEdit
    pub fn append_context_edit(
        &mut self,
        target_id: &str,
        replacement: Option<ContextEditReplacement>,
    ) -> Result<String, SessionManagerError> {
        if let Some(replacement) = &replacement
            && !matches!(
                replacement.content,
                JsonValue::String(_) | JsonValue::Array(_)
            )
        {
            return Err(SessionManagerError::InvalidContextEditReplacement);
        }
        self.with_refreshed_writer(|manager| {
            let Some(target) = manager.by_id.get(target_id).cloned() else {
                return Err(SessionManagerError::EntryNotFound {
                    id: target_id.to_string(),
                });
            };
            if !manager
                .get_branch(None)
                .iter()
                .any(|entry| entry.id() == target_id)
            {
                return Err(SessionManagerError::NotOnActiveBranch {
                    id: target_id.to_string(),
                });
            }
            let editable = match &target {
                SessionEntry::CustomMessage(_) => true,
                SessionEntry::Message(entry) => {
                    matches!(entry.message.role(), "user" | "assistant" | "toolResult")
                }
                _ => false,
            };
            if !editable {
                return Err(SessionManagerError::NotEditable {
                    id: target_id.to_string(),
                });
            }
            let target_role = match &target {
                SessionEntry::Message(entry) => entry.message.role().to_string(),
                _ => "custom".to_string(),
            };
            let replacement = match replacement {
                Some(mut replacement)
                    if (target_role == "assistant" || target_role == "toolResult")
                        && replacement.content.is_string() =>
                {
                    let text = replacement.content.as_str().unwrap_or_default().to_string();
                    replacement.content = text_block_array(&text);
                    Some(replacement)
                }
                other => other,
            };
            let entry = ContextEditEntry {
                kind: ContextEditType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                target_id: target_id.to_string(),
                replacement,
                raw_entry: None,
            };
            manager.append_entry(SessionEntry::ContextEdit(entry))
        })
    }

    /// 设置 / 清除标签（`appendLabelChange`）。
    ///
    /// 目标必须存在于 `by_id`（否则 `EntryNotFound`）。`label` 为 `None` 或空串都表示清除；
    /// 非空时更新 `labels_by_id` 与 `label_timestamps_by_id`。标签本身也是一条树条目，会
    /// 被写入文件并参与路径遍历，但投影不产生消息。返回条目 id。
    ///
    /// TS: session-manager.ts#SessionManager.appendLabelChange
    pub fn append_label_change(
        &mut self,
        target_id: &str,
        label: Option<&str>,
    ) -> Result<String, SessionManagerError> {
        self.with_refreshed_writer(|manager| {
            if !manager.by_id.contains_key(target_id) {
                return Err(SessionManagerError::EntryNotFound {
                    id: target_id.to_string(),
                });
            }
            let entry = LabelEntry {
                kind: LabelType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: manager.leaf_parent_id(),
                timestamp: now_iso_string(),
                target_id: target_id.to_string(),
                label: label.map(str::to_string),
            };
            let entry_timestamp = entry.timestamp.clone();
            let id = manager.append_entry(SessionEntry::Label(entry))?;
            match label {
                Some(label) if !label.is_empty() => {
                    manager
                        .labels_by_id
                        .insert(target_id.to_string(), label.to_string());
                    manager.label_timestamps_by_id.insert(
                        target_id.to_string(),
                        Some(JsonValue::String(entry_timestamp)),
                    );
                }
                _ => {
                    manager.labels_by_id.shift_remove(target_id);
                    manager.label_timestamps_by_id.shift_remove(target_id);
                }
            }
            Ok(id)
        })
    }
    /// 原位替换一条已落盘消息（不新建条目、不移动 leaf），用于 turn 结束时回填终态字段。
    pub fn replace_message(
        &mut self,
        target_id: &str,
        message: AgentMessage,
    ) -> Result<(), SessionManagerError> {
        self.invalidate_projection();
        self.with_refreshed_writer(|manager| {
            let Some(SessionEntry::Message(existing)) = manager.by_id.get(target_id) else {
                return Err(SessionManagerError::EntryNotFound {
                    id: target_id.to_string(),
                });
            };
            let mut updated = existing.clone();
            updated.message = message;
            updated.raw_message = None;
            manager.by_id.insert(
                target_id.to_string(),
                SessionEntry::Message(updated.clone()),
            );
            for stored in manager.file_entries.iter_mut() {
                if stored.string_id() == Some(target_id)
                    && let FileEntry::Entry(SessionEntry::Message(slot)) = &mut stored.entry
                {
                    *slot = updated.clone();
                    if let Some(map) = stored.raw.as_mut()
                        && let Ok(value) = serde_json::to_value(&updated.message)
                    {
                        map.insert("message".to_string(), value);
                    }
                }
            }
            manager.rewrite_current_file()?;
            Ok(())
        })
    }
}
