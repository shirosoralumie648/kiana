use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::entry::{MemoryEntry, content_digest, is_valid_id};
use crate::error::{MemoryError, MemoryResult, io_error};
use crate::index::render_index;
use crate::sync_engine::SyncScope;
use crate::sync_layers::{MemoryLayer, MemorySyncEnvelope};

use super::manifest::system_time_millis;
use super::write_batch::{check_total_bytes, commit_topics_with_audit};
use super::{ForgottenEntry, MemoryStore, atomic_write, read_tombstones};

pub(crate) enum SyncApplyOutcome {
    Conflict,
    Unchanged,
    Written,
}

impl MemoryStore {
    /// 取同一存储锁下的正文与墓碑快照。正文格式不携带本机存储修订号。
    pub(crate) fn sync_snapshot(
        &self,
        scope: &SyncScope,
        device_id: &str,
    ) -> MemoryResult<Vec<MemorySyncEnvelope>> {
        self.verify_sync_scope(scope)?;
        self.with_read_lock(|back_up_corrupt| {
            self.sync_snapshot_locked(scope, device_id, back_up_corrupt)
        })
    }

    fn sync_snapshot_locked(
        &self,
        scope: &SyncScope,
        device_id: &str,
        back_up_corrupt: bool,
    ) -> MemoryResult<Vec<MemorySyncEnvelope>> {
        let (layer, project_id) = scope.layer_and_project();
        let mut by_id = BTreeMap::new();
        for record in read_tombstones(&self.paths.tombstone_path)? {
            let envelope = MemorySyncEnvelope {
                entry_id: record.entry_id,
                layer,
                project_id: project_id.map(str::to_owned),
                device_id: device_id.to_owned(),
                revision: 1,
                updated_at_ms: record.forgotten_at_ms,
                content_sha256: content_digest(b""),
                tombstone: true,
                payload: None,
            };
            by_id.insert(envelope.entry_id.clone(), envelope);
        }
        for entry in self.load_entries_with_backups(back_up_corrupt)?.entries {
            if by_id.contains_key(&entry.id) {
                continue;
            }
            let path = self.paths.entry_path(&entry.id);
            let updated_at_ms = if let Some(updated) = entry.updated_at_ms.or(entry.created_at_ms) {
                updated
            } else {
                let modified = fs::symlink_metadata(&path)
                    .and_then(|metadata| metadata.modified())
                    .map_err(|error| io_error(&path, error))?;
                system_time_millis(modified)
            };
            let payload = canonical_payload(&entry);
            let envelope = MemorySyncEnvelope {
                entry_id: entry.id,
                layer,
                project_id: project_id.map(str::to_owned),
                device_id: device_id.to_owned(),
                revision: entry.revision,
                updated_at_ms,
                content_sha256: content_digest(&payload),
                tombstone: false,
                payload: Some(String::from_utf8(payload).expect("memory entry bytes are UTF-8")),
            };
            by_id.insert(envelope.entry_id.clone(), envelope);
        }
        Ok(by_id.into_values().collect())
    }

    pub(crate) fn verify_sync_scope(&self, scope: &SyncScope) -> MemoryResult<()> {
        let (layer, project) = scope.layer_and_project();
        self.check_sync_binding(layer, project)
    }

