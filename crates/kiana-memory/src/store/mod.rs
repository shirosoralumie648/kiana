//! 作用域存储：索引 + 主题文件的读、写、扫描、墓碑。
//!
//! 所有写入都经过同一把跨进程 [`FileLock`]，并遵守以下不变量：
//!
//! 1. **先读后写**：在锁内重新解析索引；revision 不匹配返回
//!    [`MemoryError::RevisionConflict`]，不写任何字节。
//! 2. **批次原子校验**：`add/replace/remove/patch` 全部在内存里应用并校验通过后，才写
//!    第一个文件；任一操作失败，磁盘不变。
//! 3. **temp+rename**：每个文件先写同目录临时文件、`fsync`、再 `rename`；索引最后写，
//!    失败时至少索引仍指向上一版。
//! 4. **损坏拒绝覆盖**：索引与目标条目损坏时，先备份为 `<file>.bak` 再返回错误。
//!    扫描跳过损坏的其他条目并保留原文件。
//! 5. **有界**：正文总量超过 `limits.max_total_bytes` 时拒绝批次并返回使用量。
//!
//! 需要权限检查和审计的修改通过 [`crate::service::MemoryService`] 执行。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::config::{MemoryConfig, MemoryScope, ScopePaths};
use crate::entry::{MemoryAlias, MemoryEntryDraft, MemoryType};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::IndexEntry;
use crate::lock::FileLock;
use crate::redact::RedactionSummary;

mod entries;
mod forget;
mod index;
mod manifest;
mod overview;
mod persistence;
mod summary;
mod sync;
mod sync_checkpoint;
mod write_batch;

pub use forget::read_tombstones;
pub use overview::{OverviewAudit, OverviewClaim, OverviewSource, VERIFIED_OVERVIEW};
pub(crate) use persistence::{atomic_write, backup_file};
pub use summary::SummaryAttachment;
pub(crate) use sync::{SyncApplyOutcome, decode_sync_entry, valid_sync_payload};

/// 索引文件名。
pub const INDEX_FILE_NAME: &str = "MEMORY.md";
/// 摘要文件名（不参与召回扫描）。
pub const SUMMARY_FILE_NAME: &str = "memory_summary.md";
/// tombstone 格式版本。
pub const TOMBSTONE_FORMAT_VERSION: u32 = 1;
/// 摘要格式版本。
pub const SUMMARY_FORMAT_VERSION: u32 = 1;

/// 索引快照（system prompt 只读它）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreSnapshot {
    /// scope。
    pub scope: MemoryScope,
    /// 索引 revision。
    pub revision: u64,
    /// 已按上限截断的索引内容。
    pub index: String,
    /// 索引中的条目。
    pub entries: Vec<IndexEntry>,
    /// 截断警告（0 或 1 条）。
    pub warnings: Vec<String>,
    /// 是否发生截断。
    pub truncated: bool,
}

/// 从主题文件重建索引的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreRebuildOutcome {
    /// 重建后的索引快照。
    pub snapshot: StoreSnapshot,
    /// 是否写入了新索引。
    pub changed: bool,
    /// 被替换的损坏或不支持的索引的备份。
    pub backup: Option<PathBuf>,
    /// 重建时跳过的坏条目。
    pub scan_errors: Vec<ScanError>,
}

/// manifest 扫描错误（坏文件被跳过，不影响其他条目）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanError {
    /// 文件路径。
    pub path: PathBuf,
    /// 错误说明。
    pub message: String,
}

