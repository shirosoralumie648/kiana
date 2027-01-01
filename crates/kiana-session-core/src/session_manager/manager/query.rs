//! Reads active history, entries, and projected context from the session manager.

use indexmap::IndexMap;
use kiana_ai::types::JsonValue;

use super::super::discovery::default_agent_dir;
use super::super::projection::{
    append_projected_message, build_indexed_context_entries, build_indexed_session_projection,
    walk_parent_chain,
};
use super::super::stored_entry::StoredFileEntry;
use super::super::{
    FileEntry, LeafId, SessionContext, SessionEntry, SessionHeader, SessionProjection,
    get_default_session_dir_path, js_trim,
};
use super::{LeafPointer, SessionManager};

impl SessionManager {
    /// `isPersisted()`。
    /// TS: session-manager.ts#SessionManager.isPersisted
    pub fn is_persisted(&self) -> bool {
        self.persist
    }

    /// `getCwd()`。
    /// TS: session-manager.ts#SessionManager.getCwd
    pub fn get_cwd(&self) -> &str {
        &self.cwd
    }

    /// `getSessionDir()`。
    /// TS: session-manager.ts#SessionManager.getSessionDir
    pub fn get_session_dir(&self) -> &str {
        &self.session_dir
    }

    /// `usesDefaultSessionDir()`。
    /// TS: session-manager.ts#SessionManager.usesDefaultSessionDir
    pub fn uses_default_session_dir(&self) -> bool {
        self.session_dir == get_default_session_dir_path(&self.cwd, &default_agent_dir())
    }

    /// `getSessionId()`。
    /// TS: session-manager.ts#SessionManager.getSessionId
    pub fn get_session_id(&self) -> &str {
        &self.session_id
    }

    /// `getSessionFile()`。
    /// TS: session-manager.ts#SessionManager.getSessionFile
    pub fn get_session_file(&self) -> Option<&str> {
        self.session_file.as_deref()
    }
    /// 当前会话名（反向扫描，遇到第一条 `session_info` 即返回）。
    ///
    /// 反向扫描意味着**最后一条** `session_info` 决定结果；即使它没有 `name` 或值为空，
    /// 也返回 `None`，不会继续向前找更早的名字（空名字=显式清空标题）。
    ///
    /// 表示能力边界：TS 的 `entry.name?.trim()` 在 `name` 是非字符串（数字/布尔/对象）时抛
    /// TypeError；Rust 的返回类型没有错误通道，这类条目按「没有名字」返回 `None`
    /// （`null`/缺失与 TS 一样得到 `undefined`）。
    ///
    /// TS: session-manager.ts#SessionManager.getSessionName
    pub fn get_session_name(&self) -> Option<String> {
        for stored in self.file_entries.iter().rev() {
            match &stored.entry {
                FileEntry::Entry(SessionEntry::SessionInfo(entry)) => {
                    return entry
                        .name
                        .as_deref()
                        .map(js_trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string);
                }
                FileEntry::Entry(SessionEntry::Unknown(object))
                    if stored.kind() == "session_info" =>
                {
                    return object
                        .get("name")
                        .and_then(JsonValue::as_str)
                        .map(js_trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string);
                }
                _ => {}
            }
        }
        None
    }
    /// `getLeafId()`。
    ///
    /// 只有 leaf 是字符串 id 时返回 `Some`；`null`、`undefined` 与非字符串原始值都返回
    /// `None`。需要区分布局细节或原样导出时用 [`SessionManager::get_leaf_id_json`]。
    /// TS: session-manager.ts#SessionManager.getLeafId
    pub fn get_leaf_id(&self) -> Option<&str> {
        self.leaf_id_string()
    }