    /// 原子检查本机快照并提交通过同步策略和信封校验的入站更改。
    pub(crate) fn apply_sync_envelope(
        &self,
        expected: Option<&MemorySyncEnvelope>,
        incoming: &MemorySyncEnvelope,
        now_ms: u64,
        audit: impl FnOnce(u64, &[ForgottenEntry]) -> MemoryResult<()>,
    ) -> MemoryResult<SyncApplyOutcome> {
        self.check_sync_binding(incoming.layer, incoming.project_id.as_deref())?;
        if !is_valid_id(&incoming.entry_id) {
            return Err(MemoryError::InvalidArgument("invalid sync entry id".into()));
        }
        let _lock = self.lock()?;
        let id = &incoming.entry_id;
        let path = self.paths.entry_path(id);
        let tombstoned = read_tombstones(&self.paths.tombstone_path)?
            .iter()
            .any(|record| record.entry_id == *id);
        let loaded = self.load_entries_locked()?;
        if loaded.blocked.contains_key(id) || !topic_path_is_writable(&path)? {
            return Ok(SyncApplyOutcome::Conflict);
        }
        let mut by_id: BTreeMap<_, _> = loaded
            .entries
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        let current = by_id.get(id);
        if !matches_expected(current, tombstoned, expected, incoming) {
            return Ok(SyncApplyOutcome::Conflict);
        }
        if tombstoned {
            return Ok(if incoming.tombstone {
                SyncApplyOutcome::Unchanged
            } else {
                SyncApplyOutcome::Conflict
            });
        }
        let current_revision = self
            .read_index_for_write()?
            .map_or(0, |index| index.revision);
        if incoming.tombstone {
            self.forget_loaded(
                id,
                "remote-sync",
                now_ms,
                current_revision,
                by_id,
                |report| audit(report.revision, &report.removed),
            )?;
            Ok(SyncApplyOutcome::Written)
        } else {
            let mut entry = decode_sync_entry(incoming)?;
            entry.revision = current.map_or(1, |entry| entry.revision.saturating_add(1));
            if by_id
                .values()
                .any(|other| other.id != *id && other.name == entry.name)
            {
                return Err(MemoryError::EntryExists(entry.name));
            }
            let bytes = entry.to_file_bytes();
            by_id.insert(entry.id.clone(), entry);
            check_total_bytes(&by_id, self.config.limits.max_total_bytes)?;
            let revision = current_revision.saturating_add(1);
            commit_topics_with_audit(
                &self.paths,
                BTreeMap::from([(path, Some(bytes))]),
                || {
                    let entries = self.index_entries(by_id.into_values());
                    let index = render_index(&entries, revision, &self.config.limits);
                    atomic_write(&self.paths.index_path, index.content.as_bytes())
                },
                |_| audit(revision, &[]),
            )?;
            Ok(SyncApplyOutcome::Written)
        }
    }

    fn check_sync_binding(&self, layer: MemoryLayer, project: Option<&str>) -> MemoryResult<()> {
        if self.layer() == layer
            && matches!(layer, MemoryLayer::UserGlobal | MemoryLayer::ProjectShared)
            && (self.paths.workspace().is_none()
                || self
                    .paths
                    .repo_fingerprint()
                    .is_some_and(|expected| Some(expected) == project))
        {
            self.paths
                .verify_sync_storage_location()
                .map_err(|error| io_error(&self.paths.root, error))?;
            return Ok(());
        }
        Err(MemoryError::InvalidArgument(
            "sync layer or project is outside the store binding".into(),
        ))
    }
}

pub(crate) fn valid_sync_payload(envelope: &MemorySyncEnvelope) -> bool {
    is_valid_id(&envelope.entry_id)
        && if envelope.tombstone {
            envelope.payload.is_none()
        } else {
            decode_sync_entry(envelope).is_ok()
        }
}

fn canonical_payload(entry: &MemoryEntry) -> Vec<u8> {
    let mut entry = entry.clone();
    entry.revision = 1;
    entry.to_file_bytes()
}

pub(crate) fn decode_sync_entry(envelope: &MemorySyncEnvelope) -> MemoryResult<MemoryEntry> {
    let invalid = || MemoryError::InvalidArgument("invalid canonical sync payload".into());
    let payload = envelope.payload.as_deref().ok_or_else(invalid)?.as_bytes();
    let entry = MemoryEntry::from_file_bytes(payload).map_err(|_| invalid())?;
    if entry.id != envelope.entry_id || entry.revision != 1 || entry.to_file_bytes() != payload {
        return Err(invalid());
    }
    Ok(entry)
}

fn matches_expected(
    current: Option<&MemoryEntry>,
    tombstoned: bool,
    expected: Option<&MemorySyncEnvelope>,
    incoming: &MemorySyncEnvelope,
) -> bool {
    let Some(expected) = expected else {
        return !tombstoned && current.is_none();
    };
    if expected.entry_id != incoming.entry_id
        || expected.layer != incoming.layer
        || expected.project_id != incoming.project_id
        || expected.tombstone != tombstoned
    {
        return false;
    }
    tombstoned
        || current.is_some_and(|entry| {
            expected.revision == entry.revision
                && expected.content_sha256 == content_digest(&canonical_payload(entry))
        })
}

fn topic_path_is_writable(path: &Path) -> MemoryResult<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(io_error(path, error)),
    }
}
