//! 记忆子系统的错误契约。
//!
//! 所有可失败入口返回 [`MemoryError`]。错误按「调用方该做什么」分组：
//!
//! - **输入错误**（[`MemoryError::InvalidField`]、[`MemoryError::MissingField`]、
//!   [`MemoryError::EntryExists`]、[`MemoryError::EntryNotFound`]、
//!   [`MemoryError::AmbiguousMatch`]、[`MemoryError::NoMatch`]、
//!   [`MemoryError::RepeatedPatch`]）：调用方改参数后重试；不会留下任何磁盘副作用。
//! - **并发/一致性**（[`MemoryError::RevisionConflict`]、[`MemoryError::LockTimeout`]、
//!   [`MemoryError::PinnedEntryChanged`]）：重新读取后重试；
//!   [`MemoryError::LockTimeout`] 表示另一个进程持有写锁，本次没有写入。
//! - **外部破坏**（[`MemoryError::CorruptIndex`]、[`MemoryError::CorruptEntry`]、
//!   [`MemoryError::UnsupportedFormat`]）：磁盘上的文件无法被本版本往返解析。实现会先
//!   备份为 `.bak` 再拒绝覆盖；调用方需要人工修复。
//! - **预算**（[`MemoryError::BudgetExceeded`]、[`MemoryError::DailyBudgetExhausted`]）：
//!   清理旧条目或等第二天。
//! - **治理**（[`MemoryError::PermissionDenied`]、[`MemoryError::StagedApprovalNotFound`]）：
//!   写被权限层或审批状态拒绝；记忆内容不会被修改。
//! - **后台任务**（[`MemoryError::ExtractionDisabled`]、[`MemoryError::LeaseBusy`]、
//!   [`MemoryError::RetryExhausted`]）：抽取是可选的，这些错误/跳过状态不应
//!   阻断前台对话。

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::presentation::{byte_size, extraction_lease_message};
use crate::service::now_millis;