    /// `getLeafEntry()`。
    ///
    /// TS 的 `this.leafId ? ... : undefined`：空串也是假值，因此空 id 返回 `None`；
    /// `null`/`undefined`/非字符串 leaf 同样取不到（`by_id` 只有字符串键）。
    /// TS: session-manager.ts#SessionManager.getLeafEntry
    pub fn get_leaf_entry(&self) -> Option<&SessionEntry> {
        // TS: `this.leafId ? this.byId.get(this.leafId) : undefined`（空串也是假值）。
        self.leaf_id_string()
            .filter(|leaf_id| !leaf_id.is_empty())
            .and_then(|leaf_id| self.by_id.get(leaf_id))
    }

    /// `getEntry(id)`。
    ///
    /// 按字符串 id 精确查找；非字符串 id 的条目（`LeafPointer::Other`）查不到。
    /// TS: session-manager.ts#SessionManager.getEntry
    pub fn get_entry(&self, id: &str) -> Option<&SessionEntry> {
        self.by_id.get(id)
    }

    /// `getChildren(parentId)`（`byId` 插入顺序）。
    ///
    /// `by_id` 只收录 id 为字符串的对象条目，因此非字符串 id / 非对象原始值不会出现在
    /// 结果里。线性扫描 `by_id`，复杂度 O(条目数)。
    /// TS: session-manager.ts#SessionManager.getChildren
    pub fn get_children(&self, parent_id: &str) -> Vec<SessionEntry> {
        self.by_id
            .values()
            .filter(|entry| entry.parent_id() == Some(parent_id))
            .cloned()
            .collect()
    }

    /// `getLabel(id)`。
    ///
    /// 值来自最后一条真值 `label` 条目；索引阶段会把非字符串 label 按 JS `String(value)`
    /// 转成字符串，因此这里总是 `&str`。
    /// TS: session-manager.ts#SessionManager.getLabel
    pub fn get_label(&self, id: &str) -> Option<&str> {
        self.labels_by_id.get(id).map(String::as_str)
    }

    /// `getBranch(fromId?)`。
    ///
    /// 从 `from_id`（缺省为当前 leaf）沿 `parentId` 回溯到根，返回 root→leaf 顺序的
    /// **克隆**；起点不存在或为空串时返回空 `Vec`。包含 label/custom 等所有条目类型
    /// （header 不在 `by_id` 中），父链断开或出现重复 id 时停止。
    /// TS: session-manager.ts#SessionManager.getBranch
    pub fn get_branch(&self, from_id: Option<&str>) -> Vec<SessionEntry> {
        let mut path: Vec<_> = self.walk_branch(from_id).cloned().collect();
        path.reverse();
        path
    }

    /// Share the current branch across readers until the history or leaf changes.
    pub fn current_branch_shared(&self) -> std::sync::Arc<[SessionEntry]> {
        let mut cache = self
            .active_branch_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let branch = &mut cache.get_or_insert_default().entries;
        std::sync::Arc::clone(branch.get_or_insert_with(|| self.get_branch(None).into()))
    }

    /// Share a request snapshot until the next write. When all request readers
    /// have released it, a plain message append can grow the same allocation.
    pub fn current_request_branch(&self) -> std::sync::Arc<Vec<SessionEntry>> {
        let mut cache = self
            .active_branch_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let branch = &mut cache.get_or_insert_default().request_entries;
        std::sync::Arc::clone(
            branch.get_or_insert_with(|| std::sync::Arc::new(self.get_branch(None))),
        )
    }

    /// Borrow the custom entries in `get_branch(None)` order, without copying the transcript.
    /// The first reader after a branch change indexes their IDs. Subsequent readers visit
    /// only custom entries, even when a long sequence of tool messages follows them.
    pub fn current_branch_custom_entries(&self) -> impl DoubleEndedIterator<Item = &SessionEntry> {
        let ids = {
            let mut cache = self
                .active_branch_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let custom_ids = &mut cache.get_or_insert_default().custom_ids;
            std::sync::Arc::clone(custom_ids.get_or_insert_with(|| {
                self.walk_branch(None)
                    .filter(|entry| matches!(entry, SessionEntry::Custom(_)))
                    .map(|entry| entry.id().to_owned())
                    .collect()
            }))
        };
        (0..ids.len()).rev().map(move |i| &self.by_id[&ids[i]])
    }

