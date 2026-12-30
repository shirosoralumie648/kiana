//! Updates branch selection and derives entries for exported child sessions.

use std::collections::HashSet;

use indexmap::IndexMap;
use kiana_ai::types::{JsonObject, JsonValue, Usage};

use super::super::entry_ids::generate_id;
use super::super::js::now_iso_string;
use super::super::paths::path_join;
use super::super::stored_entry::StoredFileEntry;
use super::super::{
    BranchSummaryEntry, BranchSummaryType, CURRENT_SESSION_VERSION, CustomEntry, CustomEntryType,
    FileEntry, LabelEntry, LabelType, SessionEntry, SessionHeader, SessionManagerError,
    SessionTypeMarker, create_session_id, js_to_string,
};
use super::{LeafPointer, SessionManager};

const BRANCH_SELECTION_TYPE: &str = "kiana.branch.selection";

pub(super) fn is_branch_selection(entry: &SessionEntry) -> bool {
    matches!(
        entry,
        SessionEntry::Custom(custom)
            if custom.custom_type == BRANCH_SELECTION_TYPE
                && custom
                    .data
                    .as_ref()
                    .and_then(|data| data.get("schemaVersion"))
                    .and_then(JsonValue::as_u64)
                    == Some(1)
    )
}

impl SessionManager {
    /// `branch(branchFromId)`。
    ///
    /// 只移动 leaf 指针，不修改/删除任何条目，也不立即写盘；下一次 append 才会产生新
    /// 分支。目标必须在 `by_id` 中（非字符串 id 查不到），否则返回 `EntryNotFound`。
    /// TS: session-manager.ts#SessionManager.branch
    pub fn branch(&mut self, branch_from_id: &str) -> Result<(), SessionManagerError> {
        if !self.by_id.contains_key(branch_from_id) {
            return Err(SessionManagerError::EntryNotFound {
                id: branch_from_id.to_string(),
            });
        }
        self.leaf_id = LeafPointer::Id(branch_from_id.to_string());
        self.leaf_selected = true;
        self.invalidate_projection();
        Ok(())
    }

    /// `resetLeaf()`。
    ///
    /// 把 leaf 置为 `null`：下一次 append 产生 `parentId: null` 的新根条目（用于重新编辑
    /// 第一条消息）。不写盘。
    /// TS: session-manager.ts#SessionManager.resetLeaf
    pub fn reset_leaf(&mut self) {
        self.leaf_id = LeafPointer::Null;
        self.leaf_selected = true;
        self.invalidate_projection();
    }

    /// Persist a selected conversation branch as a versioned V3 custom entry.
    /// Older readers follow its parent as an ordinary non-message entry.
    pub fn select_branch_durable(
        &mut self,
        target: Option<&str>,
    ) -> Result<(), SessionManagerError> {
        let previous_leaf = self.leaf_id.clone();
        self.with_refreshed_writer(|manager| {
            if manager.leaf_id != previous_leaf {
                return Err(SessionManagerError::SessionFileConflict {
                    path: manager.session_file.clone().unwrap_or_default(),
                    reason: "active branch changed before selecting a branch".into(),
                });
            }
            if let Some(id) = target
                && !manager.by_id.contains_key(id)
            {
                return Err(SessionManagerError::EntryNotFound { id: id.to_owned() });
            }
            let id = generate_id(|id| manager.by_id.contains_key(id));
            let mut data = serde_json::Map::new();
            data.insert("schemaVersion".into(), 1.into());
            let entry = SessionEntry::Custom(CustomEntry {
                kind: CustomEntryType::Marker,
                id: id.clone(),
                parent_id: target.map(str::to_owned),
                timestamp: now_iso_string(),
                custom_type: BRANCH_SELECTION_TYPE.to_owned(),
                data: Some(JsonValue::Object(data)),
            });
            let stored = StoredFileEntry::new(FileEntry::Entry(entry.clone()));
            manager.publish_branch_selection(&stored)?;
            manager.file_entries.push(stored);
            manager.by_id.insert(id, entry);
            manager.leaf_id = target.map_or(LeafPointer::Null, |id| LeafPointer::Id(id.to_owned()));
            manager.leaf_selected = false;
            manager.invalidate_projection();
            Ok(())
        })
    }

