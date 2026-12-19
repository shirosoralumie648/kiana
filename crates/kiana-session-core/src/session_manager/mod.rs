//! 会话数据层：JSONL 存储、树结构、分支、投影与发现。
//!
//! 会话文件是 append-only 树：每个条目有 `id` / `parentId` 形成树，`leaf` 指针标记当前
//! 位置。为使旧会话能在续写后仍被现有读端处理，新条目保留 `JSON.stringify(entry)`
//! 的字段顺序、数字表示和省略 `undefined` 键的规则。
//!
//! - 通过 append API 新建的条目：typed 视图（固定字段顺序的 serde 结构体）经
//!   [`entry_json_string`]（`serde_json::to_value` + `kiana_json` 的 JS 语义 `stringify`）写出。
//! - 从文件加载的条目：保留 `JSON.parse` 得到的原始对象（`StoredFileEntry::raw`），
//!   `_rewriteFile` / fork / 分支 / 导出都逐字回放——未知字段、未知条目类型与键序不会丢失。
//!
//! 解析侧刻意宽松：`JSON.parse` 不校验字段，未知条目类型保留原始对象
//! （[`SessionEntry::Unknown`]），读取时 `content: null` 在投影阶段归一化。
//!
//! # 设计原因：为什么同时保留 typed 视图与原始对象
//! 同一会话文件可由不同版本的客户端读取、续写和导出，未识别的条目也需要可往返：
//! - 读：`JSON.parse` 不校验字段。本文件用 `kiana_json::js_parse` 复刻 V8 的接受范围，
//!   并用一组 `deserialize_lenient_*` 把类型错误降级为字段级默认值；只有条目根本无法建成
//!   typed 视图（如 `message` 不是对象）时才退化为
//!   [`crate::session_manager::SessionEntry::Unknown`]。
//! - 写：从文件加载的条目把原始对象保存在 `StoredFileEntry::raw`，任何“读入再写出”的路径
//!   （迁移、`fork_from`、`create_branched_session`、导出）都优先逐字回放它；没有 `raw`
//!   的条目（append API 新建、`new_session` 生成的 header）才走 serde，再经
//!   `kiana_agent_core::wire_keys` 还原 TS 对象字面量的键序。
//!
//! 保留 `raw` 让未知字段和原有字段顺序继续出现在重写后的会话文件中。
//!
//! # 一次典型的读路径
//! 1. `SessionManager::open` / `fork_from` 调 `load_stored_entries_from_file`：流式读取、
//!    增量 UTF-8 解码、按 `\n` 切行、逐行解析；
//! 2. 首个成功解析且为真值的条目必须是合法 header（`type == "session"` 且字段能反序列化），
//!    否则该文件不是会话文件（`set_session_file` 对非空文件返回 `InvalidSessionFile`）；
//! 3. `load_entries` 按 header 的 `version` 依次跑 v1→v2、v2→v3 迁移；发生迁移时先备份
//!    原文件（同目录 `<session>.bak-<UTC 时间戳>`，失败则中止），再 `rewrite_file` 覆盖原文件；
//! 4. `build_index` 重建 `by_id`、标签表与 leaf 指针，之后的读取全部走内存。
//!
//! # 一次典型的写路径
//! 1. `new_session` 只生成 id / 时间戳 / 文件名并重置内存状态，**不创建文件**；
//! 2. `append_*` → `append_entry`：把条目 push 进 `file_entries`、更新 `by_id` 与 leaf，
//!    再调 `persist_last_entry`；
//! 3. 普通追加首次落盘要求已有 user/assistant 消息（`has_conversation`），用 `create_new` 一次写出
//!    全部条目；之后每次只以追加模式写最后一条。这样只有 setup 条目（模型、thinking
//!    level）的会话不会留下文件，而首个 user 消息即使没有得到回复也会被保存。
//!
//! # 边界与注意事项
//! - `in_memory` 实例的 `session_file` 为 `None`，所有写盘函数都是 no-op；`create` 在拿到
//!   第一个 user/assistant 消息前通常不产生文件。Work 通过 `persist_work_owner` 显式保存
//!   归属会话，保证尚无对话时也能定位后续工作记录。
//! - `by_id` 只收录字符串 id；非字符串 id 仍留在 `file_entries` 并影响 `get_entry_count()`
//!   与 leaf 指针（见 `LeafPointer` 的几种异常状态）。
//! - 字节敏感消费方（HTML 导出等）必须用原始 JSON 视图
//!   [`crate::session_manager::SessionManager::get_entries_json`] /
//!   `get_header_json` / `get_branch_json` / `get_leaf_id_json`；typed 视图会丢弃未建模字段。
//! - 路径参数经 `kiana_core::paths` 的 `normalize_path` 或 `resolve_path` 归一化；需要以
//!   cwd 为基准绝对化时使用 `resolve_path`（本文件封装为 `resolve_path_default`）。
//! - 带显式 `map_err` 的 fs 调用点（追加/排他创建文件的 `open`、目录创建的 `mkdir`、
//!   `File::create` 重写等）用本文件的 `node_fs_error` 重建为 Node 风格
//!   （如 `ENOENT: no such file or directory, open '...'`）；没有显式映射、经 `?` 传播的
//!   读取/写入/stat 错误则原样包装为 `SessionManagerError::Io`，保留 Rust 原始
//!   `io::Error` 文案。CLI 会把错误的 `Display` 原样打印给用户。
//!
//! # 阅读顺序
//! 常量与错误 → 条目结构体（`SessionEntry` / `FileEntry`）→ 解析与迁移 →
//! `SessionManager` 的构造/追加/投影/树遍历 → 会话发现（`list*`）。

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicUsize;

