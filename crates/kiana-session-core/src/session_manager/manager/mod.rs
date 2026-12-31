//! Owns the session tree, branch pointer, and persistent append state.

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_ai::types::JsonValue;

use crate::session_writer_lease::SessionWriterLease;

use super::stored_entry::StoredFileEntry;
use super::{SessionEntry, SessionHeader, SessionProjection, SessionTreeNode};
use persistence::SessionFileIdentity;

mod append;
mod bound_follower;
#[doc(hidden)]
pub use bound_follower::{BoundTakeoverPlan, PreparedBoundTakeover};
mod branch;
mod construction;
mod follower;
mod index;
mod listing;
mod persistence;
mod query;
mod selection;
mod tree;

// ---------------------------------------------------------------------------
// SessionManager
// ---------------------------------------------------------------------------

/// TS `leafId: string | null` 的运行时状态。
///
/// `_buildIndex` 直接执行 `leafId = entry.id`：畸形条目（非对象行、缺 `id` 的对象）
/// 会把 leaf 变成 `undefined`，与初始的 `null` 在追加/遍历时行为不同
/// （`parentId: undefined` 会被 `JSON.stringify` 省略，而 `null` 写成 `"parentId":null`）。
///
/// TS: `session-manager.ts#SessionManager.leafId`
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum LeafPointer {
    /// 初始状态 / `resetLeaf()` / `branch(null)`：`parentId` 写为 `null`。
    #[default]
    Null,
    /// 最后一条非 header 条目的 `id` 是 `undefined`（缺省属性 / 非对象行）。
    Undefined,
    /// 最后一条非 header 条目的 `id` 是其它非字符串原始值（数字/布尔/对象/数组）。
    ///
    /// TS 的 `leafId` 原样保存该值（`getLeafId()` 返回它，导出时 `JSON.stringify`
    /// 按原类型写出）；typed 视图无法表达，除原始 JSON 视图（[`SessionManager::get_leaf_id_json`]）
    /// 外其余逻辑按 `undefined` 处理。
    Other(JsonValue),
    /// 具体条目 id。
    Id(String),
}

pub(crate) struct AppendTransactionMarker {
    len: usize,
    leaf: LeafPointer,
    leaf_selected: bool,
}

/// Marker-only readers never copy messages. The fixed-size slice is built
/// only for callers of current_branch_shared. Requests use a growable snapshot.
#[derive(Debug, Default)]
struct BranchCache {
    entries: Option<Arc<[SessionEntry]>>,
    request_entries: Option<Arc<Vec<SessionEntry>>>,
    custom_ids: Option<Arc<[String]>>,
}