/// 召回 manifest 的一条：**只含 frontmatter**，不包含正文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Lifetime and synchronization layer of the store that supplied this entry.
    pub layer: crate::sync_layers::MemoryLayer,
    /// 条目 id。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 一行描述。
    pub description: String,
    /// 类型（缺失/未知为 `None`）。
    pub mtype: Option<MemoryType>,
    /// 条目 revision。
    pub revision: u64,
    /// 派生来源。
    pub derived_from: Vec<String>,
    /// 抽取幂等键。
    pub source_key: Option<String>,
    /// 绝对路径。
    pub path: PathBuf,
    /// 相对 scope 根的路径（`topics/<id>.md`）。
    pub relative_path: String,
    /// 扫描时的 mtime；注入前复查必须匹配。
    pub mtime: SystemTime,
    /// mtime 的 Unix 毫秒（便于序列化/比较）。
    pub mtime_ms: u64,
    /// 距今天数（floor）。
    pub age_days: u64,
    pub preference_scope: Option<crate::entry::PreferenceScope>,
    /// 合并后保留的旧名称及来源版本。
    pub aliases: Vec<MemoryAlias>,
    /// 取代本条记忆的条目 id。
    pub superseded_by: Option<String>,
    pub(crate) expires_at_ms: u64,
}

/// 扫描结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// 最新优先的可用条目（最多 `scan_max_files`）。
    pub entries: Vec<ManifestEntry>,
    /// 磁盘上的 markdown 文件总数（截断前）。
    pub scanned_files: usize,
    /// 本次实际读取 frontmatter 的文件数（含停用、坏头和读取失败）。
    pub read_files: usize,
    /// 停止时排序列表里仍有文件未读取。
    pub truncated: bool,
    /// 被跳过的坏文件。
    pub errors: Vec<ScanError>,
}

/// Recall-only scan: keep inactive headers as context, but do not offer them as candidates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecallScan {
    /// All read headers, including context required for scope and alias validation.
    pub manifest: Manifest,
    /// Number of entries belonging to the original, unexpanded manifest.
    pub base_count: usize,
    /// Paths whose reliable headers show an inactive validity interval.
    pub inactive_paths: Vec<PathBuf>,
}

/// 单次写入操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOperation {
    /// 新增条目。
    Add(MemoryEntryDraft),
    /// 完整替换（保留 id，revision +1）。
    Replace {
        /// 目标条目 id。
        id: String,
        /// 新内容。
        entry: MemoryEntryDraft,
    },
    /// 仅在当前条目规范字节的摘要匹配时替换（审批的 TOCTOU-safe 应用）。
    ReplaceIfUnchanged {
        /// 目标条目 id。
        id: String,
        /// 审批时 pin 的完整条目字节摘要（sha256）。
        expected_entry_digest: String,
        /// 新内容。
        entry: MemoryEntryDraft,
    },
    /// 删除条目。
    Remove {
        /// 目标条目 id。
        id: String,
    },
    /// 替换正文中的一个唯一片段。
    Patch {
        /// 目标条目 id。
        id: String,
        /// 旧片段（必须唯一）。
        old_text: String,
        /// 新片段。
        new_text: String,
    },
}

/// 一批写入；`expected_revision` 提供乐观并发控制。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteBatch {
    /// 调用方读到的 revision；`None` 表示不做检查。
    pub expected_revision: Option<u64>,
    /// 操作按顺序应用。
    pub operations: Vec<WriteOperation>,
}

impl WriteBatch {
    /// 空批次。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置期望 revision。
    pub fn expected(mut self, revision: u64) -> Self {
        self.expected_revision = Some(revision);
        self
    }

    /// 追加 add。
    // `add` 是参考实现沿用下来的 builder 方法名，重命名会破坏公开 API。
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, entry: MemoryEntryDraft) -> Self {
        self.operations.push(WriteOperation::Add(entry));
        self
    }

    /// 追加 replace。
    pub fn replace(mut self, id: impl Into<String>, entry: MemoryEntryDraft) -> Self {
        self.operations.push(WriteOperation::Replace {
            id: id.into(),
            entry,
        });
        self
    }

    /// 追加条件替换（pinned 字节未变化才写）。
    pub fn replace_if_unchanged(
        mut self,
        id: impl Into<String>,
        expected_entry_digest: impl Into<String>,
        entry: MemoryEntryDraft,
    ) -> Self {
        self.operations.push(WriteOperation::ReplaceIfUnchanged {
            id: id.into(),
            expected_entry_digest: expected_entry_digest.into(),
            entry,
        });
        self
    }

    /// 追加 remove。
    pub fn remove(mut self, id: impl Into<String>) -> Self {
        self.operations
            .push(WriteOperation::Remove { id: id.into() });
        self
    }

    /// 追加 patch。
    pub fn patch(
        mut self,
        id: impl Into<String>,
        old_text: impl Into<String>,
        new_text: impl Into<String>,
    ) -> Self {
        self.operations.push(WriteOperation::Patch {
            id: id.into(),
            old_text: old_text.into(),
            new_text: new_text.into(),
        });
        self
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }
}

