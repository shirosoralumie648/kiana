use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use super::{
    AUDIT_FORMAT_VERSION, AuditRecord, MemoryService, WriteIntent, WriteRequest, WriteSource,
    now_millis, redact, redact_draft,
};
use crate::config::{DEFAULT_MAX_TOTAL_BYTES, MemoryPreset};
use crate::entry::{
    EntryMetadataChange, MAX_REFERENCES, MemoryEntry, MemoryEntryDraft, MemoryWriteMetadata,
    content_digest,
};
use crate::error::{MemoryError, MemoryResult};
use crate::redact::{RedactionSummary, redact_secrets};
use crate::store::{ForgetReport, WriteBatch, WriteOpKind, WriteReport};
use crate::sync_layers::MemoryLayer;

const REVIEW_TTL_MS: u64 = 15 * 60 * 1_000;
const UNDO_TTL_MS: u64 = 60 * 60 * 1_000;
const MAX_PENDING: usize = 32;
const MAX_UNDO: usize = 128;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// A committed new or updated memory in a receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WriteReceiptItem {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub updated: bool,
    /// Pass to `MemoryService::undo` during this service's lifetime.
    pub undo_id: String,
}

/// Compact write feedback for hosts to render without interrupting the conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WriteReceiptCapsule {
    pub layer: MemoryLayer,
    pub revision: u64,
    pub entries: Vec<WriteReceiptItem>,
    pub redactions: usize,
}

/// Redacted preview of a write awaiting approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingApproval {
    pub id: String,
    pub layer: MemoryLayer,
    pub target_id: Option<String>,
    pub title: String,
    pub description: String,
    pub body_preview: String,
    pub expires_at_ms: u64,
    pub redactions: usize,
}

/// Options for a host submitting a new or revised memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RememberOptions {
    pub target_id: Option<String>,
    pub source: WriteSource,
    /// Use when promoting a memory into a more broadly shared layer.
    pub require_approval: bool,
    pub metadata: MemoryWriteMetadata,
}

impl Default for RememberOptions {
    fn default() -> Self {
        Self {
            target_id: None,
            source: WriteSource::User,
            require_approval: false,
            metadata: MemoryWriteMetadata::default(),
        }
    }
}

/// A completed write or a preview requiring user approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RememberOutcome {
    Committed(WriteReceiptCapsule),
    Pending(PendingApproval),
}

#[derive(Default)]
pub(super) struct ManagementState {
    pending: BTreeMap<String, StagedCandidate>,
    undo: VecDeque<(String, UndoAction)>,
    receipts: VecDeque<WriteReceiptCapsule>,
}

struct StagedCandidate {
    preview: PendingApproval,
    batch: WriteBatch,
    metadata: BTreeMap<usize, EntryMetadataChange>,
    redactions: RedactionSummary,
    bytes: u64,
}

struct UndoAction {
    id: String,
    digest: String,
    previous: Option<MemoryEntry>,
    expires_at_ms: u64,
}

impl MemoryService {
    /// Record a memory explicitly, using the current scope and workspace policy.
    pub fn remember(&self, draft: MemoryEntryDraft) -> MemoryResult<RememberOutcome> {
        self.remember_with(draft, RememberOptions::default())
    }

    /// Record or revise a memory, optionally supplying code references or requiring approval.
    pub fn remember_with(
        &self,
        draft: MemoryEntryDraft,
        options: RememberOptions,
    ) -> MemoryResult<RememberOutcome> {
        self.ensure_writes()?;
        let proposed = matches!(options.source, WriteSource::Tool | WriteSource::Extraction);
        let preset = self.store.config().preset;
        if proposed && preset == MemoryPreset::Manual {
            return Err(MemoryError::PermissionDenied {
                reason: "manual memory requires an explicit user write".into(),
            });
        }
        let mut summary = RedactionSummary::default();
        let redacted = redact_draft(draft.clone(), &mut summary);
        redacted.validate()?;
        if options.metadata.references.len() > MAX_REFERENCES {
            return Err(MemoryError::InvalidArgument(
                "too many memory references".into(),
            ));
        }
        let needs_review = options.require_approval
            || (preset == MemoryPreset::Strict && proposed)
            || summary.replacements > 0;
        let metadata = BTreeMap::from([(0, EntryMetadataChange::Write(options.metadata))]);
        let previous_digest = options
            .target_id
            .as_ref()
            .map(|id| {
                self.store
                    .read_entry(id)
                    .map(|entry| content_digest(&entry.to_file_bytes()))
            })
            .transpose()?;
        let make_batch = |entry| match (&options.target_id, previous_digest) {
            (Some(id), Some(digest)) => WriteBatch::new().replace_if_unchanged(id, digest, entry),
            _ => WriteBatch::new().add(entry),
        };
        if needs_review {
            return self
                .stage_candidate(
                    redacted.clone(),
                    options.target_id.clone(),
                    make_batch(redacted),
                    metadata,
                    summary,
                )
                .map(RememberOutcome::Pending);
        }
        let report = self.apply_with_metadata(make_batch(draft), options.source, &metadata)?;
        committed_receipt(report).map(RememberOutcome::Committed)
    }