/// 会话管理器。
///
/// 职责：持有会话文件的全部条目（`file_entries`）与派生索引（`by_id`、标签表、leaf
/// 指针），提供追加、投影、树遍历与分支操作。除显式调用 `set_session_file` 重新加载外，
/// 读取都基于内存副本。普通条目走 `persist_last_entry`，迁移和分支切分走
/// `rewrite_file`，分支选择会原子发布完整的新记录。
///
/// 并发：持久化写路径必须先持有 [`SessionWriterLease`]（见 `ensure_writer_lease`）。
/// lease 是进程内共享、跨进程独占的；进程内同一 lease 的写入由 `SessionWriterLease::lock`
/// 串行化。读取路径不取 lease。
///
/// 不变量（正常加载的持久化会话）：
/// - `file_entries` 的顺序与文件行序一致，header 是首个 `type:"session"` 的条目；
/// - `by_id` 只含 id 为字符串的条目，同 id 后者覆盖前者；非字符串 id 由
///   `other_index_keys` / `undefined_index_key` 单独计数（供 `get_entry_count`）；
/// - `leaf_id` 由最后一条非 header 记录重建：普通条目推进到自身，分支选择记录指向
///   其所选的父条目；
/// - `persist == false` 时 `session_file` 为 `None`，所有写盘函数都是 no-op。
///
/// 并发：`append_*` / `branch*` 需要 `&mut self`；跨线程共享由持有它的
/// 上层加锁（例如会话运行时用 `Mutex<SessionManager>`），只读者可用
/// [`ReadonlySessionManager`] 的 `&self` 视图。只读投影缓存内部用 `Mutex` 保护。
/// 追加消息时扩展未借出的投影，其余写入让缓存失效。
///
/// TS: `session-manager.ts#SessionManager`
#[derive(Debug)]
pub struct SessionManager {
    session_id: String,
    session_file: Option<String>,
    session_dir: String,
    cwd: String,
    persist: bool,
    flushed: bool,
    file_entries: Vec<StoredFileEntry>,
    by_id: IndexMap<String, SessionEntry>,
    /// TS 的 `byId` 里 id 不是字符串的条目（Map 以原始值为键）。字符串查询取不到，
    /// 但 `getEntryCount()` 要计入这些不同键的数量。
    other_index_keys: Vec<JsonValue>,
    /// `byId` 是否含有以 `undefined` 为键的条目（非对象行 / 缺 `id` 的对象）。
    undefined_index_key: bool,
    labels_by_id: IndexMap<String, String>,
    /// TS `labelTimestampsById: Map<string, unknown>`：`None` 表示值为 `undefined`
    /// （键存在但来源条目没有 `timestamp`），其余保留原始 JSON 值。
    label_timestamps_by_id: IndexMap<String, Option<JsonValue>>,
    leaf_id: LeafPointer,
    /// A local branch/reset stays selected when another handle appends first.
    leaf_selected: bool,
    /// 当前持有的 writer lease；切换会话文件/新建会话时清空。
    writer_lease: Option<SessionWriterLease>,
    /// 加载/上次写入时观察到的文件身份；`None` 表示尚未观察。
    file_identity: Option<SessionFileIdentity>,
    selected_snapshot: Option<super::SessionFileSnapshot>,
    selected_digest: Option<[u8; 32]>,
    /// 只读跟随：不取 writer lease，不迁移或重写文件，写操作返回 [`super::SessionManagerError::ReadOnly`]。
    read_only: bool,
    /// One-shot host intent, never persisted or copied to another manager.
    startup_bound_takeover: bool,
    /// 只读打开时发现文件是旧版本，接手后需要备份并迁移重写。
    needs_migration: bool,
    /// 最近一次构建的会话投影。结构变化或仍有借用的快照需要重新构建。
    projection_cache: Mutex<Option<Arc<SessionProjection>>>,
    active_branch_cache: Mutex<Option<BranchCache>>,
}

impl Clone for SessionManager {
    /// 复制内存视图及其对应的磁盘身份，不复制 lease。
    ///
    /// 克隆体第一次写入时必须重新 `ensure_writer_lease` 并观察磁盘，避免两个克隆共享
    /// 同一份过期快照后互相覆盖。
    fn clone(&self) -> Self {
        Self {
            session_id: self.session_id.clone(),
            session_file: self.session_file.clone(),
            session_dir: self.session_dir.clone(),
            cwd: self.cwd.clone(),
            persist: self.persist,
            flushed: self.flushed,
            file_entries: self.file_entries.clone(),
            by_id: self.by_id.clone(),
            other_index_keys: self.other_index_keys.clone(),
            undefined_index_key: self.undefined_index_key,
            labels_by_id: self.labels_by_id.clone(),
            label_timestamps_by_id: self.label_timestamps_by_id.clone(),
            leaf_id: self.leaf_id.clone(),
            leaf_selected: self.leaf_selected,
            writer_lease: None,
            file_identity: self.file_identity.clone(),
            selected_snapshot: self.selected_snapshot.clone(),
            selected_digest: self.selected_digest,
            read_only: self.read_only,
            startup_bound_takeover: false,
            needs_migration: self.needs_migration,
            projection_cache: Mutex::new(self.cached_projection()),
            active_branch_cache: Mutex::new(None),
        }
    }
}