#[cfg(not(target_arch = "wasm32"))]
mod discovery;
#[cfg(not(target_arch = "wasm32"))]
mod doctor;
mod entry;
mod entry_ids;
mod entry_types;
mod error;
#[cfg(not(target_arch = "wasm32"))]
mod file_backup;
mod js;
#[cfg(not(target_arch = "wasm32"))]
mod jsonl;
#[cfg(not(target_arch = "wasm32"))]
mod listing;
#[cfg(not(target_arch = "wasm32"))]
mod listing_info;
#[cfg(not(target_arch = "wasm32"))]
mod manager;
mod migration;
#[cfg(not(target_arch = "wasm32"))]
mod paths;
mod projection;
mod projection_messages;
#[cfg(not(target_arch = "wasm32"))]
mod stored_entry;

#[cfg(not(target_arch = "wasm32"))]
pub use discovery::{
    find_most_recent_session, get_default_session_dir, get_default_session_dir_path,
};
#[cfg(not(target_arch = "wasm32"))]
pub use doctor::{
    SessionDoctorReport, SessionFileDiagnosis, SessionFileHealth, SessionRepairOutcome,
    SessionRepairStrategy, diagnose_session_dir, diagnose_session_file, repair_session_file,
};
pub use entry::{FileEntry, SessionEntry, entry_json_string};
pub use entry_ids::{assert_valid_session_id, create_session_id};
pub use entry_types::{
    BranchSummaryEntry, BranchSummaryType, CompactionEntry, CompactionType, ContextEditEntry,
    ContextEditReplacement, ContextEditType, CustomEntry, CustomEntryType, CustomMessageEntry,
    CustomMessageType, LabelEntry, LabelType, ModelChangeEntry, ModelChangeType, NewSessionOptions,
    SessionHeader, SessionInfoEntry, SessionInfoType, SessionMessageEntry, SessionMessageType,
    SessionTypeMarker, ThinkingLevelChangeEntry, ThinkingLevelChangeType, UsageEntry,
    UsageEntryType,
};
pub use error::{SessionListError, SessionManagerError};
#[cfg(not(target_arch = "wasm32"))]
use error::{node_fs_error, throw_if_aborted};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use js::js_trim;
pub(crate) use js::{
    js_date_constructor_time, js_to_string, js_truthy, json_object_from_value, json_stringify_js,
    to_serde_map,
};
#[cfg(not(target_arch = "wasm32"))]
pub use jsonl::{load_entries_from_file, parse_session_entries};
#[cfg(not(target_arch = "wasm32"))]
pub use listing::SessionListProgress;
#[cfg(not(target_arch = "wasm32"))]
pub use listing_info::SessionInfo;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use manager::{AppendTransactionMarker, LeafPointer};
#[cfg(not(target_arch = "wasm32"))]
pub use manager::{ReadonlySessionManager, SessionManager};
pub use migration::migrate_session_entries;
pub(crate) use projection::json_field_string;
pub use projection::{
    LeafId, ModelRef, ProjectedSessionEntry, SessionContext, SessionProjection, SessionTreeNode,
    build_context_entries, build_session_context, build_session_projection,
    get_latest_compaction_entry,
};
pub use projection_messages::session_entry_to_context_messages;

