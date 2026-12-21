//! Coverage and event records shared by manual and automatic compaction.

use super::*;

/// checkpoint 的新 covered 集合 = 旧 covered ∪ 作用域视图里切点之前（不含切点）的条目。
pub(super) fn checkpoint_covered_ids(
    included_entry_ids: &[String],
    first_kept_entry_id: &str,
    prior_covered: &[String],
    retained: &HashSet<String>,
) -> Vec<String> {
    let mut covered = prior_covered.to_vec();
    for entry_id in included_entry_ids {
        if entry_id == first_kept_entry_id {
            break;
        }
        if !retained.contains(entry_id) {
            covered.push(entry_id.clone());
        }
    }
    covered.sort();
    covered.dedup();
    covered
}

/// Work-scoped 压缩的扩展事件用快照条目（未持久化；持久化形态是 checkpoint custom entry）。
pub(super) fn checkpoint_event_entry(
    entry_id: &str,
    compaction: &CompactionResult,
    from_extension: bool,
) -> kiana_session_core::session_manager::CompactionEntry {
    kiana_session_core::session_manager::CompactionEntry {
        kind: kiana_session_core::session_manager::CompactionType::Marker,
        id: entry_id.to_string(),
        parent_id: None,
        timestamp: kiana_ai::model_catalog::js_date_to_iso_string(now_ms()),
        summary: compaction.summary.clone(),
        first_kept_entry_id: compaction.first_kept_entry_id.clone(),
        tokens_before: compaction.tokens_before as f64,
        details: compaction.details.clone(),
        usage: compaction.usage.clone(),
        from_hook: Some(from_extension),
        system_message: None,
        first_kept_entry_index: None,
        raw_entry: None,
    }
}