/// 操作类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOpKind {
    /// add
    Add,
    /// replace
    Replace,
    /// remove
    Remove,
    /// patch
    Patch,
}

impl WriteOpKind {
    /// 稳定字符串（审计）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Replace => "replace",
            Self::Remove => "remove",
            Self::Patch => "patch",
        }
    }
}

/// 已应用的操作（供审计）。
#[derive(Clone, PartialEq, Eq)]
pub struct AppliedOperation {
    /// 操作类型。
    pub kind: WriteOpKind,
    /// 条目 id。
    pub id: String,
    /// 条目名称。
    pub name: String,
    /// Committed entry revision, or the removed entry's last revision.
    pub entry_revision: u64,
    /// Digest of the canonical entry bytes observed under the write lock.
    pub entry_digest: String,
    pub(crate) prior_entry: Option<crate::entry::MemoryEntry>,
}

impl std::fmt::Debug for AppliedOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppliedOperation")
            .field("kind", &self.kind)
            .field("id", &self.id)
            .field("name", &self.name)
            .field("entry_revision", &self.entry_revision)
            .field("entry_digest", &self.entry_digest)
            .finish_non_exhaustive()
    }
}

/// 写入结果。
#[derive(Clone, Debug, PartialEq)]
pub struct WriteReport {
    /// 新 revision。
    pub revision: u64,
    /// 已应用操作。
    pub applied: Vec<AppliedOperation>,
    /// Compact feedback for committed additions and updates.
    pub receipt: Option<crate::service::WriteReceiptCapsule>,
    /// 写入后的正文总字节。
    pub total_bytes: u64,
    /// 正文预算。
    pub limit_bytes: u64,
    /// `total_bytes / limit_bytes`（0..=1）。
    pub usage_ratio: f64,
    /// 索引字节数。
    pub index_bytes: usize,
    /// 索引行数。
    pub index_lines: usize,
    /// 索引是否截断。
    pub index_truncated: bool,
    /// 本次写入中被脱敏替换的次数，与 `redaction_summary.replacements` 一致。
    pub redactions: usize,
    /// 实际替换次数、规则类别和可展示的审核提示。
    pub redaction_summary: RedactionSummary,
}

/// forget 墓碑。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TombstoneRecord {
    /// 格式版本。
    pub version: u32,
    /// 被遗忘条目 id。
    pub entry_id: String,
    /// 条目名称。
    pub name: String,
    /// 原文件相对路径。
    pub path: String,
    /// 正文 sha256（正文本身不落盘）。
    pub body_digest: String,
    /// 正文字节数。
    pub body_bytes: u64,
    /// 遗忘原因。
    pub reason: String,
    /// 遗忘时间（Unix 毫秒）。
    pub forgotten_at_ms: u64,
    /// 级联删除的子条目 id（仅目标条目记录）。
    pub cascaded: Vec<String>,
}

/// 被删除的条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgottenEntry {
    /// 条目 id。
    pub id: String,
    /// 条目名称。
    pub name: String,
    /// 删除原因。
    pub reason: String,
}

/// forget 结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetReport {
    /// 被删除条目（目标 + 级联）。
    pub removed: Vec<ForgottenEntry>,
    /// 写入的墓碑条目 id。
    pub tombstone_ids: Vec<String>,
    /// 新 revision。
    pub revision: u64,
    /// 写入墓碑前对遗忘原因执行的脱敏摘要。
    pub redaction_summary: RedactionSummary,
}

/// 作用域存储。
#[derive(Clone, Debug)]
pub struct MemoryStore {
    paths: ScopePaths,
    config: MemoryConfig,
}