/// 只读会话管理器视图（扩展上下文与压缩单元使用）。
///
/// 所有方法只借用 `&self`：返回引用时生命周期绑定到实现者，返回 `Vec`/投影时是克隆
/// 快照。实现者必须 `Send + Sync`（扩展 runner 会跨线程/跨任务持有它）。仓库内的实现
/// 包括 [`SessionManager`] 与扩展侧的包装/测试 fake；本 trait 是二者之间的最小读接口。
///
/// TS: `session-manager.ts#ReadonlySessionManager`
pub trait ReadonlySessionManager: Send + Sync {
    /// `getCwd()`。
    fn get_cwd(&self) -> &str;
    /// `getSessionDir()`。
    fn get_session_dir(&self) -> &str;
    /// `getSessionId()`。
    fn get_session_id(&self) -> &str;
    /// `getSessionFile()`。
    fn get_session_file(&self) -> Option<&str>;
    /// `getLeafId()`。
    fn get_leaf_id(&self) -> Option<&str>;
    /// `getLeafEntry()`。
    fn get_leaf_entry(&self) -> Option<&SessionEntry>;
    /// `getEntry(id)`。
    fn get_entry(&self, id: &str) -> Option<&SessionEntry>;
    /// `getLabel(id)`。
    fn get_label(&self, id: &str) -> Option<&str>;
    /// `getBranch(fromId?)`。
    fn get_branch(&self, from_id: Option<&str>) -> Vec<SessionEntry>;
    /// `buildContextEntries()`。
    fn build_context_entries(&self) -> Vec<SessionEntry>;
    /// `buildSessionProjection()`。
    fn build_session_projection(&self) -> SessionProjection;
    /// 与 [`Self::build_session_projection`] 相同，但允许实现共享缓存以避免整份复制。
    fn build_session_projection_shared(&self) -> Arc<SessionProjection> {
        Arc::new(self.build_session_projection())
    }
    /// `getHeader()`。
    fn get_header(&self) -> Option<&SessionHeader>;
    /// `getEntries()`。
    fn get_entries(&self) -> Vec<SessionEntry>;
    /// `getTree()`。
    fn get_tree(&self) -> Vec<SessionTreeNode>;
    /// `getSessionName()`。
    fn get_session_name(&self) -> Option<String>;
}