/// 记忆子系统的统一错误类型。
#[derive(Debug, Error)]
pub enum MemoryError {
    /// 文件系统错误（附带出错路径）。
    #[error(
        "Memory could not access {path}: {source}. Check the path and its permissions, then retry."
    )]
    Io {
        /// 出错路径。
        path: PathBuf,
        /// 底层错误。
        #[source]
        source: std::io::Error,
    },

    /// 条目字段级校验失败；`entry` 是条目标识（name 或 id），`field` 用点号表示层级
    /// （如 `body.why`）。
    #[error(
        "Memory entry `{entry}` has invalid field `{field}`: {message}. Correct the field and retry."
    )]
    InvalidField {
        /// 条目标识。
        entry: String,
        /// 字段路径。
        field: &'static str,
        /// 说明。
        message: String,
    },

    /// feedback/project 条目缺少必需字段（`body.why` / `body.how_to_apply`）。
    #[error(
        "Memory entry `{entry}` is missing required field `{field}`. {}",
        missing_field_hint(field)
    )]
    MissingField {
        /// 条目标识。
        entry: String,
        /// 字段路径。
        field: &'static str,
    },

    /// 同名/同 id 条目已存在。
    #[error(
        "Memory entry `{0}` already exists. Edit the existing entry or choose a different name."
    )]
    EntryExists(String),

    /// 条目不存在。
    #[error(
        "Memory entry `{0}` was not found. Run `kiana memory list` to check the entry ID and scope."
    )]
    EntryNotFound(String),

    /// `old_text` 命中多个条目，调用方必须提供更精确的文本。
    #[error(
        "The text to replace matches {matches} memory entries. Specify an entry ID or include more surrounding text."
    )]
    AmbiguousMatch {
        /// 调用方提供的文本。
        old_text: String,
        /// 命中数量。
        matches: usize,
    },

    /// `old_text` 在目标条目中不存在。
    #[error(
        "The text to replace was not found in memory entry `{entry}`. Open the entry with `kiana memory show {entry}` and copy the current text."
    )]
    NoMatch {
        /// 条目 id。
        entry: String,
        /// 调用方提供的文本。
        old_text: String,
    },

    /// patch 的旧片段在条目中出现多次。
    #[error(
        "The text to replace occurs {occurrences} times in memory entry `{entry}`. Include surrounding text to identify one occurrence."
    )]
    RepeatedPatch {
        /// 条目 id。
        entry: String,
        /// 出现次数。
        occurrences: usize,
    },

    /// 索引文件无法往返解析；`backup` 是写前快照（若备份也失败则为 `None`）。
    #[error(
        "The memory index at {path} is unreadable: {message}.{} Run `kiana memory rebuild` to regenerate it.", backup_note(backup.as_deref())
    )]
    CorruptIndex {
        /// 索引路径。
        path: PathBuf,
        /// 解析错误。
        message: String,
        /// `.bak` 路径。
        backup: Option<PathBuf>,
    },

    /// 主题文件无法往返解析；写前快照在 `backup`。
    #[error(
        "The memory file at {path} is unreadable: {message}.{} Open the file to fix its entry format, then retry.", backup_note(backup.as_deref())
    )]
    CorruptEntry {
        /// 主题文件路径。
        path: PathBuf,
        /// 解析错误。
        message: String,
        /// `.bak` 路径。
        backup: Option<PathBuf>,
    },

    /// 期望的 revision 与磁盘上的 revision 不一致（乐观并发控制）。
    #[error(
        "Memory changed since it was read (revision {expected} to {actual}). Reload the entry or list, then retry your change."
    )]
    RevisionConflict {
        /// 调用方读取到的 revision。
        expected: u64,
        /// 当前磁盘上的 revision。
        actual: u64,
    },

    /// 获取跨进程写锁超时；本次没有写入任何字节。
    #[error(
        "memory lock timed out after {waited_ms} ms at {path}. Another process may be writing. Retry when it finishes."
    )]
    LockTimeout {
        /// 锁文件路径。
        path: PathBuf,
        /// 已等待毫秒数。
        waited_ms: u64,
    },

    /// 批次会让记忆总量超过字节预算。
    #[error("The write would use {}, over the {} memory limit by {}. Run `kiana memory list` to find entries to prune or raise `memory.limits.maxTotalBytes`.", byte_size(*used), byte_size(*limit), byte_size(*extra))]
    BudgetExceeded {
        /// 拟提交的记忆总字节数。
        used: u64,
        /// 预算上限。
        limit: u64,
        /// 拟提交的总字节数超出预算的部分。
        extra: u64,
    },

    /// 记忆写入被权限层拒绝。
    #[error("memory write denied: {reason}")]
    PermissionDenied {
        /// 拒绝原因（脱敏后的文本）。
        reason: String,
    },

    /// 审批阶段 pin 的条目字节已经变化（TOCTOU）；拒绝按新内容应用，且不写盘。
    #[error(
        "Memory entry `{entry}` changed while the write was awaiting approval. Review the latest version and submit the change again."
    )]
    PinnedEntryChanged {
        /// 条目 id。
        entry: String,
    },

    /// 审批凭据不存在（已应用或从未创建）。
    #[error(
        "Memory approval `{0}` is no longer available. Submit the change again if it is still needed."
    )]
    StagedApprovalNotFound(String),

    /// 磁盘上的格式版本高于本实现支持的版本。
    #[error(
        "Memory at {path} uses unsupported format version {version}. Open it with a Kiana version that supports this format."
    )]
    UnsupportedFormat {
        /// 文件路径。
        path: PathBuf,
        /// 文件里的版本。
        version: u32,
    },

    /// 自动记忆抽取未获当前配置许可。
    #[error(
        "Automatic memory extraction is off. Set `memory.autoExtract` to `true` in settings or set `KIANA_MEMORY_AUTO_EXTRACT=1` to enable it."
    )]
    ExtractionDisabled,

    /// 另一个进程持有抽取 lease。
    #[error("{}", extraction_lease_message(*expires_at_ms, now_millis()))]
    LeaseBusy {
        /// 持有者 id。
        owner: String,
        /// 过期时间（Unix 毫秒）。
        expires_at_ms: u64,
    },

    /// 当天的抽取预算用尽。
    #[error(
        "Memory extraction reached its daily limit ({runs} of {max_runs} runs, {} of {}). Retry after midnight UTC or increase the extraction limit.", byte_size(*bytes), byte_size(*max_bytes)
    )]
    DailyBudgetExhausted {
        /// 当天已运行次数。
        runs: u32,
        /// 次数上限。
        max_runs: u32,
        /// 当天累计写入字节。
        bytes: u64,
        /// 字节上限。
        max_bytes: u64,
    },

    /// 连续失败次数超过上限；在日期翻转前不再重试。
    #[error(
        "Memory extraction stopped after {attempts} failed attempts. Last failure: {last_error}. Fix the reported issue and retry after midnight UTC."
    )]
    RetryExhausted {
        /// 连续失败次数。
        attempts: u32,
        /// 最后一次错误。
        last_error: String,
    },

    /// 会话来源（扫描/读取 persisted session）失败。
    #[error(
        "Memory could not read the session source: {0}. Check that the session files are accessible, then retry."
    )]
    Source(String),

    /// 抽取/召回 provider 失败。
    #[error(
        "The model provider could not process the memory request: {0}. Check the provider connection or settings, then retry."
    )]
    Provider(String),

    /// 参数非法（例如空 id、路径穿越）。
    #[error("Invalid memory argument: {0}. Correct the argument and retry.")]
    InvalidArgument(String),

    /// JSON 状态文件错误。
    #[error(
        "Memory could not read or write JSON: {0}. Check the reported location and correct any invalid JSON before retrying."
    )]
    Json(#[from] serde_json::Error),

    /// 配置的模式编译失败（实现内部的静态模式，正常不会发生）。
    #[error("Memory could not load a text pattern: {0}. Check the memory configuration and retry.")]
    Pattern(String),
}

fn backup_note(backup: Option<&Path>) -> String {
    backup.map_or_else(String::new, |path| {
        format!(" A backup was saved at {}.", path.display())
    })
}

fn missing_field_hint(field: &str) -> &'static str {
    match field {
        "body.why" | "body.how_to_apply" => {
            "Start with the rule or fact, then add `原因：<理由>` and `如何应用：<适用场景>` on separate lines. `Why:` and `How to apply:` also work."
        }
        _ => "Fill in the required field and retry.",
    }
}

/// 记忆子系统的结果别名。
pub type MemoryResult<T> = Result<T, MemoryError>;

/// 把 `io::Error` 附上路径。
pub(crate) fn io_error(path: impl Into<PathBuf>, source: std::io::Error) -> MemoryError {
    MemoryError::Io {
        path: path.into(),
        source,
    }
}
