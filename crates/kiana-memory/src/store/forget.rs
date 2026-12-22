use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::config::ScopePaths;
use crate::entry::{MemoryEntry, content_digest, is_valid_id};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::render_index;
use crate::redact::redact;

use super::write_batch::commit_topics_with_audit;
use super::{
    ForgetReport, ForgottenEntry, MemoryStore, TOMBSTONE_FORMAT_VERSION, TombstoneRecord,
    atomic_write,
};

impl MemoryStore {
    /// 遗忘条目：写墓碑（不含正文）、删除文件、级联删除 `derived_from` 后代。
    pub(crate) fn forget(
        &self,
        id: &str,
        reason: &str,
        now_ms: u64,
        expected_digest: Option<&str>,
        audit: impl FnOnce(&ForgetReport) -> MemoryResult<()>,
    ) -> MemoryResult<ForgetReport> {
        if !is_valid_id(id) {
            return Err(MemoryError::InvalidArgument(format!(
                "invalid entry id `{id}`"
            )));
        }
        let _lock = self.lock()?;
        let parsed = self.read_index_for_write()?;
        let current_revision = parsed.as_ref().map(|parsed| parsed.revision).unwrap_or(0);
        let mut loaded = self.load_entries_locked()?;
        if let Some(error) = loaded.blocked.remove(id) {
            return Err(error);
        }
        let by_id: BTreeMap<_, _> = loaded
            .entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        if let Some(digest) = expected_digest
            && !by_id
                .get(id)
                .is_some_and(|entry| content_digest(&entry.to_file_bytes()) == digest)
        {
            return Err(MemoryError::PinnedEntryChanged { entry: id.into() });
        }
        // A local user can only forget an existing topic. Replication can
        // legitimately deliver a tombstone before the corresponding topic.
        if !by_id.contains_key(id) {
            return Err(MemoryError::EntryNotFound(id.to_owned()));
        }
        self.forget_loaded(id, reason, now_ms, current_revision, by_id, audit)
    }

    pub(crate) fn clear_entries(
        &self,
        approved_ids: &[String],
        reason: &str,
        now_ms: u64,
        audit: impl FnOnce(&ForgetReport) -> MemoryResult<()>,
    ) -> MemoryResult<ForgetReport> {
        self.check_clear_paths()?;
        let _lock = self.lock()?;
        let parsed = self.read_index_for_write()?;
        let revision = parsed.map_or(0, |index| index.revision);
        let loaded = self.load_entries_locked()?;
        if let Some(error) = loaded.blocked.into_values().next() {
            return Err(error);
        }
        let mut entries = loaded.entries;
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        if !entries.iter().map(|entry| &entry.id).eq(approved_ids) {
            return Err(MemoryError::InvalidArgument(
                "memory changed while authorizing clear; review the scope and retry".into(),
            ));
        }
        let tombstones = entries
            .iter()
            .map(|entry| tombstone_record(&entry.id, Some(entry), reason, now_ms, Vec::new()))
            .collect();
        let removed = entries
            .into_iter()
            .map(|entry| (entry, reason.into()))
            .collect();
        self.commit_forget(removed, tombstones, revision, BTreeMap::new(), audit)
    }

    pub(crate) fn check_clear_paths(&self) -> MemoryResult<()> {
        for path in [
            &self.paths.root,
            &self.paths.topics_dir,
            &self.paths.state_dir,
            &self.paths.summary_path,
            &self.paths.lock_path,
        ] {
            check_scope_path(path)?;
        }
        Ok(())
    }

    /// 提交调用方在存储锁内加载的遗忘状态。远端可先于正文到达。
    pub(super) fn forget_loaded(
        &self,
        id: &str,
        reason: &str,
        now_ms: u64,
        current_revision: u64,
        mut by_id: BTreeMap<String, MemoryEntry>,
        audit: impl FnOnce(&ForgetReport) -> MemoryResult<()>,
    ) -> MemoryResult<ForgetReport> {
        let target = by_id.remove(id);
        let target_missing = target.is_none();
        let mut removed: Vec<_> = target
            .into_iter()
            .map(|entry| (entry, reason.to_owned()))
            .collect();

        let descendants = collect_descendants(&mut by_id, id);
        let cascaded_ids: Vec<_> = descendants
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect();
        removed.extend(descendants);

        let mut tombstones = Vec::with_capacity(removed.len() + usize::from(target_missing));
        if target_missing {
            tombstones.push(tombstone_record(
                id,
                None,
                reason,
                now_ms,
                cascaded_ids.clone(),
            ));
        }
        for (entry, removal_reason) in &removed {
            let cascaded = if entry.id == id {
                cascaded_ids.clone()
            } else {
                Vec::new()
            };
            tombstones.push(tombstone_record(
                &entry.id,
                Some(entry),
                removal_reason,
                now_ms,
                cascaded,
            ));
        }

        self.commit_forget(removed, tombstones, current_revision, by_id, audit)
    }