impl MemoryStore {
    /// 打开/初始化一个 scope（创建目录，但不会自动写索引）。
    pub fn open(paths: ScopePaths, config: MemoryConfig) -> MemoryResult<Self> {
        let store = Self { paths, config };
        store.verify_disk_binding(false)?;
        if store.config.writes_enabled() {
            store
                .paths
                .ensure_dirs()
                .map_err(|error| io_error(&store.paths.root, error))?;
            if store.paths.expected_disk_binding().is_some() {
                let _lock = FileLock::acquire(&store.paths.lock_path, store.config.lock_timeout)?;
                store.verify_disk_binding(true)?;
            }
        }
        Ok(store)
    }

    /// 探测已有 scope，目录存在时返回存储句柄。探测不会创建任何文件或目录。
    pub fn open_existing(paths: ScopePaths, config: MemoryConfig) -> MemoryResult<Option<Self>> {
        let store = Self { paths, config };
        match store.require_existing_scope() {
            Ok(()) => Ok(Some(store)),
            Err(MemoryError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn require_existing_scope(&self) -> MemoryResult<()> {
        let root = &self.paths.root;
        self.verify_disk_binding(false)?;
        let metadata = fs::metadata(root).map_err(|error| io_error(root, error))?;
        if !metadata.is_dir() {
            return Err(io_error(root, std::io::ErrorKind::NotADirectory.into()));
        }
        Ok(())
    }

    /// 工作树之外的项目记忆。
    pub fn open_project(cwd: impl AsRef<Path>, config: MemoryConfig) -> MemoryResult<Self> {
        Self::open(ScopePaths::project_at(cwd), config)
    }

    /// 路径。
    pub fn paths(&self) -> &ScopePaths {
        &self.paths
    }

    pub fn layer(&self) -> crate::sync_layers::MemoryLayer {
        self.paths.layer()
    }

    /// 配置。
    pub fn config(&self) -> &MemoryConfig {
        &self.config
    }

    fn lock(&self) -> MemoryResult<FileLock> {
        self.verify_disk_binding(false)?;
        let lock = FileLock::acquire(&self.paths.lock_path, self.config.lock_timeout)?;
        self.verify_disk_binding(false)?;
        Ok(lock)
    }

    fn read_lock(&self) -> MemoryResult<Option<FileLock>> {
        self.verify_disk_binding(false)?;
        match FileLock::acquire_shared(&self.paths.lock_path, self.config.lock_timeout) {
            Ok(lock) => {
                self.verify_disk_binding(false)?;
                Ok(Some(lock))
            }
            Err(MemoryError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn with_read_lock<T>(&self, read: impl Fn(bool) -> MemoryResult<T>) -> MemoryResult<T> {
        if let Some(_lock) = self.read_lock()? {
            return read(self.config.writes_enabled());
        }
        // An uninitialized or legacy read-only store may have no lock file yet.
        // Writers keep the lock file in place, so retry if one appeared during the read.
        let result = read(false);
        if let Some(_lock) = self.read_lock()? {
            return read(self.config.writes_enabled());
        }
        result
    }

    fn verify_disk_binding(&self, initialize: bool) -> MemoryResult<()> {
        let root = &self.paths.root;
        self.paths
            .verify_storage_location()
            .map_err(|error| io_error(root, error))?;
        let marker = root.join("state").join("scope-binding");
        let expected = self.paths.expected_disk_binding();
        let mismatch = || {
            MemoryError::InvalidArgument(
                "the memory directory is bound to a different owner or layer".into(),
            )
        };
        match fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() => {
                let expected = expected
                    .as_ref()
                    .filter(|binding| binding.len() as u64 == metadata.len())
                    .ok_or_else(mismatch)?;
                let recorded = fs::read(&marker).map_err(|error| io_error(&marker, error))?;
                if expected.as_bytes() == recorded {
                    Ok(())
                } else {
                    Err(mismatch())
                }
            }
            Ok(_) => Err(mismatch()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if initialize && let Some(binding) = expected {
                    return atomic_write(&marker, binding.as_bytes());
                }
                Ok(())
            }
            Err(error) => Err(io_error(&marker, error)),
        }
    }
}

#[cfg(test)]
mod tests;
