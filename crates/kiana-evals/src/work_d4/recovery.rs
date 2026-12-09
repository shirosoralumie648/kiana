//! 单机审批取消与副作用恢复。副作用准入与令牌消费共用 D0 提交，恢复按已提交的记录对账。

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::work_d1::AttemptKey;
use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{LedgerChange, LedgerRequest, LedgerSnapshot, WorkWriter};
use kiana_session::work_d0::{
    CommitError, CommitReceipt, Digest, WorkRevision, WorkUid, canonical_json_string,
};

use super::approval_v3::{
    ActionView, AdmissionError, ApprovalStoreV3, ApprovalV3Error, DecisionReceipt,
    PendingApprovalSummary, consume, decide,
};
use super::{
    ApprovalBindingV3, ApprovalId, ApprovalToken, Deadline, Decision, DecisionSeq, DenyReason,
    ExecutionPermit,
};

mod journal;

pub use journal::{
    EffectJournal, EffectJournalEntry, EffectOutcome, EffectReconciler, EffectReconciliationClass,
    EffectState, TargetEffectState,
};
use journal::{RecoveryProjection, WorkFence, invalid_journal, valid_transition};

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error("approval operation failed: {0}")]
    Approval(#[from] ApprovalV3Error),
    #[error("effect admission failed: {0}")]
    Admission(#[from] AdmissionError),
    #[error("recovery ledger commit failed")]
    Ledger(#[from] CommitError),
    #[error("recovery journal does not match the committed snapshot")]
    JournalMismatch,
    #[error("effect has no current execution permit")]
    NoExecutionPermit,
    #[error("effect reconciliation key must not be empty")]
    InvalidEffectKey,
    #[error("recovery must finish before admitting new effects")]
    RecoveryIncomplete,
    #[error("effect execution count is exhausted")]
    CountExhausted,
}

/// 在 S2 的同一次 Work 写入中补齐效果准入记录，并协调该引擎提交的修订。
struct ApprovalWriter<'a> {
    writer: &'a mut dyn WorkWriter,
    fences: &'a mut BTreeMap<WorkUid, WorkFence>,
    rebase: bool,
    cancelling: bool,
    admission: Option<EffectAdmission>,
}

struct EffectAdmission {
    token_id: Digest,
    binding: ApprovalBindingV3,
    class: EffectReconciliationClass,
    entry: Option<EffectJournalEntry>,
}

impl WorkWriter for ApprovalWriter<'_> {
    fn commit(
        &mut self,
        expected: WorkRevision,
        change: LedgerChange,
    ) -> Result<CommitReceipt, CommitError> {
        let LedgerChange::RecordAuditEvent {
            mut request,
            mut event,
        } = change
        else {
            return Err(CommitError::InvalidChange(
                "expected approval audit event".into(),
            ));
        };
        if self.rebase
            && let Some(fence) = self.fences.get(&request.work_uid)
            && (self.cancelling || fence.approval_revision == Some(expected))
        {
            // 仅跨过本引擎已提交的效果记录，外部写入仍由 D0 的 CAS 拦截。
            request.expected = fence.request.expected;
        }
        let effect = if let Some(admission) = &self.admission {
            let mut value = kiana_json::parse(&event).map_err(|_| invalid_journal())?;
            if value["kind"].as_str() != Some("work_d4.approval_consumed") {
                return Err(invalid_journal());
            }
            let effect = EffectJournalEntry {
                effect_key: value["effectKey"]
                    .as_str()
                    .ok_or_else(invalid_journal)?
                    .into(),
                work: admission.binding.work.clone(),
                run: admission.binding.run.clone(),
                attempt: admission.binding.attempt.clone(),
                token_id: admission.token_id.clone(),
                binding_digest: Digest(
                    value["bindingDigest"]
                        .as_str()
                        .ok_or_else(invalid_journal)?
                        .into(),
                ),
                state: EffectState::Admitted,
                class: admission.class.clone(),
                execution_count: 0,
            };
            value["effect"] = effect.wire();
            event = canonical_json_string(&value);
            Some(effect)
        } else {
            None
        };
        let receipt = self.writer.commit(
            request.expected,
            LedgerChange::RecordAuditEvent {
                request: request.clone(),
                event,
            },
        )?;
        request.expected = receipt.revision;
        self.fences.insert(
            request.work_uid.clone(),
            WorkFence {
                request,
                approval_revision: Some(receipt.revision),
            },
        );
        if let Some(admission) = &mut self.admission {
            admission.entry = effect;
        }
        Ok(receipt)
    }
}

type Compensation<'a> = Box<dyn FnMut(&EffectJournalEntry) -> EffectOutcome + 'a>;

