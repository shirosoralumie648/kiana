use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use crate::entry::{
    EntryMetadataChange, MAX_ALIASES, MemoryAlias, MemoryEntry, MemoryStatus, MemoryWriteMetadata,
    content_digest,
};
use crate::error::MemoryResult;
use crate::service::{MemoryService, WriteSource};
use crate::store::{WriteBatch, WriteReport};

use super::doctor::inspect_index;

/// The archived entry and the surviving entry that represents its memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DreamMerge {
    pub archived_id: String,
    pub kept_id: String,
}

/// Conflicting entries without a verified winner in the current store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DreamConflict {
    /// Entries identify the same subject yet make different claims.
    DifferentContent(Vec<String>),
    /// A declared replacement points to a cycle, missing topic or inactive target.
    InvalidReplacement {
        entry_id: String,
        replacement_id: String,
    },
}

/// Changes and outstanding issues from a single manually triggered consolidation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DreamReport {
    /// Duplicates archived by this run.
    pub merged_duplicates: Vec<DreamMerge>,
    /// Declared replacements resolved to their current survivor.
    pub resolved_supersessions: Vec<DreamMerge>,
    /// Entries retained for recovery in their layer while excluded from the active index.
    pub expired_ids: Vec<String>,
    /// Expired entries actually removed from the active index by this run.
    pub pruned_expired_ids: Vec<String>,
    pub unresolved_conflicts: Vec<DreamConflict>,
    pub index_changed: bool,
    pub write: Option<WriteReport>,
}

impl MemoryService {
    /// Consolidate current-layer duplicates, reconcile declared supersessions and archive expired topics.
    /// Preserve conflicting claims for review when there is no explicit verified replacement.
    pub fn dream_consolidate(&self, now_ms: u64) -> MemoryResult<DreamReport> {
        self.dream_consolidate_from(now_ms, WriteSource::User)
    }

    /// Consolidate after the user explicitly requests maintenance in the host UI.
    /// The write gate still evaluates every affected path.
    pub fn dream_consolidate_approved(&self, now_ms: u64) -> MemoryResult<DreamReport> {
        self.dream_consolidate_from(now_ms, WriteSource::Approval)
    }

    fn dream_consolidate_from(
        &self,
        now_ms: u64,
        source: WriteSource,
    ) -> MemoryResult<DreamReport> {
        self.ensure_writes()?;
        let revision = self.store_snapshot()?.revision;
        let store = self.store();
        let (entries, _) = store.inspect_entries()?;
        let statuses: BTreeMap<_, _> = entries
            .iter()
            .map(|entry| (entry.id.clone(), store.entry_status_at(entry, now_ms, None)))
            .collect();
        let initial_index = inspect_index(store, &statuses, &mut Vec::new());
        let mut report = DreamReport {
            expired_ids: statuses
                .iter()
                .filter(|(_, status)| **status == MemoryStatus::Expired)
                .map(|(id, _)| id.clone())
                .collect(),
            ..DreamReport::default()
        };

        let mut batch = WriteBatch::new().expected(revision);
        let mut changes = BTreeMap::new();
        let (resolved, conflicts) = supersession_report(&entries, &statuses);
        report.resolved_supersessions = resolved;
        report.unresolved_conflicts = conflicts;
        let fresh: Vec<_> = entries
            .iter()
            .filter(|entry| statuses[&entry.id] == MemoryStatus::Fresh)
            .collect();
        report
            .unresolved_conflicts
            .extend(content_conflicts(&fresh));
        for mut group in duplicate_groups(&fresh) {
            group.sort_unstable_by(|left, right| {
                (
                    Reverse(left.last_verified_at_ms),
                    Reverse(left.revision),
                    left.id.as_str(),
                )
                    .cmp(&(
                        Reverse(right.last_verified_at_ms),
                        Reverse(right.revision),
                        right.id.as_str(),
                    ))
            });
            let (kept, archived) = group
                .split_first()
                .expect("duplicate group contains at least two entries");
            let aliases = merged_aliases(kept, archived);
            for duplicate in archived {
                changes.insert(
                    batch.operations.len(),
                    EntryMetadataChange::Write(MemoryWriteMetadata {
                        superseded_by: Some(kept.id.clone()),
                        ..MemoryWriteMetadata::default()
                    }),
                );
                batch = batch.replace_if_unchanged(
                    &duplicate.id,
                    content_digest(&duplicate.to_file_bytes()),
                    duplicate.to_draft(),
                );
                report.merged_duplicates.push(DreamMerge {
                    archived_id: duplicate.id.clone(),
                    kept_id: kept.id.clone(),
                });
            }
            if aliases != kept.aliases {
                changes.insert(
                    batch.operations.len(),
                    EntryMetadataChange::Aliases(aliases),
                );
                batch = batch.replace_if_unchanged(
                    &kept.id,
                    content_digest(&kept.to_file_bytes()),
                    kept.to_draft(),
                );
            }
        }
        if !batch.is_empty() {
            report.write = Some(self.apply_with_metadata(batch, source, &changes)?);
            report.index_changed = true;
        }

        let index = if report.index_changed {
            inspect_index(store, &statuses, &mut Vec::new())
        } else {
            initial_index.clone()
        };
        if index
            .inactive_ids
            .iter()
            .any(|id| statuses[id] != MemoryStatus::AnchorDrift)
        {
            report.index_changed |= self.rebuild_index_from(now_ms, false, source)?.changed;
        }
        if report.index_changed {
            let active = inspect_index(store, &statuses, &mut Vec::new()).inactive_ids;
            report.pruned_expired_ids = initial_index
                .inactive_ids
                .into_iter()
                .filter(|id| statuses[id] == MemoryStatus::Expired && !active.contains(id))
                .collect();
        }
        Ok(report)
    }
}