impl ReadonlySessionManager for SessionManager {
    fn get_cwd(&self) -> &str {
        SessionManager::get_cwd(self)
    }
    fn get_session_dir(&self) -> &str {
        SessionManager::get_session_dir(self)
    }
    fn get_session_id(&self) -> &str {
        SessionManager::get_session_id(self)
    }
    fn get_session_file(&self) -> Option<&str> {
        SessionManager::get_session_file(self)
    }
    fn get_leaf_id(&self) -> Option<&str> {
        SessionManager::get_leaf_id(self)
    }
    fn get_leaf_entry(&self) -> Option<&SessionEntry> {
        SessionManager::get_leaf_entry(self)
    }
    fn get_entry(&self, id: &str) -> Option<&SessionEntry> {
        SessionManager::get_entry(self, id)
    }
    fn get_label(&self, id: &str) -> Option<&str> {
        SessionManager::get_label(self, id)
    }
    fn get_branch(&self, from_id: Option<&str>) -> Vec<SessionEntry> {
        SessionManager::get_branch(self, from_id)
    }
    fn build_context_entries(&self) -> Vec<SessionEntry> {
        SessionManager::build_context_entries(self)
    }
    fn build_session_projection(&self) -> SessionProjection {
        SessionManager::build_session_projection(self)
    }
    fn build_session_projection_shared(&self) -> Arc<SessionProjection> {
        SessionManager::build_session_projection_shared(self)
    }
    fn get_header(&self) -> Option<&SessionHeader> {
        SessionManager::get_header(self)
    }
    fn get_entries(&self) -> Vec<SessionEntry> {
        SessionManager::get_entries(self)
    }
    fn get_tree(&self) -> Vec<SessionTreeNode> {
        SessionManager::get_tree(self)
    }
    fn get_session_name(&self) -> Option<String> {
        SessionManager::get_session_name(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_agent_core::AgentMessage;
    use kiana_ai::types::{AssistantMessage, Message};

    #[test]
    fn marker_queries_reuse_ids_without_materializing_the_transcript() {
        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        manager.append_custom_entry("marker", None).unwrap();
        let cached_ids = || {
            assert_eq!(manager.current_branch_custom_entries().count(), 1);
            let cache = manager.active_branch_cache.lock().unwrap();
            let branch = cache.as_ref().unwrap();
            assert!(branch.entries.is_none());
            assert!(branch.request_entries.is_none());
            Arc::clone(branch.custom_ids.as_ref().unwrap())
        };
        assert!(Arc::ptr_eq(&cached_ids(), &cached_ids()));
        let full = manager.current_branch_shared();
        assert_eq!(manager.current_branch_custom_entries().count(), 1);
        assert!(Arc::ptr_eq(&full, &manager.current_branch_shared()));
        drop(manager.build_session_projection_shared());
        manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                AssistantMessage::default(),
            )))
            .unwrap();
        assert!(manager.active_branch_cache.lock().unwrap().is_none());
        assert_eq!(manager.current_branch_shared().len(), 2);
        assert_eq!(manager.current_branch_custom_entries().count(), 1);
    }

    fn reply(timestamp: i64) -> AgentMessage {
        AgentMessage::Standard(Message::Assistant(AssistantMessage {
            timestamp,
            ..AssistantMessage::default()
        }))
    }

    #[test]
    fn appending_messages_extends_an_unretained_request_branch() {
        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        manager.append_custom_entry("marker", None).unwrap();
        manager.append_message(reply(1)).unwrap();
        let fixed = manager.current_branch_shared();
        let initial = manager.current_request_branch();
        assert_eq!(initial.as_slice(), fixed.as_ref());
        assert!(Arc::ptr_eq(&initial, &manager.current_request_branch()));
        let address = Arc::as_ptr(&initial);
        drop(initial);
        assert_eq!(manager.current_branch_custom_entries().count(), 1);
        let ids = {
            let cache = manager.active_branch_cache.lock().unwrap();
            Arc::clone(cache.as_ref().unwrap().custom_ids.as_ref().unwrap())
        };

        for timestamp in 2..=32 {
            manager.append_message(reply(timestamp)).unwrap();
        }
        {
            let cache = manager.active_branch_cache.lock().unwrap();
            let branch = cache
                .as_ref()
                .expect("message appends must keep the branch");
            assert_eq!(
                address,
                Arc::as_ptr(branch.request_entries.as_ref().unwrap())
            );
            assert!(Arc::ptr_eq(&ids, branch.custom_ids.as_ref().unwrap()));
            assert!(branch.entries.is_none());
        }
        assert_eq!(fixed.len(), 2);
        let expected = manager.get_branch(None);
        assert_eq!(manager.current_request_branch().as_slice(), expected);
        assert_eq!(manager.current_branch_shared().as_ref(), expected);
    }

    #[test]
    fn retained_and_revised_request_branches_follow_the_selected_history() {
        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        let check = |manager: &SessionManager| {
            assert_eq!(
                manager.current_request_branch().as_slice(),
                manager.get_branch(None)
            );
        };
        check(&manager);
        let first = manager.append_message(reply(1)).unwrap();
        let saved = manager.current_request_branch();
        let history = manager.get_branch(None);
        let second = manager.append_message(reply(2)).unwrap();
        check(&manager);
        assert_eq!(saved.as_slice(), history);
        manager.replace_message(&first, reply(3)).unwrap();
        check(&manager);
        assert_eq!(saved.as_slice(), history);
        manager.branch(&first).unwrap();
        check(&manager);
        let mut fork = manager.clone();
        fork.branch(&second).unwrap();
        check(&fork);
        manager.append_custom_entry("new-marker", None).unwrap();
        check(&manager);
        assert_eq!(manager.current_branch_custom_entries().count(), 1);
        check(&fork);
        manager.reset_leaf();
        check(&manager);
        assert!(manager.current_request_branch().is_empty());
        assert_eq!(saved.as_slice(), history);
    }

    #[test]
    fn rollback_discards_incremental_request_entries() {
        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        manager.append_message(reply(1)).unwrap();
        let marker = manager.append_transaction_marker();
        let expected = manager.get_branch(None);
        drop(manager.current_request_branch());
        let id = manager.append_message(reply(2)).unwrap();
        assert_eq!(manager.current_request_branch().len(), 2);
        manager.rollback_append_transaction(marker, &[id]).unwrap();
        assert_eq!(manager.current_request_branch().as_slice(), expected);
        manager.append_message(reply(3)).unwrap();
        assert_eq!(
            manager.current_request_branch().as_slice(),
            manager.get_branch(None)
        );
    }
}
