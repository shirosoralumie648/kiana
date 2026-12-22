use std::collections::BTreeMap;

use crate::entry::{EntryMetadataChange, content_digest};
use crate::error::{MemoryError, MemoryResult};
use crate::store::{StoreRebuildOutcome, StoreSnapshot, WriteBatch, WriteOpKind, WriteReport};

use super::{
    AUDIT_FORMAT_VERSION, AuditRecord, MemoryService, RebuildReport, WriteIntent, WriteRequest,
    WriteSource,
};

impl MemoryService {
    /// Change recall visibility for one explicitly identified entry. A caller holding
    /// a prior selection can pass its revision to reject edits made since inspection.
    /// None releases the hold, Some(0) waits for explicit release.
    pub fn set_recall_hold(
        &self,
        id: &str,
        expected_revision: u64,
        until_ms: Option<u64>,
        now_ms: u64,
    ) -> MemoryResult<WriteReport> {
        self.ensure_writes()?;
        if until_ms.is_some_and(|end| end != 0 && end <= now_ms) {
            return Err(MemoryError::InvalidArgument(
                "Recall hold must end in the future".into(),
            ));
        }
        let entry = self.store.read_entry(id)?;
        if entry.revision != expected_revision {
            return Err(MemoryError::PinnedEntryChanged {
                entry: id.to_owned(),
            });
        }
        let batch = WriteBatch::new().replace_if_unchanged(
            id,
            content_digest(&entry.to_file_bytes()),
            entry.to_draft(),
        );
        self.apply_with_metadata(
            batch,
            WriteSource::User,
            &BTreeMap::from([(0, EntryMetadataChange::RecallHold(until_ms))]),
        )
    }

    /// Change only the user-confirmed applicability of a preference.
    pub fn set_preference_scope(
        &self,
        id: &str,
        expected_revision: u64,
        scope: Option<crate::entry::PreferenceScope>,
    ) -> MemoryResult<WriteReport> {
        self.ensure_writes()?;
        let entry = self.store.read_entry(id)?;
        if entry.revision != expected_revision {
            return Err(MemoryError::PinnedEntryChanged {
                entry: id.to_owned(),
            });
        }
        let batch = WriteBatch::new().replace_if_unchanged(
            id,
            content_digest(&entry.to_file_bytes()),
            entry.to_draft(),
        );
        self.apply_with_metadata(
            batch,
            WriteSource::User,
            &BTreeMap::from([(0, EntryMetadataChange::PreferenceScope(scope))]),
        )
    }

    /// Confirm an entry again, checking its live citations before committing a new revision.
    /// A changed fact can be corrected via `remember` with a replacement and fresh references.
    pub fn revalidate(&self, id: &str, now_ms: u64) -> MemoryResult<WriteReport> {
        self.ensure_writes()?;
        let entry = self.store.read_entry(id)?;
        let batch = WriteBatch::new().replace_if_unchanged(
            id,
            content_digest(&entry.to_file_bytes()),
            entry.to_draft(),
        );
        self.apply_with_metadata(
            batch,
            WriteSource::User,
            &BTreeMap::from([(0, EntryMetadataChange::Refresh { now_ms })]),
        )
    }

    /// 维护入口：重建索引（同样经过权限 gate 与审计）。
    pub fn rebuild_index(&self, now_ms: u64) -> MemoryResult<StoreSnapshot> {
        self.rebuild_index_with(now_ms, false)
            .map(|report| report.snapshot)
    }

    /// 重建索引。仅在 `force` 为 true 时允许替换不支持的索引版本。
    pub fn rebuild_index_with(&self, now_ms: u64, force: bool) -> MemoryResult<RebuildReport> {
        self.rebuild_index_from(now_ms, force, WriteSource::User)
    }

    pub(crate) fn rebuild_index_from(
        &self,
        now_ms: u64,
        force: bool,
        source: WriteSource,
    ) -> MemoryResult<RebuildReport> {
        self.ensure_writes()?;
        self.store.require_existing_scope()?;
        let request = WriteRequest {
            scope: self.store.paths().scope,
            source,
            intents: vec![WriteIntent {
                kind: WriteOpKind::Add,
                id: None,
                name: Some("MEMORY.md".into()),
            }],
        };
        if let Err(denied) = self.authorize_write(&request) {
            self.audit_rejected_request(&request, now_ms, &denied)?;
            return Err(denied);
        }
        let StoreRebuildOutcome {
            snapshot,
            changed,
            backup,
            scan_errors,
        } = match self.store.rebuild_index_at(now_ms, force) {
            Ok(outcome) => outcome,
            Err(error @ MemoryError::LockTimeout { .. }) => return Err(error),
            Err(error) => {
                self.audit_rejected_request(&request, now_ms, &error)?;
                return Err(error);
            }
        };
        if changed {
            self.audit_record(AuditRecord {
                version: AUDIT_FORMAT_VERSION,
                ts_ms: now_ms,
                scope: self.store.paths().scope.as_str().to_string(),
                source: source.as_str().to_string(),
                op: "rebuild_index".into(),
                entry: None,
                name: Some("MEMORY.md".into()),
                outcome: "applied".into(),
                reason: None,
                revision: Some(snapshot.revision),
                redactions: 0,
            })?;
        }
        Ok(RebuildReport {
            snapshot,
            changed,
            backup,
            scan_errors,
        })
    }
}
