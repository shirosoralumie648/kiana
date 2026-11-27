//! 后台任务输出的保留期判定与清理报告。

use super::BackgroundTaskRecord;

/// 后台输出默认保留期（毫秒），与配置默认值一致，为七天。
pub const DEFAULT_BACKGROUND_RETENTION_MS: u64 = 604_800_000;

/// 一次保留期清理的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// 成功删除输出文件的任务 ID，按 `created_at_ms`、`task_id` 升序排列。
    pub removed: Vec<String>,
    /// 已删除文件的实际字节数之和，使用 `u64::saturating_add` 累加。
    pub removed_bytes: u64,
    /// 输出文件已不存在的过期任务 ID，顺序与 `removed` 的排序规则相同。
    pub missing: Vec<String>,
}

/// 按保留期筛出可以删除输出文件的记录。
///
/// `retention_ms == 0` 时返回空列表。其他情况下，截止时间由
/// `now_ms.saturating_sub(retention_ms)` 得到。记录必须已终态、已通知、未关联 Work，
/// 且终态时间严格早于截止时间。终态时间优先取 `terminal.finished_at_ms`，
/// 缺少终态详情时回退到 `updated_at_ms`。
///
/// 返回的引用保持入参顺序。判定仅使用入参，无文件操作，也不读取时钟。
pub fn prune_expired(
    records: &[BackgroundTaskRecord],
    now_ms: u64,
    retention_ms: u64,
) -> Vec<&BackgroundTaskRecord> {
    if retention_ms == 0 {
        return Vec::new();
    }

    let cutoff = now_ms.saturating_sub(retention_ms);
    records
        .iter()
        .filter(|record| {
            let finished_at_ms = record
                .terminal
                .as_ref()
                .map_or(record.updated_at_ms, |terminal| terminal.finished_at_ms);
            record.status.is_terminal()
                && record.notified
                && !record.work_backed
                && finished_at_ms < cutoff
        })
        .collect()
}
