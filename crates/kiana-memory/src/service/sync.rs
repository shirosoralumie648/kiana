use crate::error::{MemoryError, MemoryResult};
use crate::store::{SyncApplyOutcome, WriteOpKind, decode_sync_entry};
use crate::sync_layers::{MemorySyncEnvelope, SyncMergeOutcome, merge_inbound_envelope};

use super::{
    AUDIT_FORMAT_VERSION, AuditRecord, MemoryService, WriteIntent, WriteRequest, WriteSource,
    now_millis, redact,
};

impl MemoryService {
    /// 通过同一权限门禁和审计日志提交入站同步或已批准访客提议。
    pub(crate) fn apply_sync_envelope(
        &self,
        expected: Option<&MemorySyncEnvelope>,
        incoming: &MemorySyncEnvelope,
    ) -> MemoryResult<bool> {
        self.ensure_writes()?;
        // Do not redact the envelope in place: its digest pins the approved bytes.
        if !matches!(
            merge_inbound_envelope(None, incoming),
            SyncMergeOutcome::Applied(_)
        ) {
            return Err(MemoryError::InvalidArgument("invalid sync envelope".into()));
        }
        let (kind, name) = if incoming.tombstone {
            (WriteOpKind::Remove, None)
        } else {
            let kind = if expected.is_some() {
                WriteOpKind::Replace
            } else {
                WriteOpKind::Add
            };
            (kind, Some(decode_sync_entry(incoming)?.name))
        };
        let scope = self.store.paths().scope;
        let request = WriteRequest {
            scope,
            source: WriteSource::Sync,
            intents: vec![WriteIntent {
                kind,
                id: Some(incoming.entry_id.clone()),
                name: name.clone(),
            }],
        };
        let now_ms = now_millis();
        let mut record = AuditRecord {
            version: AUDIT_FORMAT_VERSION,
            ts_ms: now_ms,
            scope: scope.as_str().to_owned(),
            source: WriteSource::Sync.as_str().to_owned(),
            op: if incoming.tombstone {
                "forget"
            } else {
                kind.as_str()
            }
            .to_owned(),
            entry: Some(incoming.entry_id.clone()),
            name,
            outcome: "rejected".into(),
            reason: None,
            revision: None,
            redactions: 0,
        };
        let outcome = self.authorize_write(&request).and_then(|()| {
            self.store
                .apply_sync_envelope(expected, incoming, now_ms, |revision, removed| {
                    let applied = AuditRecord {
                        outcome: "applied".into(),
                        revision: Some(revision),
                        ..record.clone()
                    };
                    let mut records = removed
                        .iter()
                        .filter(|entry| entry.id != incoming.entry_id)
                        .map(|entry| AuditRecord {
                            entry: Some(entry.id.clone()),
                            name: Some(redact(&entry.name)),
                            reason: Some(redact(&entry.reason)),
                            ..applied.clone()
                        })
                        .collect::<Vec<_>>();
                    records.push(applied);
                    self.audit_records(&records)
                })
        });
        match outcome {
            Err(error) => {
                record.reason = Some(redact(&error.to_string()));
                self.audit_record(record)?;
                Err(error)
            }
            Ok(SyncApplyOutcome::Conflict) => {
                record.reason = Some("local memory changed or could not be read".into());
                self.audit_record(record)?;
                Ok(false)
            }
            Ok(SyncApplyOutcome::Unchanged | SyncApplyOutcome::Written) => Ok(true),
        }
    }
}
