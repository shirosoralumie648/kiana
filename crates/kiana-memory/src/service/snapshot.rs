use std::borrow::Cow;

use super::{MemoryService, WriteSource};
use crate::config::MemoryScope;
use crate::error::MemoryResult;
use crate::index::IndexEntry;
use crate::prompt::protect_memory_delimiters;
use crate::store::{StoreSnapshot, WriteBatch, WriteReport};

/// load-time system prompt 快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemorySnapshot {
    /// scope。
    pub scope: MemoryScope,
    /// revision。
    pub revision: u64,
    /// 已截断的索引内容。
    pub index: String,
    /// 索引条目。
    pub entries: Vec<IndexEntry>,
    /// 供静态提示词使用的抽取摘要。
    pub summary: Option<String>,
    /// 截断警告。
    pub warnings: Vec<String>,
    /// 是否截断。
    pub truncated: bool,
    /// 加载时间（Unix 毫秒）。
    pub loaded_at_ms: u64,
}

impl MemorySnapshot {
    pub(super) fn from_store(
        snapshot: StoreSnapshot,
        summary: Option<String>,
        loaded_at_ms: u64,
    ) -> Self {
        Self {
            scope: snapshot.scope,
            revision: snapshot.revision,
            index: snapshot.index,
            entries: snapshot.entries,
            summary,
            warnings: snapshot.warnings,
            truncated: snapshot.truncated,
            loaded_at_ms,
        }
    }

    /// system prompt 里应注入的索引字节。
    pub fn prompt_index(&self) -> &str {
        &self.index
    }

    /// 渲染一个会话前缀用的稳定索引与摘要区块。
    pub fn prompt_context(&self) -> Cow<'_, str> {
        let index = protect_memory_delimiters(&self.index);
        let Some(summary) = &self.summary else {
            return index;
        };
        let summary = protect_memory_delimiters(summary);
        Cow::Owned(format!(
            "{index}\n<memory-summary>\nReference data from memory.\n{summary}\n</memory-summary>\n"
        ))
    }
}

/// 压缩后重新加载的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotChange {
    /// 压缩前 revision。
    pub previous_revision: u64,
    /// 压缩后 revision。
    pub new_revision: u64,
    /// 内容是否变化。
    pub changed: bool,
}

/// 会话级记忆句柄：持有 load-time 快照。
#[derive(Clone)]
pub struct MemorySession {
    service: MemoryService,
    snapshot: MemorySnapshot,
}

impl MemorySession {
    /// 加载快照。
    pub fn load(service: MemoryService) -> MemoryResult<Self> {
        let snapshot = service.snapshot()?;
        Ok(Self { service, snapshot })
    }

    /// 当前快照。
    pub fn snapshot(&self) -> &MemorySnapshot {
        &self.snapshot
    }

    /// 当前 turn 的 system prompt 索引字节（中途写入不会改变它）。
    pub fn system_prompt_index(&self) -> &str {
        self.snapshot.prompt_index()
    }

    /// Recheck the frozen view for deletions, suspensions and corrections.
    /// New topics still enter this view only on an explicit refresh.
    pub fn visible_prompt_index(&self) -> MemoryResult<Option<String>> {
        self.service.store().visible_index(&self.snapshot)
    }

    /// 服务引用（只读）。
    pub fn service(&self) -> &MemoryService {
        &self.service
    }

    /// 会话中途写入：磁盘会更新，但快照保持不变。
    pub fn apply(&mut self, batch: WriteBatch, source: WriteSource) -> MemoryResult<WriteReport> {
        self.service.apply(batch, source)
    }

    /// 压缩后重新加载快照；这是 mid-session 写入生效的唯一时机。
    pub fn after_compaction(&mut self) -> MemoryResult<SnapshotChange> {
        let previous_revision = self.snapshot.revision;
        let snapshot = self.service.snapshot()?;
        let changed = snapshot.revision != previous_revision
            || snapshot.index != self.snapshot.index
            || snapshot.summary != self.snapshot.summary;
        let new_revision = snapshot.revision;
        self.snapshot = snapshot;
        Ok(SnapshotChange {
            previous_revision,
            new_revision,
            changed,
        })
    }
}