/// 宿主通过本引擎持有 S2 审批存储与本进程的执行许可。
pub struct ApprovalRecoveryEngine<'a> {
    writer: &'a mut dyn WorkWriter,
    approvals: ApprovalStoreV3,
    pending: BTreeMap<ApprovalId, PendingApprovalSummary>,
    interrupted: BTreeMap<(WorkUid, RunId), bool>,
    permits: BTreeMap<String, ExecutionPermit>,
    fences: BTreeMap<WorkUid, WorkFence>,
    journal: EffectJournal,
    reconciler: Option<&'a mut dyn EffectReconciler>,
    compensations: BTreeMap<String, Compensation<'a>>,
    recovery_incomplete: bool,
}

impl<'a> ApprovalRecoveryEngine<'a> {
    pub fn new(writer: &'a mut dyn WorkWriter) -> Self {
        Self {
            writer,
            approvals: ApprovalStoreV3::new(),
            pending: BTreeMap::new(),
            interrupted: BTreeMap::new(),
            permits: BTreeMap::new(),
            fences: BTreeMap::new(),
            journal: EffectJournal::default(),
            reconciler: None,
            compensations: BTreeMap::new(),
            recovery_incomplete: false,
        }
    }

    pub fn set_reconciler(&mut self, reconciler: &'a mut dyn EffectReconciler) {
        self.reconciler = Some(reconciler);
    }

    pub fn register_compensation(
        &mut self,
        id: &str,
        handler: impl FnMut(&EffectJournalEntry) -> EffectOutcome + 'a,
    ) {
        self.compensations
            .insert(Digest::from_bytes(id.as_bytes()).0, Box::new(handler));
    }

    pub fn journal(&self) -> &EffectJournal {
        &self.journal
    }

    pub fn pending_summary(&self, id: &ApprovalId) -> Option<&PendingApprovalSummary> {
        self.pending.get(id)
    }

    pub fn begin_approval(
        &mut self,
        request: LedgerRequest,
        binding: ApprovalBindingV3,
        expires_at: Deadline,
    ) -> Result<PendingApprovalSummary, RecoveryError> {
        self.check_live(&binding)?;
        let mut writer = ApprovalWriter {
            writer: self.writer,
            fences: &mut self.fences,
            rebase: false,
            cancelling: false,
            admission: None,
        };
        let pending = self.approvals.begin_approval(
            &mut writer,
            request.expected,
            request,
            binding,
            expires_at,
        )?;
        self.pending
            .insert(pending.approval_id.clone(), pending.clone());
        Ok(pending)
    }

    pub fn decide(
        &mut self,
        id: &ApprovalId,
        expected: DecisionSeq,
        action: Decision,
        now_ms: u64,
    ) -> Result<DecisionReceipt, RecoveryError> {
        if self.recovery_incomplete {
            return Err(RecoveryError::RecoveryIncomplete);
        }
        if action != Decision::Cancel
            && self.pending.get(id).is_some_and(|pending| {
                self.interrupted
                    .contains_key(&(pending.work.clone(), pending.run.clone()))
            })
        {
            return Err(ApprovalV3Error::RunInactive.into());
        }
        let mut writer = ApprovalWriter {
            writer: self.writer,
            fences: &mut self.fences,
            rebase: true,
            cancelling: action == Decision::Cancel,
            admission: None,
        };
        let receipt = decide(
            &mut self.approvals,
            &mut writer,
            id,
            expected,
            action,
            now_ms,
        )?;
        self.pending.remove(id);
        Ok(receipt)
    }

    /// 在 D0 消费令牌并记录准入，随后可用返回的键派发本进程的效果。
    pub fn consume(
        &mut self,
        token: ApprovalToken,
        current: &ActionView,
        now_ms: u64,
        class: EffectReconciliationClass,
    ) -> Result<String, RecoveryError> {
        self.check_live(&token.binding)?;
        let mut writer = ApprovalWriter {
            writer: self.writer,
            fences: &mut self.fences,
            rebase: true,
            cancelling: false,
            admission: Some(EffectAdmission {
                token_id: Digest::from_bytes(token.id.as_str().as_bytes()),
                binding: current.binding.clone(),
                class: class.for_journal()?,
                entry: None,
            }),
        };
        let permit = consume(&mut self.approvals, &mut writer, token, current, now_ms)?;
        let effect = writer
            .admission
            .and_then(|admission| admission.entry)
            .ok_or_else(invalid_journal)?;
        let effect_key = permit.effect_key.clone();
        self.journal.entries.insert(effect_key.clone(), effect);
        self.permits.insert(effect_key.clone(), permit);
        Ok(effect_key)
    }

