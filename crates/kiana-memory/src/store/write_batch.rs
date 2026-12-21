//! 在 Memory 存储中校验并提交一批条目变更。
//!
//! `MemoryStore` 在同一把写锁下读取当前版本，检查预期修订号，按批次顺序在内存中应用操作，
//! 脱敏并核算容量。提交完成后返回修订号、条目结果和索引用量。
//!
//! # 提交与回滚
//! 先写条目，再写索引和删除记录。每个路径保留原内容，提交失败时尝试按逆序恢复。
//! 多个文件的替换无法作为单个文件系统操作提交。进程中断或回滚本身失败时可能留下部分结果。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::ScopePaths;
use crate::entry::{
    EntryMetadataChange, MemoryEntry, MemoryEntryDraft, MemoryVolatility, content_digest, slugify,
};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::render_index;
use crate::recall::{capture_references, refresh_references, verify_entry_anchors};
use crate::redact::{RedactionSummary, redact_secrets};
use crate::service::{WriteSource, now_millis};

use super::forget::{tombstone_bytes, tombstone_record};
use super::persistence::sync_parent;
use super::{
    AppliedOperation, MemoryStore, WriteBatch, WriteOpKind, WriteOperation, WriteReport,
    atomic_write, read_tombstones,
};

impl MemoryStore {
    /// 应用一批写入。
    #[cfg(test)]
    pub(crate) fn apply_batch(&self, batch: &WriteBatch) -> MemoryResult<WriteReport> {
        self.apply_batch_with_metadata(batch, &BTreeMap::new(), WriteSource::Test, |_| Ok(()))
    }

    pub(crate) fn apply_batch_with_metadata(
        &self,
        batch: &WriteBatch,
        metadata: &BTreeMap<usize, EntryMetadataChange>,
        source: WriteSource,
        audit: impl FnOnce(&WriteReport) -> MemoryResult<()>,
    ) -> MemoryResult<WriteReport> {
        self.apply_batch_inner(batch, metadata, source, atomic_write, audit)
    }

    #[cfg(test)]
    pub(super) fn apply_batch_with_index_writer(
        &self,
        batch: &WriteBatch,
        write_index: impl FnOnce(&Path, &[u8]) -> MemoryResult<()>,
    ) -> MemoryResult<WriteReport> {
        self.apply_batch_inner(
            batch,
            &BTreeMap::new(),
            WriteSource::Test,
            write_index,
            |_| Ok(()),
        )
    }

    fn verified_revision(&self, batch: &WriteBatch) -> MemoryResult<u64> {
        let parsed = self.read_index_for_write()?;
        let current_revision = parsed.as_ref().map(|parsed| parsed.revision).unwrap_or(0);
        if let Some(expected) = batch.expected_revision
            && expected != current_revision
        {
            return Err(MemoryError::RevisionConflict {
                expected,
                actual: current_revision,
            });
        }
        Ok(current_revision)
    }

