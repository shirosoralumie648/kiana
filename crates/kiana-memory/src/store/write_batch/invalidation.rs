//! Mark summaries derived from corrected memory sources for re-verification.

use std::collections::HashSet;

use crate::store::MemoryStore;

use super::BatchChanges;

pub(super) fn mark_changed_sources_for_review(
    batch: &mut BatchChanges,
    store: &MemoryStore,
    now_ms: u64,
) -> bool {
    let mut frontier = Vec::new();
    for (id, original) in &batch.original_bodies {
        if batch
            .by_id
            .get(id)
            .is_some_and(|entry| entry.body != *original)
        {
            frontier.push(id.clone());
        }
    }
    let changed = !frontier.is_empty();
    let mut visited = HashSet::new();
    while let Some(source) = frontier.pop() {
        if !visited.insert(source.clone()) {
            continue;
        }
        let children: Vec<String> = batch
            .by_id
            .values()
            .filter(|entry| entry.derived_from.contains(&source))
            .map(|entry| entry.id.clone())
            .collect();
        for id in children {
            if let Some(entry) = batch.by_id.get_mut(&id)
                && !entry.requires_reverification
            {
                entry.requires_reverification = true;
                entry.revision = entry.revision.saturating_add(1);
                entry.updated_at_ms = Some(now_ms);
                batch
                    .changes
                    .insert(store.paths.entry_path(&id), Some(entry.to_file_bytes()));
            }
            frontier.push(id);
        }
    }
    changed
}