    fn commit_forget(
        &self,
        removed: Vec<(MemoryEntry, String)>,
        tombstones: Vec<TombstoneRecord>,
        current_revision: u64,
        remaining: BTreeMap<String, MemoryEntry>,
        audit: impl FnOnce(&ForgetReport) -> MemoryResult<()>,
    ) -> MemoryResult<ForgetReport> {
        let entries = self.index_entries(remaining.into_values());
        let revision = current_revision.saturating_add(1);
        let rendered = render_index(&entries, revision, &self.config.limits);
        let mut changes: BTreeMap<_, _> = removed
            .iter()
            .map(|(entry, _)| (self.paths.entry_path(&entry.id), None))
            .collect();
        // A summary has no per-fact provenance. Retire it with the deleted topics.
        changes.insert(self.paths.summary_path.clone(), None);
        if !tombstones.is_empty() {
            let path = &self.paths.tombstone_path;
            changes.insert(path.clone(), Some(tombstone_bytes(path, &tombstones)?));
        }
        commit_topics_with_audit(
            &self.paths,
            changes,
            || {
                atomic_write(&self.paths.index_path, rendered.content.as_bytes())?;
                Ok(ForgetReport {
                    removed: removed
                        .into_iter()
                        .map(|(entry, reason)| ForgottenEntry {
                            id: entry.id,
                            name: entry.name,
                            reason,
                        })
                        .collect(),
                    tombstone_ids: tombstones
                        .into_iter()
                        .map(|record| record.entry_id)
                        .collect(),
                    revision,
                    redaction_summary: Default::default(),
                })
            },
            audit,
        )
    }
}

pub(super) fn tombstone_record(
    id: &str,
    entry: Option<&MemoryEntry>,
    reason: &str,
    now_ms: u64,
    cascaded: Vec<String>,
) -> TombstoneRecord {
    let body = entry.map_or("", |entry| entry.body.as_str());
    TombstoneRecord {
        version: TOMBSTONE_FORMAT_VERSION,
        entry_id: id.to_owned(),
        name: redact(entry.map_or(id, |entry| entry.name.as_str())),
        path: ScopePaths::entry_relative_path(id),
        body_digest: content_digest(body.as_bytes()),
        body_bytes: body.len() as u64,
        reason: reason.to_owned(),
        forgotten_at_ms: now_ms,
        cascaded,
    }
}

fn collect_descendants(
    entries: &mut BTreeMap<String, MemoryEntry>,
    root_id: &str,
) -> Vec<(MemoryEntry, String)> {
    let mut frontier = vec![root_id.to_owned()];
    let mut descendants = Vec::new();
    while let Some(parent) = frontier.pop() {
        let child_ids: Vec<_> = entries
            .values()
            .filter(|entry| entry.derived_from.contains(&parent))
            .map(|entry| entry.id.clone())
            .collect();
        for child_id in child_ids {
            if let Some(child) = entries.remove(&child_id) {
                frontier.push(child_id);
                descendants.push((child, format!("derived_from:{parent}")));
            }
        }
    }
    descendants
}

pub(super) fn tombstone_bytes(path: &Path, records: &[TombstoneRecord]) -> MemoryResult<Vec<u8>> {
    check_scope_path(path)?;
    let mut bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(io_error(path, error)),
    };
    for record in records {
        bytes.extend(kiana_json::stringify(&serde_json::to_value(record)?).as_bytes());
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn check_scope_path(path: &Path) -> MemoryResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(MemoryError::InvalidArgument(format!(
                "refusing to modify symlinked memory path {}",
                path.display()
            )))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(path, error)),
    }
}

/// 读取 tombstone（测试/治理展示用）。
pub fn read_tombstones(path: &Path) -> MemoryResult<Vec<TombstoneRecord>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(path, error)),
    };
    let mut records = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record = serde_json::from_str(line).map_err(|error| {
            MemoryError::InvalidArgument(format!("invalid tombstone line {}: {error}", index + 1))
        })?;
        records.push(record);
    }
    Ok(records)
}

impl MemoryStore {
    /// 返回允许查找的历史边界。遗忘时间之前的会话没有逐消息排除证明，
    /// 存在失效或停用条目时也无法安全核对正文，因此返回 `None` 并拒绝查找。
    pub fn history_cutoff(&self, now: u64) -> MemoryResult<Option<u64>> {
        self.with_read_lock(|_| {
            let entries = self.load_entries_with_backups(false)?;
            if !entries.blocked.is_empty()
                || entries
                    .entries
                    .iter()
                    .any(|entry| entry.is_withheld_at(now))
            {
                return Ok(None);
            }
            let removed = read_tombstones(&self.paths.tombstone_path)?;
            Ok(Some(
                removed.iter().map(|r| r.forgotten_at_ms).max().unwrap_or(0),
            ))
        })
    }
}