    fn apply_batch_inner(
        &self,
        batch: &WriteBatch,
        metadata: &BTreeMap<usize, EntryMetadataChange>,
        source: WriteSource,
        write_index: impl FnOnce(&Path, &[u8]) -> MemoryResult<()>,
        audit: impl FnOnce(&WriteReport) -> MemoryResult<()>,
    ) -> MemoryResult<WriteReport> {
        if batch.is_empty() {
            return Err(MemoryError::InvalidArgument(
                "write batch contains no operations".into(),
            ));
        }
        let _lock = self.lock()?;
        let current_revision = self.verified_revision(batch)?;
        let mut loaded = self.load_entries_locked()?;
        let by_id: BTreeMap<String, MemoryEntry> = loaded
            .entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        let original_bodies = by_id
            .iter()
            .map(|(id, entry)| (id.clone(), entry.body.clone()))
            .collect();
        // A provisional id may differ from the prediction if a file was
        // inserted outside the store. Extraction must never overwrite an
        // existing entry with an unpinned replacement, even in that race.
        let invalidate_summary = extraction_guard(source, batch, &by_id)?;
        let names: HashSet<String> = by_id.values().map(|entry| entry.name.clone()).collect();
        let applied = Vec::with_capacity(batch.operations.len());
        let retired_ids = read_tombstones(&self.paths.tombstone_path)?
            .into_iter()
            .map(|record| record.entry_id)
            .collect();
        let mut pending = BatchChanges {
            by_id,
            names,
            retired_ids,
            applied,
            original_bodies,
            changes: BTreeMap::new(),
            redaction_summary: RedactionSummary::default(),
        };
        let now_ms = now_millis();
        for (index, operation) in batch.operations.iter().enumerate() {
            if let Some(id) = target_id(operation)
                && let Some(error) = loaded.blocked.remove(id)
            {
                return Err(error);
            }
            pending.apply(
                self,
                operation,
                &loaded.blocked,
                metadata.get(&index),
                now_ms,
            )?;
        }
        pending.mark_changed_sources_for_review(self, now_ms);
        let BatchChanges {
            by_id,
            applied,
            mut changes,
            redaction_summary,
            ..
        } = pending;

        let total_bytes = check_total_bytes(&by_id, self.config.limits.max_total_bytes)?;
        let path = &self.paths.tombstone_path;
        let tombstones: Vec<_> = applied
            .iter()
            .filter(|op| op.kind == WriteOpKind::Remove && !by_id.contains_key(&op.id))
            .map(|op| {
                tombstone_record(
                    &op.id,
                    op.prior_entry.as_ref(),
                    "removed",
                    now_ms,
                    Vec::new(),
                )
            })
            .collect();
        if !tombstones.is_empty() || invalidate_summary {
            changes.insert(self.paths.summary_path.clone(), None);
        }
        if !tombstones.is_empty() {
            changes.insert(path.clone(), Some(tombstone_bytes(path, &tombstones)?));
        }

        let revision = current_revision.saturating_add(1);
        commit_topics_with_audit(
            &self.paths,
            changes,
            || {
                let index_entries = self.index_entries(by_id.into_values());
                let rendered = render_index(&index_entries, revision, &self.config.limits);
                write_index(&self.paths.index_path, rendered.content.as_bytes())?;
                Ok(WriteReport {
                    revision,
                    applied,
                    total_bytes,
                    limit_bytes: self.config.limits.max_total_bytes,
                    usage_ratio: if self.config.limits.max_total_bytes == 0 {
                        0.0
                    } else {
                        (total_bytes as f64) / (self.config.limits.max_total_bytes as f64)
                    },
                    index_bytes: rendered.byte_count,
                    index_lines: rendered.line_count,
                    index_truncated: rendered.dropped > 0,
                    redactions: redaction_summary.replacements,
                    redaction_summary,
                    receipt: None,
                })
            },
            audit,
        )
    }
}

/// Invalidate the previous synopsis in the same transaction as a correction.
/// Otherwise the next recall could repeat a withdrawn fact from that synopsis.
fn extraction_guard(
    source: WriteSource,
    batch: &WriteBatch,
    existing: &BTreeMap<String, MemoryEntry>,
) -> MemoryResult<bool> {
    if source != WriteSource::Extraction {
        return Ok(false);
    }
    let mut amended = false;
    for op in &batch.operations {
        match op {
            WriteOperation::Replace { id, .. } if existing.contains_key(id) => {
                return Err(MemoryError::PinnedEntryChanged { entry: id.clone() });
            }
            WriteOperation::ReplaceIfUnchanged { .. } => amended = true,
            _ => {}
        }
    }
    Ok(amended)
}

struct BatchChanges {
    by_id: BTreeMap<String, MemoryEntry>,
    original_bodies: BTreeMap<String, String>,
    names: HashSet<String>,
    retired_ids: HashSet<String>,
    applied: Vec<AppliedOperation>,
    redaction_summary: RedactionSummary,
    // 路径 -> 最终内容（None = 删除）。同一路径在一个批次里多次出现时以最后一次为准，
    // 这样 remove 后 add 同名条目不会在写完后又被删除。
    changes: BTreeMap<PathBuf, Option<Vec<u8>>>,
}

