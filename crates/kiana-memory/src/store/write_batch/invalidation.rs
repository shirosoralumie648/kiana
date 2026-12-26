//! Mark summaries derived from corrected memory sources for re-verification.

use std::collections::{BTreeMap, HashSet};

use crate::entry::PreferenceScope;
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
    let mut changed = !frontier.is_empty();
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
    changed |= mark_scope_conflicts_for_review(batch, store, now_ms);
    changed
}

/// 多个来源合成的条目若与任一祖先来源在某个标签字段上取值不同，范围交集为空：
/// 标为待复核，防止被当成不限范围的普通条目注入。单来源链的临时收窄由召回侧动态判断，
/// 这样来源范围恢复后派生条目无需人工复核即可恢复。
fn mark_scope_conflicts_for_review(
    batch: &mut BatchChanges,
    store: &MemoryStore,
    now_ms: u64,
) -> bool {
    let candidates: Vec<String> = batch
        .by_id
        .values()
        .filter(|entry| !entry.requires_reverification && entry.derived_from.len() >= 2)
        .filter(|entry| scopes_conflict(&ancestor_scopes(entry, &batch.by_id)))
        .map(|entry| entry.id.clone())
        .collect();
    let mut marked = false;
    for id in candidates {
        if let Some(entry) = batch.by_id.get_mut(&id)
            && !entry.requires_reverification
        {
            entry.requires_reverification = true;
            entry.revision = entry.revision.saturating_add(1);
            entry.updated_at_ms = Some(now_ms);
            batch
                .changes
                .insert(store.paths.entry_path(&id), Some(entry.to_file_bytes()));
            marked = true;
        }
    }
    marked
}

fn ancestor_scopes(
    entry: &crate::entry::MemoryEntry,
    by_id: &BTreeMap<String, crate::entry::MemoryEntry>,
) -> Vec<PreferenceScope> {
    let mut scopes: Vec<PreferenceScope> = entry.preference_scope.iter().cloned().collect();
    let mut frontier = entry.derived_from.clone();
    let mut visited = HashSet::new();
    while let Some(id) = frontier.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if let Some(source) = by_id.get(&id) {
            if let Some(scope) = &source.preference_scope {
                scopes.push(scope.clone());
            }
            frontier.extend(source.derived_from.iter().cloned());
        }
    }
    scopes
}

fn scopes_conflict(scopes: &[PreferenceScope]) -> bool {
    (0..4).any(|index| {
        let distinct: std::collections::BTreeSet<&str> = scopes
            .iter()
            .filter_map(|scope| match index {
                0 => scope.scene.as_deref(),
                1 => scope.topic.as_deref(),
                2 => scope.audience.as_deref(),
                _ => scope.goal.as_deref(),
            })
            .collect();
        distinct.len() > 1
    })
}