    fn stage_candidate(
        &self,
        entry: MemoryEntryDraft,
        target_id: Option<String>,
        batch: WriteBatch,
        metadata: BTreeMap<usize, EntryMetadataChange>,
        redactions: RedactionSummary,
    ) -> MemoryResult<PendingApproval> {
        let now = now_millis();
        let revision = self.store_snapshot()?.revision;
        let bytes = entry.body.len() as u64
            + entry
                .derived_from
                .iter()
                .map(|id| id.len() as u64)
                .sum::<u64>();
        let preview = PendingApproval {
            id: unique_id("approval", now),
            layer: self.store.layer(),
            target_id,
            title: entry.name,
            description: entry.description,
            body_preview: entry.body.chars().take(512).collect(),
            expires_at_ms: now.saturating_add(REVIEW_TTL_MS),
            redactions: redactions.replacements,
        };
        let mut state = self.management_state();
        state
            .pending
            .retain(|_, candidate| candidate.preview.expires_at_ms > now);
        let queued_bytes: u64 = state
            .pending
            .values()
            .map(|candidate| candidate.bytes)
            .sum();
        if state.pending.len() >= MAX_PENDING
            || queued_bytes.saturating_add(bytes)
                > DEFAULT_MAX_TOTAL_BYTES.min(self.store.config().limits.max_total_bytes)
        {
            return Err(MemoryError::InvalidArgument(
                "memory approval queue is full".into(),
            ));
        }
        state.pending.insert(
            preview.id.clone(),
            StagedCandidate {
                preview: preview.clone(),
                batch: batch.expected(revision),
                metadata,
                redactions,
                bytes,
            },
        );
        Ok(preview)
    }