    /// `branchWithSummary(branchFromId, summary, details?, fromHook?, usage?)`。
    ///
    /// 先把 leaf 移到 `branch_from_id`（`None` 表示根之前），再追加一条 `branch_summary`
    /// 条目；其 `from_id` 记录**移动前**的 leaf：`null`/`undefined`/非字符串时写
    /// `"root"`，字符串（含空串）原样保留。目标不存在时返回 `EntryNotFound`，且不会改动
    /// leaf。返回新条目 id。
    /// TS: session-manager.ts#SessionManager.branchWithSummary
    pub fn branch_with_summary(
        &mut self,
        branch_from_id: Option<&str>,
        summary: &str,
        details: Option<JsonValue>,
        from_hook: Option<bool>,
        usage: Option<Usage>,
    ) -> Result<String, SessionManagerError> {
        self.invalidate_projection();
        self.with_refreshed_writer(|manager| {
            if let Some(branch_from_id) = branch_from_id
                && !manager.by_id.contains_key(branch_from_id)
            {
                return Err(SessionManagerError::EntryNotFound {
                    id: branch_from_id.to_string(),
                });
            }
            // TS: `const fromId = this.leafId ?? "root"`（空串保留，`null`/`undefined` 用 "root"）。
            let from_id = match &manager.leaf_id {
                LeafPointer::Id(id) => id.clone(),
                LeafPointer::Null | LeafPointer::Undefined | LeafPointer::Other(_) => {
                    "root".to_string()
                }
            };
            let previous_leaf = std::mem::replace(
                &mut manager.leaf_id,
                match branch_from_id {
                    Some(id) => LeafPointer::Id(id.to_string()),
                    None => LeafPointer::Null,
                },
            );
            let entry = BranchSummaryEntry {
                kind: BranchSummaryType::Marker,
                id: generate_id(|id| manager.by_id.contains_key(id)),
                parent_id: branch_from_id.map(str::to_string),
                timestamp: now_iso_string(),
                from_id,
                summary: summary.to_string(),
                details,
                usage,
                from_hook,
                raw_entry: None,
            };
            let result = manager.append_entry(SessionEntry::BranchSummary(entry));
            if result.is_err() {
                manager.leaf_id = previous_leaf;
                manager.invalidate_projection();
            }
            result
        })
    }