impl BatchChanges {
    fn mark_changed_sources_for_review(&mut self, store: &MemoryStore, now_ms: u64) {
        let mut frontier: Vec<String> = self
            .original_bodies
            .iter()
            .filter_map(|(id, original)| {
                self.by_id
                    .get(id)
                    .is_some_and(|entry| entry.body != *original)
                    .then(|| id.clone())
            })
            .collect();
        let mut visited = HashSet::new();
        while let Some(source) = frontier.pop() {
            if !visited.insert(source.clone()) {
                continue;
            }
            let children: Vec<String> = self
                .by_id
                .values()
                .filter(|entry| entry.derived_from.contains(&source))
                .map(|entry| entry.id.clone())
                .collect();
            for id in children {
                if let Some(entry) = self.by_id.get_mut(&id)
                    && !entry.requires_reverification
                {
                    entry.requires_reverification = true;
                    entry.revision = entry.revision.saturating_add(1);
                    entry.updated_at_ms = Some(now_ms);
                    self.changes
                        .insert(store.paths.entry_path(&id), Some(entry.to_file_bytes()));
                }
                frontier.push(id);
            }
        }
    }

    fn apply(
        &mut self,
        store: &MemoryStore,
        operation: &WriteOperation,
        blocked: &BTreeMap<String, MemoryError>,
        metadata: Option<&EntryMetadataChange>,
        now_ms: u64,
    ) -> MemoryResult<()> {
        let paths = &store.paths;
        let Self {
            by_id,
            names,
            retired_ids,
            applied,
            changes,
            ..
        } = self;
        match operation {
            WriteOperation::Add(draft) => {
                draft.validate()?;
                if names.contains(&draft.name) {
                    return Err(MemoryError::EntryExists(draft.name.clone()));
                }
                let id = unique_id(&draft.name, by_id, blocked, retired_ids);
                let mut entry = MemoryEntry::from_draft(draft.clone(), id.clone(), 1);
                entry.created_at_ms = Some(now_ms);
                entry.updated_at_ms = Some(now_ms);
                entry.ttl_started_at_ms = Some(now_ms);
                apply_entry_metadata(store, &mut entry, metadata, now_ms)?;
                names.insert(entry.name.clone());
                let bytes = entry.to_file_bytes();
                applied.push(applied_operation(WriteOpKind::Add, &entry, &bytes, None));
                changes.insert(paths.entry_path(&id), Some(bytes));
                by_id.insert(id, entry);
            }
            WriteOperation::Replace { id, entry } => {
                entry.validate()?;
                let current = by_id
                    .get(id)
                    .ok_or_else(|| MemoryError::EntryNotFound(id.clone()))?;
                if current.name != entry.name {
                    if names.contains(&entry.name) {
                        return Err(MemoryError::EntryExists(entry.name.clone()));
                    }
                    names.remove(&current.name);
                    names.insert(entry.name.clone());
                }
                let replacement = replacement(store, current, entry.clone(), metadata, now_ms)?;
                let bytes = replacement.to_file_bytes();
                applied.push(applied_operation(
                    WriteOpKind::Replace,
                    &replacement,
                    &bytes,
                    Some(current),
                ));
                changes.insert(paths.entry_path(id), Some(bytes));
                by_id.insert(id.clone(), replacement);
            }
            WriteOperation::ReplaceIfUnchanged {
                id,
                expected_entry_digest,
                entry,
            } => {
                entry.validate()?;
                let current = by_id
                    .get(id)
                    .ok_or_else(|| MemoryError::EntryNotFound(id.clone()))?;
                if content_digest(&current.to_file_bytes()) != *expected_entry_digest {
                    return Err(MemoryError::PinnedEntryChanged { entry: id.clone() });
                }
                if current.name != entry.name {
                    if names.contains(&entry.name) {
                        return Err(MemoryError::EntryExists(entry.name.clone()));
                    }
                    names.remove(&current.name);
                    names.insert(entry.name.clone());
                }
                let replacement = replacement(store, current, entry.clone(), metadata, now_ms)?;
                let bytes = replacement.to_file_bytes();
                applied.push(applied_operation(
                    WriteOpKind::Replace,
                    &replacement,
                    &bytes,
                    Some(current),
                ));
                changes.insert(paths.entry_path(id), Some(bytes));
                by_id.insert(id.clone(), replacement);
            }
            WriteOperation::Remove { id } => {
                let current = by_id
                    .get(id)
                    .ok_or_else(|| MemoryError::EntryNotFound(id.clone()))?;
                names.remove(&current.name);
                changes.insert(paths.entry_path(id), None);
                applied.push(applied_operation(
                    WriteOpKind::Remove,
                    current,
                    &current.to_file_bytes(),
                    Some(current),
                ));
                by_id.remove(id);
            }
            WriteOperation::Patch {
                id,
                old_text,
                new_text,
            } => {
                self.patch(store, id, old_text, new_text, now_ms)?;
            }
        }
        Ok(())
    }