    fn walk_branch<'a>(
        &'a self,
        from_id: Option<&str>,
    ) -> impl Iterator<Item = &'a SessionEntry> + use<'a> {
        let leaf = from_id
            .or_else(|| self.leaf_id_string())
            .filter(|id| !id.is_empty())
            .and_then(|id| self.by_id.get(id));
        walk_parent_chain(leaf, &self.by_id)
    }

    /// Identity of the latest user message on this branch. Tool-only steps
    /// keep the same identity without copying the conversation.
    pub fn last_user_entry_id(&self) -> Option<&str> {
        self.walk_branch(None)
            .find(|entry| entry.message().is_some_and(|m| m.role() == "user"))
            .map(|entry| entry.id())
    }

    /// 分支上最近一条 assistant 消息的 prompt token 总数。
    ///
    /// 与 `get_branch(None)` 后倒序查找结果相同，但只沿 `by_id` 的 parent 链回溯、
    /// 不克隆任何条目；cache-warmer 的 `status()` 每次查询都会调用它。
    pub fn last_prompt_tokens(&self) -> u64 {
        for entry in self.walk_branch(None) {
            if let SessionEntry::Message(message_entry) = entry
                && let Some(message) = message_entry.message.as_assistant()
            {
                return message.usage.input + message.usage.cache_read + message.usage.cache_write;
            }
        }
        0
    }

    /// 分支条目的原始 JSON（`serializeSessionBranch` 展开 `{ ...entry }` 用）。
    ///
    /// TS 的 `getBranch()` 返回的是 `JSON.parse` 得到的对象引用；导出时未知字段与键序
    /// 逐字保留。这里返回与 [`SessionManager::get_branch`] 相同路径的原始值。
    /// TS: session-manager.ts#SessionManager.getBranch
    pub fn get_branch_json(&self, from_id: Option<&str>) -> Vec<JsonValue> {
        let mut raw_by_id: IndexMap<&str, &StoredFileEntry> = IndexMap::new();
        for stored in &self.file_entries {
            if stored.kind() == "session" {
                continue;
            }
            // 同 id 后者覆盖（与 `byId.set` 一致）。
            raw_by_id.insert(stored.id(), stored);
        }
        let mut path: Vec<_> = self.walk_branch(from_id).collect();
        path.reverse();
        path.into_iter()
            .map(|entry| match raw_by_id.get(entry.id()) {
                Some(stored) => stored.to_json_value(),
                None => serde_json::to_value(entry).unwrap_or(JsonValue::Null),
            })
            .collect()
    }

    /// `buildContextEntries()`。
    ///
    /// 使用当前 leaf 与 `by_id` 调用自由函数
    /// [`crate::session_manager::build_context_entries`]。leaf 的映射：`null` → 空路径；
    /// `undefined`/非字符串/空串 → 回退到最后一个条目。
    /// TS: session-manager.ts#SessionManager.buildContextEntries
    pub fn build_context_entries(&self) -> Vec<SessionEntry> {
        build_indexed_context_entries(
            || self.entries_ref().next_back(),
            self.leaf_selection(),
            &self.by_id,
        )
    }

    /// `buildSessionProjection()`。
    ///
    /// 使用当前 leaf 与 `by_id` 调用自由函数
    /// [`crate::session_manager::build_session_projection`]；这是会话运行时构造 LLM
    /// 输入的入口。
    /// TS: session-manager.ts#SessionManager.buildSessionProjection
    pub fn build_session_projection(&self) -> SessionProjection {
        (*self.build_session_projection_shared()).clone()
    }

    /// 返回共享缓存中的会话投影；未命中时构建并缓存。
    pub fn build_session_projection_shared(&self) -> std::sync::Arc<SessionProjection> {
        if let Some(cached) = self.cached_projection() {
            return cached;
        }
        let projection = std::sync::Arc::new(build_indexed_session_projection(
            || self.entries_ref().next_back(),
            self.leaf_selection(),
            &self.by_id,
        ));
        let mut cache = self
            .projection_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *cache = Some(std::sync::Arc::clone(&projection));
        projection
    }

    pub(super) fn cached_projection(&self) -> Option<std::sync::Arc<SessionProjection>> {
        self.projection_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn update_projection_after_append(&mut self, appended_message_id: Option<&str>) {
        let appended = appended_message_id.and_then(|id| self.by_id.get(id));
        let branch_cache = self
            .active_branch_cache
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // append_entry only passes a fresh message ID extending the selected leaf.
        // It cannot change the marker index. Never modify a reader's snapshot.
        if let Some(entry) = appended
            && let Some(branch) = branch_cache.as_mut()
            && let Some(entries) = branch
                .request_entries
                .as_mut()
                .and_then(std::sync::Arc::get_mut)
            && entries.last().map(SessionEntry::id) == entry.parent_id()
        {
            entries.push(entry.clone());
            branch.entries = None;
        } else {
            *branch_cache = None;
        }
        let cache = self
            .projection_cache
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = appended
            && let Some(projection) = cache.as_mut().and_then(std::sync::Arc::get_mut)
        {
            append_projected_message(projection, entry);
        } else {
            *cache = None;
        }
    }

    pub(super) fn invalidate_projection(&mut self) {
        self.update_projection_after_append(None);
    }

    /// `buildSessionContext()`。
    ///
    /// 只保留投影的 `messages` / `thinking_level` / `model` 三个字段；需要每条消息的来源
    /// 条目时用 [`SessionManager::build_session_projection`]。
    /// TS: session-manager.ts#SessionManager.buildSessionContext
    pub fn build_session_context(&self) -> SessionContext {
        let projection = self.build_session_projection();
        SessionContext {
            messages: projection.messages,
            thinking_level: projection.thinking_level,
            model: projection.model,
        }
    }

    /// `getLeafId()` 的**原始 JSON 视图**（HTML 导出用）。
    ///
    /// TS 的 `leafId` 可能是 `null`（新会话 / `branch(null)` / 显式 `id: null`）、
    /// 任意非字符串原始值（数字/布尔/对象/数组，原样写出）或 `undefined`（最后一条
    /// 条目的 `id` 缺省）；`JSON.stringify` 会把 `undefined` 的键**整个省略**。
    /// `None` 即 TS 的 `undefined`。
    /// TS: session-manager.ts#SessionManager.getLeafId
    pub fn get_leaf_id_json(&self) -> Option<JsonValue> {
        match &self.leaf_id {
            LeafPointer::Null => Some(JsonValue::Null),
            LeafPointer::Undefined => None,
            LeafPointer::Other(value) => Some(value.clone()),
            LeafPointer::Id(id) => Some(JsonValue::String(id.clone())),
        }
    }

    /// TS `this.leafId` 是具体字符串 id 时返回它（`null`/`undefined`/其它原始值 → `None`）。
    fn leaf_id_string(&self) -> Option<&str> {
        match &self.leaf_id {
            LeafPointer::Id(id) => Some(id),
            LeafPointer::Null | LeafPointer::Undefined | LeafPointer::Other(_) => None,
        }
    }

    /// TS `parentId: this.leafId` 的 typed 视图（`null`/`undefined` → `None`）。
    pub(super) fn leaf_parent_id(&self) -> Option<String> {
        self.leaf_id_string().map(str::to_string)
    }

    fn leaf_selection(&self) -> LeafId<'_> {
        // TS `buildSessionPath(entries, this.leafId)`：`null` → 空路径；`undefined`（或空串）
        // → 回退到最后一个条目。
        match &self.leaf_id {
            LeafPointer::Null => LeafId::Null,
            LeafPointer::Undefined | LeafPointer::Other(_) => LeafId::Unspecified,
            LeafPointer::Id(id) if id.is_empty() => LeafId::Unspecified,
            LeafPointer::Id(id) => LeafId::Id(id),
        }
    }

    /// 借用对象条目，跳过 header 与非对象原始值。
    fn entries_ref(&self) -> impl DoubleEndedIterator<Item = &SessionEntry> {
        self.file_entries
            .iter()
            .filter_map(|stored| match &stored.entry {
                FileEntry::Entry(entry) if entry.kind() != "session" => Some(entry),
                _ => None,
            })
    }

    /// `getHeader()`。
    ///
    /// 只返回能解析成 [`SessionHeader`] 的条目。header 行字段畸形（例如 `id` 是数字）时
    /// 该条目会落成 [`SessionEntry::Unknown`]（`kind()` 仍为 `"session"`），本方法返回
    /// `None`，而 [`SessionManager::get_header_json`] 仍能返回原始对象。
    /// TS: session-manager.ts#SessionManager.getHeader
    pub fn get_header(&self) -> Option<&SessionHeader> {
        self.file_entries
            .iter()
            .find_map(StoredFileEntry::as_header)
    }

    /// `getEntryCount()`。
    ///
    /// 等于 TS 的 `byId.size`：字符串 id 去重数 + `undefined` 键（只算一次）+ 其它非字符串
    /// 键的 SameValueZero 去重数。非对象行与缺 id 的条目只贡献 `undefined` 键，非字符串 id
    /// 的条目只贡献 `other_index_keys`，而 [`SessionManager::get_entries`] 会包含这些对象
    /// 条目、却不包含非对象值，因此两个数字没有固定的大小关系。
    /// TS: session-manager.ts#SessionManager.getEntryCount
    pub fn get_entry_count(&self) -> usize {
        // `byId.size`：字符串 id 的不同键 + 非字符串 id 的不同键（`undefined` 只算一次）。
        self.by_id.len() + usize::from(self.undefined_index_key) + self.other_index_keys.len()
    }

    /// `getEntries()`（浅拷贝；不含 header）。
    ///
    /// 只包含能表示成 [`SessionEntry`] 的对象条目：文件里的非对象原始值（数组/字符串/
    /// 数字/`true`）不会出现（TS 的 `getEntries()` 会包含它们，这是 typed 视图的能力
    /// 边界）。需要逐字保真时用 [`SessionManager::get_entries_json`]。
    /// TS: session-manager.ts#SessionManager.getEntries
    pub fn get_entries(&self) -> Vec<SessionEntry> {
        self.entries_ref().cloned().collect()
    }

    /// `getEntries()` 的**原始 JSON 视图**（HTML 导出用）。
    ///
    /// TS 的 `getEntries()` 返回 `JSON.parse` 得到的普通对象数组，导出时未知字段与键序
    /// 逐字保留（见模块文档）。typed [`SessionEntry`] 无法承载未建模字段，因此导出这类
    /// 需要逐字节一致的消费方必须用本方法。
    ///
    /// 与 TS 的过滤规则一致：只排除 `type === "session"` 的条目（header）；文件里的非对象
    /// 真值（数组/字符串/数字/`true`）保留在结果中。
    /// TS: session-manager.ts#SessionManager.getEntries
    pub fn get_entries_json(&self) -> Vec<JsonValue> {
        self.file_entries
            .iter()
            .filter(|stored| stored.kind() != "session")
            .map(StoredFileEntry::to_json_value)
            .collect()
    }

    /// `getHeader()` 的**原始 JSON 视图**（无 header 时为 `null`）。
    ///
    /// 与 [`SessionManager::get_header`] 的 typed 视图不同，这里保留未知字段与键序；
    /// `find` 语义与 TS 相同（第一个 `type === "session"` 的条目）。即使该条目无法解析成
    /// typed header，也会返回它的原始对象。
    /// TS: session-manager.ts#SessionManager.getHeader
    pub fn get_header_json(&self) -> JsonValue {
        self.file_entries
            .iter()
            .find(|stored| stored.kind() == "session")
            .map_or(JsonValue::Null, StoredFileEntry::to_json_value)
    }
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