    /// 派发前提交未知状态。崩溃后该许可消失，只能走目标对账或补偿。
    pub fn execute_effect(
        &mut self,
        effect_key: &str,
        current: &ActionView,
        cancel: &CancellationToken,
        execute: impl FnOnce(&str, &CancellationToken) -> EffectOutcome,
    ) -> Result<(), RecoveryError> {
        self.check_live(&current.binding)?;
        let permit = self
            .permits
            .get(effect_key)
            .ok_or(RecoveryError::NoExecutionPermit)?;
        if cancel.is_cancelled()
            || !current.run_active
            || current.run_cancelled
            || current.wp04_denied
            || permit.binding != current.binding
        {
            return Err(RecoveryError::NoExecutionPermit);
        }
        let mut entry = self.journal.entries[effect_key].clone();
        self.record_dispatch(&mut entry, "execution_started")?;
        self.permits.remove(effect_key);
        if cancel.is_cancelled() {
            return Err(RecoveryError::NoExecutionPermit);
        }
        if execute(target_key(&entry), cancel) == EffectOutcome::Applied {
            self.record_state(entry, EffectState::Committed, "execution_committed")?;
        }
        Ok(())
    }

    /// 先撤销整个 Run 的执行能力，再用 S2 决定写线取消该 Run 的全部待批卡片。
    pub fn on_task_interrupt(
        &mut self,
        work: &WorkUid,
        run: &RunId,
        attempt: &AttemptKey,
        cancel: &CancellationToken,
    ) -> Result<Vec<DecisionReceipt>, RecoveryError> {
        if attempt.run != *run {
            return Err(ApprovalV3Error::InvalidBinding.into());
        }
        let key = (work.clone(), run.clone());
        let recorded = *self.interrupted.entry(key.clone()).or_default();
        cancel.cancel();
        self.permits
            .retain(|_, permit| permit.binding.work != *work || permit.binding.run != *run);
        if !recorded && self.fences.contains_key(work) {
            self.commit_event(
                work,
                &json!({
                    "kind": "work_d4.run_interrupted",
                    "run": run,
                }),
                true,
            )?;
            self.interrupted.insert(key, true);
        }
        let pending: Vec<_> = self
            .pending
            .values()
            .filter(|summary| summary.work == *work && summary.run == *run)
            .map(|summary| (summary.approval_id.clone(), summary.decision_seq))
            .collect();
        pending
            .into_iter()
            .map(|(id, seq)| self.decide(&id, seq, Decision::Cancel, 0))
            .collect()
    }

    /// 用最新 D0 快照恢复。每次外部操作前先提交检查点，失败时可从最新快照继续。
    pub fn recover_after_crash(
        &mut self,
        snapshot: &LedgerSnapshot,
        persisted_journal: &EffectJournal,
    ) -> Result<(), RecoveryError> {
        self.recovery_incomplete = true;
        self.approvals = ApprovalStoreV3::new();
        self.pending.clear();
        self.permits.clear();

        let projection = RecoveryProjection::read(snapshot)?;
        if projection.journal != *persisted_journal {
            return Err(RecoveryError::JournalMismatch);
        }
        self.journal = projection.journal;
        self.fences = projection.fences;
        self.interrupted
            .extend(projection.interrupted.into_iter().map(|key| (key, true)));
        for (id, (work, seq)) in projection.pending {
            let next = seq.next().ok_or(ApprovalV3Error::SequenceExhausted)?;
            self.commit_event(
                &work,
                &json!({
                    "kind": "work_d4.approval_decided",
                    "approvalId": id,
                    "decisionSeq": next,
                    "decision": Decision::Expire,
                    "reason": "process_restarted",
                }),
                false,
            )?;
        }

        let unknown: Vec<_> = self
            .journal
            .entries
            .values()
            .filter(|entry| {
                matches!(
                    entry.state,
                    EffectState::Admitted | EffectState::InFlightUnknown
                )
            })
            .cloned()
            .collect();
        for entry in unknown {
            self.reconcile(entry)?;
        }
        self.recovery_incomplete = false;
        Ok(())
    }

    fn check_live(&self, binding: &ApprovalBindingV3) -> Result<(), RecoveryError> {
        if self.recovery_incomplete {
            return Err(RecoveryError::RecoveryIncomplete);
        }
        if self
            .interrupted
            .contains_key(&(binding.work.clone(), binding.run.clone()))
        {
            return Err(AdmissionError::Denied(DenyReason::RunInactive).into());
        }
        Ok(())
    }