    fn patch(
        &mut self,
        store: &MemoryStore,
        id: &str,
        old_text: &str,
        new_text: &str,
        now_ms: u64,
    ) -> MemoryResult<()> {
        let Self {
            by_id,
            applied,
            changes,
            redaction_summary,
            ..
        } = self;
        if old_text.is_empty() {
            return Err(MemoryError::InvalidArgument(
                "patch old_text must not be empty".into(),
            ));
        }
        let current = by_id
            .get(id)
            .ok_or_else(|| MemoryError::EntryNotFound(id.to_string()))?;
        let occurrences = count_occurrences(&current.body, old_text);
        if occurrences == 0 {
            return Err(MemoryError::NoMatch {
                entry: id.to_string(),
                old_text: old_text.to_string(),
            });
        }
        if occurrences > 1 {
            return Err(MemoryError::RepeatedPatch {
                entry: id.to_string(),
                occurrences,
            });
        }
        let body = current.body.replacen(old_text, new_text, 1);
        // 拼接后的上下文可能使原本普通的片段成为凭据值。
        let body = redaction_summary.record(redact_secrets(&body));
        let draft = MemoryEntryDraft {
            name: current.name.clone(),
            description: current.description.clone(),
            mtype: current.mtype,
            body,
            derived_from: current.derived_from.clone(),
            source_key: current.source_key.clone(),
        };
        draft.validate()?;
        let replacement = replacement(store, current, draft, None, now_ms)?;
        let bytes = replacement.to_file_bytes();
        applied.push(applied_operation(
            WriteOpKind::Patch,
            &replacement,
            &bytes,
            Some(current),
        ));
        changes.insert(store.paths.entry_path(id), Some(bytes));
        by_id.insert(id.to_string(), replacement);
        Ok(())
    }
}

fn replacement(
    store: &MemoryStore,
    current: &MemoryEntry,
    draft: MemoryEntryDraft,
    metadata: Option<&EntryMetadataChange>,
    now_ms: u64,
) -> MemoryResult<MemoryEntry> {
    let mut next = current.with_replacement(draft);
    next.ttl_started_at_ms
        .get_or_insert_with(|| store.entry_mtime_ms(&current.id));
    apply_entry_metadata(store, &mut next, metadata, now_ms)?;
    Ok(next)
}