    /// `createBranchedSession(leafId)`。
    ///
    /// 把从根到 `leafId` 的路径（`get_branch(Some(leafId))`）抽成一个新会话；当前 leaf
    /// 不参与路径选择：
    /// 1. `get_branch(leafId)` 为空 → `EntryNotFound`（路径为空意味着 `leafId` 不在
    ///    `by_id` 中）；
    /// 2. 移除路径上的 label 条目，并把它们之后的条目重新串成 parent 链（否则被删 label
    ///    的子节点会变孤儿）；`firstKeptEntryId` 若指向被删 label，改指 label 之后第一条
    ///    保留条目，retain-none 的自引用保持不变；
    /// 3. 每个条目用原始对象回放（保留未知字段/键序），只覆盖 `parentId`（以及上述
    ///    `firstKeptEntryId`）；
    /// 4. 新 header 的 `parentSession` 在持久化时指向旧 `session_file`；
    /// 5. 为仍在新路径上的目标重建 label 条目，按 `labels_by_id` 的插入顺序串在路径末尾。
    ///
    /// 返回：持久化时返回新文件路径——若路径上还没有 user/assistant 消息，文件暂不创建；
    /// 要等下一次追加产生 user/assistant 消息（触发 `has_conversation`）时才写盘，仅追加
    /// setup 条目（model/thinking level/label 等）不会创建文件。内存态返回 `None`，并直接
    /// 替换当前内存会话。
    /// 新会话 id 由 [`create_session_id`] 生成（通常 UUIDv7，生成失败回退 v4 字符串）。
    /// TS: session-manager.ts#SessionManager.createBranchedSession
    pub fn create_branched_session(
        &mut self,
        leaf_id: &str,
    ) -> Result<Option<String>, SessionManagerError> {
        self.invalidate_projection();
        let previous_session_file = self.session_file.clone();
        let path = self.get_branch(Some(leaf_id));
        if path.is_empty() {
            return Err(SessionManagerError::EntryNotFound {
                id: leaf_id.to_string(),
            });
        }

        let path_without_labels = self.relink_branched_path(&path);

        // 新会话 id/时间戳总由本函数生成；`parentSession` 只在持久化时记录旧文件，
        // 内存态保持 undefined（序列化时省略键）。
        let new_session_id = create_session_id();
        let timestamp = now_iso_string();
        let file_timestamp = timestamp.replace([':', '.'], "-");
        let new_session_file = path_join(&[
            self.get_session_dir(),
            &format!("{file_timestamp}_{new_session_id}.jsonl"),
        ]);
        let header = SessionHeader {
            kind: SessionTypeMarker::Marker,
            version: Some(CURRENT_SESSION_VERSION),
            id: new_session_id.clone(),
            timestamp: Some(timestamp),
            cwd: Some(self.cwd.clone()),
            parent_session: if self.persist {
                previous_session_file.clone()
            } else {
                None
            },
        };

        // 收集路径上条目的标签（保留最新值与时间戳）。
        let path_entry_ids: HashSet<String> = path_without_labels
            .iter()
            .map(|stored| stored.entry.id().to_string())
            .collect();
        let mut labels_to_write: Vec<(String, String, Option<JsonValue>)> = Vec::new();
        for (target_id, label) in &self.labels_by_id {
            if path_entry_ids.contains(target_id) {
                labels_to_write.push((
                    target_id.clone(),
                    label.clone(),
                    self.label_timestamps_by_id
                        .get(target_id)
                        .cloned()
                        .flatten(),
                ));
            }
        }

        // 重建的 label 条目也要占用 id：`id_set` 同时包含路径条目 id 与已生成的 label id，
        // 避免 `generate_id` 与它们冲突。
        let id_set = path_entry_ids.clone();
        if self.persist {
            self.file_entries =
                branched_file_entries(header, path_without_labels, labels_to_write, id_set);
            self.session_id = new_session_id;
            self.session_file = Some(new_session_file.clone());
            // 目标文件是新路径；旧 lease/旧身份不再适用。
            self.writer_lease = None;
            self.file_identity = None;
            self.flushed = false;
            self.build_index();

            // 与 `_persist()` 相同规则：路径上已有对话才立即写盘。
            if self.has_conversation() {
                self.rewrite_file()?;
                self.flushed = true;
            }
            return Ok(Some(new_session_file));
        }

        // 内存态：替换当前会话为路径 + 标签。
        self.file_entries =
            branched_file_entries(header, path_without_labels, labels_to_write, id_set);
        self.session_id = new_session_id;
        self.build_index();
        Ok(None)
    }

    fn relink_branched_path(&self, path: &[SessionEntry]) -> Vec<StoredFileEntry> {
        // 原始对象按 id 索引：TS 的 `{ ...entry, parentId }` 在解析对象上展开，
        // 未知字段与键序保留；新键追加到末尾。
        let raw_by_id: IndexMap<String, JsonObject> = self
            .file_entries
            .iter()
            .filter(|stored| stored.kind() != "session")
            .filter_map(|stored| match stored.to_json_value() {
                JsonValue::Object(map) => Some((
                    stored.id().to_string(),
                    kiana_ai::utils::json_parse::json_object_from_map(map),
                )),
                _ => None,
            })
            .collect();

        // 过滤 label 条目并重新串链；被移除 label 之后的第一个非 label 条目成为替换目标。
        let mut path_without_labels: Vec<StoredFileEntry> = Vec::new();
        let mut replacement_by_label_id: IndexMap<String, String> = IndexMap::new();
        let mut pending_label_ids: Vec<String> = Vec::new();
        let mut path_parent_id: Option<String> = None;
        for entry in path {
            if let SessionEntry::Label(_) = entry {
                pending_label_ids.push(entry.id().to_string());
                continue;
            }
            for label_id in pending_label_ids.drain(..) {
                replacement_by_label_id.insert(label_id, entry.id().to_string());
            }
            let mut clone = entry.clone();
            let mut raw = raw_by_id.get(entry.id()).cloned().unwrap_or_else(|| {
                match serde_json::to_value(entry) {
                    Ok(JsonValue::Object(map)) => {
                        kiana_ai::utils::json_parse::json_object_from_map(map)
                    }
                    _ => JsonObject::new(),
                }
            });
            let parent_id_value = match &path_parent_id {
                Some(id) => JsonValue::String(id.clone()),
                None => JsonValue::Null,
            };
            if let SessionEntry::Compaction(compaction) = &mut clone {
                compaction.parent_id = path_parent_id.clone();
                raw.insert("parentId".to_string(), parent_id_value);
                if compaction.first_kept_entry_id == compaction.id {
                    // retain-none：保持自引用。
                } else if let Some(replacement) =
                    replacement_by_label_id.get(&compaction.first_kept_entry_id)
                {
                    compaction.first_kept_entry_id = replacement.clone();
                    raw.insert(
                        "firstKeptEntryId".to_string(),
                        JsonValue::String(replacement.clone()),
                    );
                }
            } else {
                clone.set_parent_id(path_parent_id.clone());
                raw.insert("parentId".to_string(), parent_id_value);
            }
            path_without_labels.push(StoredFileEntry {
                entry: FileEntry::Entry(clone),
                raw: Some(raw),
            });
            path_parent_id = Some(entry.id().to_string());
        }
        path_without_labels
    }
}