/// 当前会话文件版本。
///
/// 版本史：v1 没有 id/parentId 树结构；v2 补齐 id/parentId 并把 `firstKeptEntryIndex`
/// 换成 id；v3 把 `hookMessage` role 改名为 `custom`。`header.version >= 3` 的文件不再
/// 迁移（见 `migrate_stored_to_current_version`）。
///
/// TS: `session-manager.ts#CURRENT_SESSION_VERSION`
pub const CURRENT_SESSION_VERSION: f64 = 3.0;

/// `SessionEntryBase.type` 的取值集合（TS 是 string；Rust 侧保留开放字符串语义）。
///
/// 这里只是已知类型的清单，不代表校验：解析与比较都以原始字符串为准，未知值仍可往返。
/// TS: session-manager.ts#SESSIONENTRYTYPES
pub const SESSION_ENTRY_TYPES: &[&str] = &[
    "message",
    "thinking_level_change",
    "model_change",
    "usage",
    "compaction",
    "branch_summary",
    "custom",
    "custom_message",
    "context_edit",
    "label",
    "session_info",
];

#[cfg(not(target_arch = "wasm32"))]
const SESSION_READ_BUFFER_SIZE: usize = 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const SESSION_HEADER_READ_BUFFER_SIZE: usize = 4096;
/// 同步头部扫描的上限（允许 cwd 与自定义元数据很大）。
///
/// TS: `session-manager.ts#MAX_SESSION_HEADER_SCAN_BYTES`
pub const MAX_SESSION_HEADER_SCAN_BYTES: usize = 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
const MAX_CONCURRENT_SESSION_INFO_LOADS: usize = 10;
#[cfg(not(target_arch = "wasm32"))]
const MAX_CONCURRENT_SESSION_DISCOVERY_LOADS: usize = 64;
/// 迁移备份保留数量：新建备份后只保留最近这么多个 `.bak-*` 文件，更旧的删除。
#[cfg(not(target_arch = "wasm32"))]
const MAX_SESSION_FILE_BACKUPS: usize = 5;
/// 原子写盘用的临时文件序号（同一进程内避免并发创建同名临时文件）。
#[cfg(not(target_arch = "wasm32"))]
static NEXT_SESSION_TEMP_FILE: AtomicUsize = AtomicUsize::new(0);
#[cfg(not(target_arch = "wasm32"))]
const CURRENT_SESSION_LIST_PUBLISH_INTERVAL: u64 = 10;
#[cfg(not(target_arch = "wasm32"))]
const ALL_SESSION_LIST_PUBLISH_INTERVAL: u64 = 100;

/// 会话列表调用的测试探针（**test hook, not public API**）。
///
/// `session-id-readonly.test.ts` 用 `vi.spyOn(SessionManager, "list")` 断言“按精确 ID
/// 查找”不会构建完整会话列表；Rust 的静态方法没有注入点，`kiana-coding-agent` 的回归测试
/// 改为在调用前后比较计数，确保 `list`/`list_all` 没有被调用。
#[doc(hidden)]
pub mod listing_call_probe {
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `SessionManager::list` 的调用次数。
    pub static LIST: AtomicUsize = AtomicUsize::new(0);
    /// `SessionManager::list_all` / `list_all_in` 的调用次数。
    pub static LIST_ALL: AtomicUsize = AtomicUsize::new(0);

    /// 当前计数（`list`, `list_all`）。
    pub fn counts() -> (usize, usize) {
        (LIST.load(Ordering::SeqCst), LIST_ALL.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests;