fn apply_entry_metadata(
    store: &MemoryStore,
    entry: &mut MemoryEntry,
    metadata: Option<&EntryMetadataChange>,
    now_ms: u64,
) -> MemoryResult<()> {
    match metadata {
        Some(EntryMetadataChange::Write(options)) => {
            if let Some(value) = options.valid_from_ms {
                entry.valid_from_ms = Some(value);
            }
            if let Some(value) = options.valid_until_ms {
                entry.valid_until_ms = Some(value);
            }
            if let Some(volatility) = options.volatility {
                entry.volatility = volatility;
            }
            if let Some(id) = &options.superseded_by {
                entry.superseded_by = Some(id.clone());
            }
            if !options.references.is_empty() {
                let paths = store.paths();
                let (Some(workspace), Some(fingerprint)) =
                    (paths.workspace(), paths.reference_fingerprint())
                else {
                    return Err(MemoryError::InvalidArgument(
                        "code references require a repository-bound store".into(),
                    ));
                };
                entry.references = capture_references(workspace, &options.references)?;
                entry.repo_fingerprint = Some(fingerprint);
                entry.state_anchors = None;
                entry.volatility = MemoryVolatility::Volatile;
                entry.last_verified_at_ms = Some(now_ms);
            }
        }
        Some(EntryMetadataChange::Refresh { now_ms }) => {
            let paths = store.paths();
            if !verify_entry_anchors(
                entry,
                paths.workspace(),
                paths.reference_fingerprint().as_deref(),
            ) {
                return Err(MemoryError::InvalidArgument(
                    "memory evidence changed. Update its fact or references before revalidation"
                        .into(),
                ));
            }
            if let Some(workspace) = paths.workspace().filter(|_| !entry.references.is_empty()) {
                refresh_references(entry, workspace)?;
            }
            entry.last_verified_at_ms = Some(entry.last_verified_at_ms.unwrap_or(0).max(*now_ms));
            entry.requires_reverification = false;
        }
        Some(EntryMetadataChange::Restore(previous)) => {
            entry.valid_from_ms = previous.valid_from_ms;
            entry.valid_until_ms = previous.valid_until_ms;
            entry.superseded_by.clone_from(&previous.superseded_by);
            entry.volatility = previous.volatility;
            entry.state_anchors.clone_from(&previous.state_anchors);
            entry.ttl_started_at_ms = previous.ttl_started_at_ms.or(entry.ttl_started_at_ms);
            entry.last_verified_at_ms = previous.last_verified_at_ms;
            entry.requires_reverification = previous.requires_reverification;
            entry
                .repo_fingerprint
                .clone_from(&previous.repo_fingerprint);
            entry.references.clone_from(&previous.references);
        }
        None => {}
    }
    if entry.revision == 1
        && entry.volatility == MemoryVolatility::Static
        && entry.last_verified_at_ms.is_none()
    {
        entry.last_verified_at_ms = Some(now_ms);
    }
    entry.validate()
}

fn applied_operation(
    kind: WriteOpKind,
    entry: &MemoryEntry,
    bytes: &[u8],
    prior: Option<&MemoryEntry>,
) -> AppliedOperation {
    AppliedOperation {
        kind,
        id: entry.id.clone(),
        name: entry.name.clone(),
        entry_revision: entry.revision,
        entry_digest: content_digest(bytes),
        prior_entry: prior.cloned(),
    }
}

pub(super) fn check_total_bytes(
    entries: &BTreeMap<String, MemoryEntry>,
    limit: u64,
) -> MemoryResult<u64> {
    let used = entries
        .values()
        .map(|entry| entry.to_file_bytes().len() as u64)
        .sum::<u64>();
    if used > limit {
        return Err(MemoryError::BudgetExceeded {
            used,
            limit,
            extra: used - limit,
        });
    }
    Ok(used)
}

mod commit;
pub(super) use commit::commit_topics_with_audit;
fn target_id(operation: &WriteOperation) -> Option<&str> {
    match operation {
        WriteOperation::Add(_) => None,
        WriteOperation::Replace { id, .. }
        | WriteOperation::ReplaceIfUnchanged { id, .. }
        | WriteOperation::Remove { id }
        | WriteOperation::Patch { id, .. } => Some(id),
    }
}

fn unique_id(
    name: &str,
    existing: &BTreeMap<String, MemoryEntry>,
    blocked: &BTreeMap<String, MemoryError>,
    retired_ids: &HashSet<String>,
) -> String {
    let occupied = |id: &str| {
        existing.contains_key(id) || blocked.contains_key(id) || retired_ids.contains(id)
    };
    let base = slugify(name);
    if !occupied(&base) {
        return base;
    }
    for suffix in 2..=u32::MAX {
        let candidate = format!("{base}-{suffix}");
        let candidate = if candidate.len() > 64 {
            let keep = 64 - suffix.to_string().len() - 1;
            format!("{}-{suffix}", &base[..keep.min(base.len())])
        } else {
            candidate
        };
        if !occupied(&candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", uuid_suffix())
}

fn uuid_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

fn count_occurrences(text: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    text.match_indices(needle).count()
}