fn duplicate_groups<'a>(entries: &[&'a MemoryEntry]) -> Vec<Vec<&'a MemoryEntry>> {
    let mut groups = BTreeMap::<_, Vec<Vec<&MemoryEntry>>>::new();
    for &entry in entries {
        let matching_body = groups
            .entry((entry.mtype.as_str(), body_digest(entry)))
            .or_default();
        if let Some(group) = matching_body
            .iter_mut()
            .find(|group| equivalent_state(group[0], entry))
        {
            group.push(entry);
        } else {
            matching_body.push(vec![entry]);
        }
    }
    groups
        .into_values()
        .flatten()
        .filter(|group| group.len() > 1)
        .collect()
}

fn equivalent_state(left: &MemoryEntry, right: &MemoryEntry) -> bool {
    left.volatility == right.volatility
        && left.valid_from_ms == right.valid_from_ms
        && left.valid_until_ms == right.valid_until_ms
        && left.state_anchors == right.state_anchors
        && left.repo_fingerprint == right.repo_fingerprint
        && left.references == right.references
        // 受众范围或来源不同的约定不能互相取代：合并会写入 superseded_by，
        // 随后范围过滤或来源更正会漏掉原本仍有效的条目。
        && left.preference_scope == right.preference_scope
        && left.derived_from == right.derived_from
}

fn body_digest(entry: &MemoryEntry) -> String {
    content_digest(
        entry
            .body
            .trim_end_matches(['\r', '\n'])
            .replace("\r\n", "\n")
            .as_bytes(),
    )
}

fn content_conflicts(entries: &[&MemoryEntry]) -> Vec<DreamConflict> {
    let mut subjects = BTreeMap::<_, Vec<&MemoryEntry>>::new();
    for &entry in entries {
        subjects
            .entry((
                entry.mtype.as_str(),
                "title",
                entry.name.trim().to_lowercase(),
            ))
            .or_default()
            .push(entry);
        if let Some(key) = &entry.source_key {
            subjects
                .entry((entry.mtype.as_str(), "source", key.clone()))
                .or_default()
                .push(entry);
        }
    }
    let mut identified = BTreeSet::new();
    for group in subjects.into_values().filter(|group| group.len() > 1) {
        if group
            .iter()
            .map(|entry| body_digest(entry))
            .collect::<BTreeSet<_>>()
            .len()
            > 1
        {
            let mut ids: Vec<_> = group.iter().map(|entry| entry.id.clone()).collect();
            ids.sort_unstable();
            identified.insert(ids);
        }
    }
    identified
        .into_iter()
        .map(DreamConflict::DifferentContent)
        .collect()
}

fn merged_aliases(kept: &MemoryEntry, archived: &[&MemoryEntry]) -> Vec<MemoryAlias> {
    let kept_name = kept.name.to_lowercase();
    let mut aliases: Vec<MemoryAlias> = kept
        .aliases
        .iter()
        .filter(|alias| alias.name.to_lowercase() != kept_name)
        .cloned()
        .collect();
    let mut alias_names: BTreeSet<String> = aliases
        .iter()
        .map(|alias| alias.name.to_lowercase())
        .collect();
    let mut alias_sources: BTreeSet<String> = aliases
        .iter()
        .map(|alias| alias.source_id.clone())
        .collect();
    for duplicate in archived {
        let alias = MemoryAlias {
            name: duplicate.name.clone(),
            source_id: duplicate.id.clone(),
            // 归档写入 superseded_by 时 revision 会加一，别名要记录合并后的版本。
            source_revision: duplicate.revision.saturating_add(1),
        };
        let alias_name = alias.name.to_lowercase();
        if alias_name != kept_name
            && !alias_names.contains(&alias_name)
            && !alias_sources.contains(&alias.source_id)
            && aliases.len() < MAX_ALIASES
        {
            alias_names.insert(alias_name);
            alias_sources.insert(alias.source_id.clone());
            aliases.push(alias);
        }
    }
    aliases
}

fn supersession_report(
    entries: &[MemoryEntry],
    statuses: &BTreeMap<String, MemoryStatus>,
) -> (Vec<DreamMerge>, Vec<DreamConflict>) {
    let lookup: BTreeMap<_, _> = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut resolved = Vec::new();
    let mut conflicts = Vec::new();
    for entry in entries {
        let Some(replacement) = entry.superseded_by.as_deref() else {
            continue;
        };
        let mut visited = BTreeSet::from([entry.id.as_str()]);
        let mut target = replacement;
        while visited.insert(target) {
            let Some(next) = lookup
                .get(target)
                .and_then(|next| next.superseded_by.as_deref())
            else {
                break;
            };
            target = next;
        }
        if statuses.get(target) == Some(&MemoryStatus::Fresh) {
            resolved.push(DreamMerge {
                archived_id: entry.id.clone(),
                kept_id: target.to_owned(),
            });
        } else {
            conflicts.push(DreamConflict::InvalidReplacement {
                entry_id: entry.id.clone(),
                replacement_id: replacement.to_owned(),
            });
        }
    }
    (resolved, conflicts)
}