fn branched_file_entries(
    header: SessionHeader,
    path_without_labels: Vec<StoredFileEntry>,
    labels_to_write: Vec<(String, String, Option<JsonValue>)>,
    mut id_set: HashSet<String>,
) -> Vec<StoredFileEntry> {
    let mut parent_id = path_without_labels
        .last()
        .map(|stored| stored.entry.id().to_string());
    let mut label_entries: Vec<StoredFileEntry> = Vec::new();
    for (target_id, label, label_timestamp) in labels_to_write {
        let id = generate_id(|id| id_set.contains(id));
        id_set.insert(id.clone());
        let stored = branched_label_entry(
            id.clone(),
            parent_id.clone(),
            label_timestamp,
            target_id,
            label,
        );
        parent_id = Some(id);
        label_entries.push(stored);
    }
    let mut file_entries: Vec<StoredFileEntry> = Vec::with_capacity(2 + path_without_labels.len());
    file_entries.push(StoredFileEntry::new(FileEntry::Header(header)));
    file_entries.extend(path_without_labels);
    file_entries.extend(label_entries);
    file_entries
}

/// `createBranchedSession` 重建的 label 条目。
///
/// TS 的对象字面量是 `{ type, id, parentId, timestamp, targetId, label }`；来源 label 没有
/// `timestamp` 时 `this.labelTimestampsById.get(targetId)!` 是 `undefined`，
/// `JSON.stringify` 会省略该键（其余原始值原样保留）。typed 视图只能承载字符串，
/// 因此逐字回放由 `raw` 负责。
fn branched_label_entry(
    id: String,
    parent_id: Option<String>,
    timestamp: Option<JsonValue>,
    target_id: String,
    label: String,
) -> StoredFileEntry {
    let mut raw = JsonObject::new();
    raw.insert("type".to_string(), JsonValue::String("label".to_string()));
    raw.insert("id".to_string(), JsonValue::String(id.clone()));
    raw.insert(
        "parentId".to_string(),
        match &parent_id {
            Some(parent_id) => JsonValue::String(parent_id.clone()),
            None => JsonValue::Null,
        },
    );
    if let Some(timestamp) = &timestamp {
        raw.insert("timestamp".to_string(), timestamp.clone());
    }
    raw.insert("targetId".to_string(), JsonValue::String(target_id.clone()));
    raw.insert("label".to_string(), JsonValue::String(label.clone()));
    let entry = LabelEntry {
        kind: LabelType::Marker,
        id,
        parent_id,
        timestamp: timestamp
            .as_ref()
            .map(|value| js_to_string(Some(value)))
            .unwrap_or_default(),
        target_id,
        label: Some(label),
    };
    StoredFileEntry {
        entry: FileEntry::Entry(SessionEntry::Label(entry)),
        raw: Some(raw),
    }
}