    fn reconcile(&mut self, mut entry: EffectJournalEntry) -> Result<(), RecoveryError> {
        let interrupted = self
            .interrupted
            .contains_key(&(entry.work.clone(), entry.run.clone()));
        if interrupted && entry.state == EffectState::Admitted {
            return self.record_state(
                entry,
                EffectState::PendingUserDecision,
                "execution_cancelled",
            );
        }
        match &entry.class {
            EffectReconciliationClass::ReplayableIdempotent { effect_key } => {
                let target = self
                    .reconciler
                    .as_mut()
                    .map_or(TargetEffectState::Unknown, |handler| {
                        handler.probe(effect_key)
                    });
                match target {
                    TargetEffectState::Applied => {
                        self.record_state(entry, EffectState::Committed, "target_already_applied")
                    }
                    TargetEffectState::Absent if interrupted => self.record_state(
                        entry,
                        EffectState::PendingUserDecision,
                        "execution_cancelled",
                    ),
                    TargetEffectState::Absent => {
                        self.record_dispatch(&mut entry, "replay_started")?;
                        let handler = self.reconciler.as_mut().expect("target confirmed absent");
                        if handler.replay(target_key(&entry)) == EffectOutcome::Applied {
                            self.record_state(entry, EffectState::Committed, "replay_committed")?;
                        }
                        Ok(())
                    }
                    TargetEffectState::Unknown => {
                        self.record_state(entry, EffectState::PendingUserDecision, "target_unknown")
                    }
                }
            }
            EffectReconciliationClass::Compensatable { compensation_id } => {
                let id = compensation_id.clone();
                if !self.compensations.contains_key(&id) {
                    return self.record_state(
                        entry,
                        EffectState::PendingUserDecision,
                        "compensation_unavailable",
                    );
                }
                // 若补偿派发后再次崩溃，保留用户裁决状态，防止自动重复补偿。
                self.record_state(
                    entry.clone(),
                    EffectState::PendingUserDecision,
                    "compensation_started",
                )?;
                if self
                    .compensations
                    .get_mut(&id)
                    .expect("registered compensation")(&entry)
                    == EffectOutcome::Applied
                {
                    self.record_state(entry, EffectState::Compensated, "compensation_committed")?;
                }
                Ok(())
            }
            EffectReconciliationClass::RequiresUserAdjudication => self.record_state(
                entry,
                EffectState::PendingUserDecision,
                "user_adjudication_required",
            ),
        }
    }

    fn record_dispatch(
        &mut self,
        entry: &mut EffectJournalEntry,
        reason: &'static str,
    ) -> Result<(), RecoveryError> {
        entry.execution_count = entry
            .execution_count
            .checked_add(1)
            .ok_or(RecoveryError::CountExhausted)?;
        entry.state = EffectState::InFlightUnknown;
        self.record_effect(entry.clone(), reason)
    }

    fn record_state(
        &mut self,
        mut entry: EffectJournalEntry,
        state: EffectState,
        reason: &'static str,
    ) -> Result<(), RecoveryError> {
        entry.state = state;
        self.record_effect(entry, reason)
    }

    fn record_effect(
        &mut self,
        entry: EffectJournalEntry,
        reason: &'static str,
    ) -> Result<(), RecoveryError> {
        if !self
            .journal
            .get(&entry.effect_key)
            .is_some_and(|prior| valid_transition(prior, &entry))
        {
            return Err(invalid_journal().into());
        }
        self.commit_event(
            &entry.work,
            &json!({
                "kind": "work_d4.effect_reconciliation",
                "effect": entry.wire(),
                "reason": reason,
            }),
            false,
        )?;
        self.journal.entries.insert(entry.effect_key.clone(), entry);
        Ok(())
    }

    fn commit_event(
        &mut self,
        work: &WorkUid,
        event: &Value,
        interrupting: bool,
    ) -> Result<(), CommitError> {
        let fence = self.fences.get_mut(work).ok_or_else(invalid_journal)?;
        let mut request = fence.request.clone();
        let event = canonical_json_string(event);
        let mut commit = |request: &LedgerRequest| {
            self.writer.commit(
                request.expected,
                LedgerChange::RecordAuditEvent {
                    request: request.clone(),
                    event: event.clone(),
                },
            )
        };
        let receipt = match commit(&request) {
            // Run 结束和取消记录可以交错提交。取消记录只撤销旧 Run 的能力。
            Err(CommitError::RevisionConflict { actual, .. }) if interrupting => {
                request.expected = actual;
                let receipt = commit(&request)?;
                fence.approval_revision = None;
                receipt
            }
            result => result?,
        };
        fence.request.expected = receipt.revision;
        Ok(())
    }
}

fn target_key(entry: &EffectJournalEntry) -> &str {
    match &entry.class {
        EffectReconciliationClass::ReplayableIdempotent { effect_key } => effect_key,
        _ => &entry.effect_key,
    }
}