    /// Return the previews of currently pending writes.
    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        let now = now_millis();
        let mut state = self.management_state();
        state
            .pending
            .retain(|_, candidate| candidate.preview.expires_at_ms > now);
        if self.ensure_enabled().is_err() {
            return Vec::new();
        }
        state
            .pending
            .values()
            .map(|candidate| candidate.preview.clone())
            .collect()
    }

    /// Approve the pinned candidate through the current write gate.
    pub fn approve_pending(&self, id: &str) -> MemoryResult<WriteReceiptCapsule> {
        self.ensure_writes()?;
        let candidate = self.take_candidate(id)?;
        let report = self.apply_with_redactions(
            candidate.batch,
            WriteSource::Approval,
            &candidate.metadata,
            candidate.redactions,
        )?;
        committed_receipt(report)
    }

    /// Discard a proposal's content and record the decision.
    pub fn reject_pending(&self, id: &str) -> MemoryResult<()> {
        self.ensure_writes()?;
        let candidate = self.take_candidate(id)?;
        self.audit_record(AuditRecord {
            version: AUDIT_FORMAT_VERSION,
            ts_ms: now_millis(),
            scope: self.store.paths().scope.as_str().into(),
            source: WriteSource::User.as_str().into(),
            op: "approval".into(),
            entry: candidate.preview.target_id,
            name: None,
            outcome: "rejected".into(),
            reason: Some("pending memory declined".into()),
            revision: None,
            redactions: candidate.preview.redactions,
        })
    }

    fn take_candidate(&self, id: &str) -> MemoryResult<StagedCandidate> {
        let now = now_millis();
        let mut state = self.management_state();
        state
            .pending
            .retain(|_, candidate| candidate.preview.expires_at_ms > now);
        state
            .pending
            .remove(id)
            .ok_or_else(|| MemoryError::StagedApprovalNotFound(id.into()))
    }

    /// Read receipts accumulated by this service, including background writes.
    pub fn drain_write_receipts(&self) -> Vec<WriteReceiptCapsule> {
        if self.ensure_enabled().is_err() {
            return Vec::new();
        }
        self.management_state().receipts.drain(..).collect()
    }

    /// Forget a reviewed topic and its descendants only if the root still
    /// matches the canonical entry the user saw. The policy gate is evaluated
    /// again before the digest comparison inside the normal forget transaction.
    pub fn forget_if_unchanged(
        &self,
        id: &str,
        expected_digest: &str,
        reason: &str,
        now_ms: u64,
        source: WriteSource,
    ) -> MemoryResult<ForgetReport> {
        self.forget_entry(id, reason, now_ms, source, Some(expected_digest))
    }

    /// Revert a committed addition or update if that entry is still unchanged.
    pub fn undo(&self, undo_id: &str) -> MemoryResult<()> {
        self.ensure_writes()?;
        let action = self.take_undo(undo_id)?;
        if let Some(previous) = action.previous {
            let batch = WriteBatch::new().replace_if_unchanged(
                action.id,
                action.digest,
                previous.to_draft(),
            );
            let metadata = BTreeMap::from([(0, EntryMetadataChange::Restore(Box::new(previous)))]);
            self.apply_with_metadata(batch, WriteSource::User, &metadata)?;
        } else {
            self.forget_entry(
                &action.id,
                "withdrawn through memory receipt",
                now_millis(),
                WriteSource::User,
                Some(&action.digest),
            )?;
        }
        Ok(())
    }

    fn take_undo(&self, id: &str) -> MemoryResult<UndoAction> {
        let now = now_millis();
        let mut state = self.management_state();
        state.undo.retain(|(_, action)| action.expires_at_ms > now);
        state
            .undo
            .iter()
            .position(|(key, _)| key == id)
            .and_then(|index| state.undo.remove(index))
            .map(|(_, action)| action)
            .ok_or_else(|| {
                MemoryError::InvalidArgument("memory undo is no longer available".into())
            })
    }

    /// Search the current layer by ID, title, description or body. An empty query lists entries.
    pub fn search(&self, query: &str) -> MemoryResult<Vec<MemoryEntry>> {
        self.ensure_enabled()?;
        let query = query.trim().to_lowercase();
        let (entries, _) = self.store.inspect_entries()?;
        let mut matches = entries
            .into_iter()
            .filter_map(|entry| {
                let score = usize::from(entry.id == query) * 8
                    + usize::from(entry.name.to_lowercase().contains(&query)) * 4
                    + usize::from(entry.description.to_lowercase().contains(&query)) * 2
                    + usize::from(entry.body.to_lowercase().contains(&query));
                (score > 0).then_some((score, entry))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(matches.into_iter().map(|(_, entry)| entry).collect())
    }

    /// Clear topics and the derived summary in this layer, retaining deletion tombstones.
    pub fn clear(&self, reason: &str) -> MemoryResult<ForgetReport> {
        self.ensure_writes()?;
        self.store.check_clear_paths()?;
        let now = now_millis();
        let (entries, _) = self.store.inspect_entries()?;
        let ids: Vec<_> = entries.into_iter().map(|entry| entry.id).collect();
        let intents = if ids.is_empty() {
            vec![remove_intent(None)]
        } else {
            ids.iter()
                .map(|id| remove_intent(Some(id.clone())))
                .collect()
        };
        let request = WriteRequest {
            scope: self.store.paths().scope,
            source: WriteSource::User,
            intents,
        };
        let summary = redact_secrets(reason);
        let result = self.authorize_write(&request).and_then(|()| {
            self.store
                .clear_entries(&ids, &summary.text, now, |report| {
                    self.audit_forget(report, None, request.source, now, summary.replacements)
                })
        });
        match result {
            Ok(mut report) => {
                *self.management_state() = ManagementState::default();
                report.redaction_summary.record(summary);
                Ok(report)
            }
            Err(error) => {
                self.audit_rejected_request(&request, now, &error)?;
                Err(error)
            }
        }
    }

    fn management_state(&self) -> MutexGuard<'_, ManagementState> {
        self.receipts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn decorate_write_report(&self, report: &mut WriteReport) {
        let mut state = self.management_state();
        let now = now_millis();
        let entries = record_undo(&mut state, report, now);
        if entries.is_empty() {
            return;
        }
        let receipt = WriteReceiptCapsule {
            layer: self.store.layer(),
            revision: report.revision,
            entries,
            redactions: report.redactions,
        };
        state.receipts.push_back(receipt.clone());
        if state.receipts.len() > MAX_UNDO {
            state.receipts.pop_front();
        }
        report.receipt = Some(receipt);
    }
}

fn record_undo(
    state: &mut ManagementState,
    report: &mut WriteReport,
    now: u64,
) -> Vec<WriteReceiptItem> {
    let mut first = BTreeMap::new();
    for op in &mut report.applied {
        first
            .entry(op.id.clone())
            .or_insert_with(|| op.prior_entry.take());
        op.prior_entry = None;
    }
    let mut seen = BTreeSet::new();
    let mut receipts = Vec::new();
    for op in report.applied.iter().rev() {
        if !seen.insert(&op.id) || op.kind == WriteOpKind::Remove {
            continue;
        }
        let previous = first.remove(&op.id).flatten();
        let undo_id = unique_id("undo", now);
        receipts.push(WriteReceiptItem {
            id: op.id.clone(),
            title: redact(&op.name),
            revision: op.entry_revision,
            updated: previous.is_some(),
            undo_id: undo_id.clone(),
        });
        state.undo.push_back((
            undo_id,
            UndoAction {
                id: op.id.clone(),
                digest: op.entry_digest.clone(),
                previous,
                expires_at_ms: now.saturating_add(UNDO_TTL_MS),
            },
        ));
    }
    state.undo.retain(|(_, action)| action.expires_at_ms > now);
    state
        .undo
        .drain(..state.undo.len().saturating_sub(MAX_UNDO));
    receipts.reverse();
    receipts
}

fn committed_receipt(report: WriteReport) -> MemoryResult<WriteReceiptCapsule> {
    report.receipt.ok_or_else(|| {
        MemoryError::InvalidArgument("memory write did not produce a receipt".into())
    })
}

fn remove_intent(id: Option<String>) -> WriteIntent {
    WriteIntent {
        kind: WriteOpKind::Remove,
        id,
        name: None,
    }
}

fn unique_id(kind: &str, now: u64) -> String {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{kind}-{now:x}-{id:x}")
}
