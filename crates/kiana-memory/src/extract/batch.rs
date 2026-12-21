use std::collections::HashSet;

use super::{ConsolidationOperation, ConsolidationPlan, now_millis};
use crate::entry::{MemoryEntry, slugify};
use crate::store::{ManifestEntry, WriteBatch, WriteOperation};

/// 与 `store::unique_id` 相同的分配规则：base 已被占用时追加 `-2`、`-3`…
///
/// `build_batch` 在写入前预测 id（source_key 幂等映射），必须与 store 实际分配一致。
fn allocate_entry_id(base: &str, known: &HashSet<String>) -> String {
    if !known.contains(base) {
        return base.to_string();
    }
    for suffix in 2..=u32::MAX {
        let candidate = format!("{base}-{suffix}");
        let candidate = if candidate.len() > 64 {
            let keep = 64 - suffix.to_string().len() - 1;
            format!("{}-{suffix}", &base[..keep.min(base.len())])
        } else {
            candidate
        };
        if !known.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", now_millis())
}

pub(super) fn build_batch(
    existing: &[ManifestEntry],
    plan: &ConsolidationPlan,
    retired: &[String],
) -> (WriteBatch, u64) {
    let mut batch = WriteBatch::new();
    let mut bytes = 0u64;
    let mut by_name: std::collections::HashMap<String, String> = existing
        .iter()
        .map(|entry| (entry.name.clone(), entry.id.clone()))
        .collect();
    let mut source_key_ids: std::collections::HashMap<String, String> = existing
        .iter()
        .filter_map(|entry| entry.source_key.clone().map(|key| (key, entry.id.clone())))
        .collect();
    let mut known_ids: HashSet<String> = existing
        .iter()
        .map(|entry| entry.id.clone())
        .chain(retired.iter().cloned())
        .collect();
    let mut planned_names: HashSet<String> = HashSet::new();
    for operation in &plan.operations {
        match operation {
            ConsolidationOperation::Upsert(entry) => {
                if !planned_names.insert(entry.name.clone()) {
                    // 同一次计划里同名只保留第一个；consolidator 应该已经合并。
                    continue;
                }
                // 已有记忆优先按 source_key（同一段会话的幂等键）或 name 找回 id。
                let known_id = entry
                    .source_key
                    .as_ref()
                    .and_then(|key| source_key_ids.get(key).cloned())
                    .or_else(|| by_name.get(&entry.name).cloned());
                let id = match known_id {
                    Some(id) => id,
                    None => {
                        // 同一批次的 Add 也必须按 `known_ids` 预测 store 的 `unique_id`，
                        // 否则 slug 与既有条目冲突时 source_key 会指向另一个 id。
                        let id = allocate_entry_id(&slugify(&entry.name), &known_ids);
                        if let Some(key) = &entry.source_key {
                            source_key_ids.insert(key.clone(), id.clone());
                        }
                        by_name.insert(entry.name.clone(), id.clone());
                        let size = MemoryEntry::from_draft(entry.clone(), id.clone(), 1)
                            .to_file_bytes()
                            .len() as u64;
                        bytes = bytes.saturating_add(size);
                        batch.operations.push(WriteOperation::Add(entry.clone()));
                        known_ids.insert(id);
                        continue;
                    }
                };
                let size = MemoryEntry::from_draft(entry.clone(), id.clone(), 1)
                    .to_file_bytes()
                    .len() as u64;
                bytes = bytes.saturating_add(size);
                batch.operations.push(WriteOperation::Replace {
                    id: id.clone(),
                    entry: entry.clone(),
                });
                known_ids.insert(id);
            }
            // Local amendments need the pinned body and the original user message.
            ConsolidationOperation::Amend { .. } => {}
            ConsolidationOperation::Remove { id, .. } => {
                if existing.iter().any(|entry| entry.id == *id) && known_ids.contains(id) {
                    batch
                        .operations
                        .push(WriteOperation::Remove { id: id.clone() });
                    known_ids.remove(id);
                }
            }
        }
    }
    (batch, bytes)
}
