use super::*;

impl RecallSession {
    /// Recall a bounded scan while retaining inactive headers for source and alias validation.
    pub async fn recall_from_scan(
        &mut self,
        scan: crate::store::RecallScan,
        query: &str,
        selector: Option<&dyn MemorySelector>,
        config: &RecallConfig,
    ) -> MemoryResult<RecallReport> {
        self.recall_manifest_at(
            scan.manifest,
            &scan.inactive_paths,
            query,
            selector,
            config,
            crate::service::now_millis(),
            None,
        )
        .await
    }
}

/// 排除已归档条目和当前查询范围不匹配的条目，并记录丢弃原因。
pub(super) fn partition_recall_entries(
    entries: Vec<ManifestEntry>,
    scope_graph: &derived_scope::ScopeGraph,
    query: &str,
    inactive_paths: &[std::path::PathBuf],
) -> (Vec<ManifestEntry>, Vec<DroppedMemory>) {
    let (eligible, inactive): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|entry| entry.superseded_by.is_none() && !inactive_paths.contains(&entry.path));
    let (eligible, outside): (Vec<_>, Vec<_>) = eligible.into_iter().partition(|entry| {
        !matches!(
            scope_graph.evaluate(
                &entry.path,
                &entry.derived_from,
                entry.preference_scope.as_ref(),
                query
            ),
            derived_scope::EffectiveScope::Blocked
        )
    });
    let dropped = inactive
        .into_iter()
        .map(|entry| {
            let reason = if entry.superseded_by.is_some() || stable_inactive(&entry, inactive_paths)
            {
                DropReason::Inactive
            } else {
                DropReason::MtimeChanged
            };
            DroppedMemory {
                id: entry.id,
                reason,
            }
        })
        .chain(outside.into_iter().map(|entry| DroppedMemory {
            id: entry.id,
            reason: DropReason::OutsideScope,
        }))
        .collect();
    (eligible, dropped)
}

/// A changed or unreadable inactive header cannot justify filtering or removing a name conflict.
pub(super) fn stable_inactive(
    entry: &ManifestEntry,
    inactive_paths: &[std::path::PathBuf],
) -> bool {
    inactive_paths.contains(&entry.path)
        && std::fs::symlink_metadata(&entry.path).is_ok_and(|metadata| {
            metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.modified().is_ok_and(|mtime| mtime == entry.mtime)
        })
}
