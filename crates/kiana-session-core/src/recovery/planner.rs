//! Derives Work recovery plans from current facts, tool effects, and approval state.
use std::collections::{BTreeMap, BTreeSet};

use super::checkpoint::TranscriptIndex;
use super::*;
type CallIdentity<'a> = (&'a str, &'a str);

#[derive(Default)]
struct Work<'a> {
    runs: Vec<&'a RunFact>,
    run_index: BTreeMap<&'a str, &'a RunFact>,
    transcripts: Vec<&'a WorkTranscriptFacts>,
    receipts: Vec<&'a TerminalReceipt>,
    calls: BTreeMap<CallIdentity<'a>, Call<'a>>,
    conflicts: Vec<SourceConflict>,
    current: Option<&'a RunFact>,
    frozen: bool,
    resume_blocked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovalView {
    Pending,
    ApprovedPendingExecution { binding_matches: bool },
    Denied,
    Expired,
    DueToExpire,
}

#[derive(Default)]
struct Call<'a> {
    key: Option<(&'a ExecutionKey, &'a EvidenceLocator)>,
    approval: Option<(&'a ApprovalFact, ApprovalView)>,
    dispatch: Option<&'a ExecutionFact>,
    result: Option<&'a ExecutionFact>,
    unknown: Option<&'a ExecutionFact>,
    dispatch_failure: Option<&'a ExecutionFact>,
    transcript: Option<&'a TranscriptCallFact>,
}

impl<'a> Call<'a> {
    fn result(&self) -> Option<&'a ExecutionResult> {
        self.result.and_then(|fact| match &fact.phase {
            ExecutionPhase::Result { result } => Some(result),
            _ => None,
        })
    }

    fn effect(&self) -> EffectClass {
        match self.dispatch.map(|fact| &fact.phase) {
            Some(ExecutionPhase::Dispatched { effect, .. }) => *effect,
            _ => self
                .transcript
                .map_or(EffectClass::Unknown, |call| call.effect),
        }
    }

    fn has_open_call(&self) -> bool {
        self.transcript.is_some_and(|call| call.outcome.is_none())
            || self.approval.is_some_and(|(_, status)| {
                matches!(
                    status,
                    ApprovalView::Pending | ApprovalView::ApprovedPendingExecution { .. }
                ) && self.result().is_none()
            })
            || self.unknown.is_some()
            || (self.result.is_some() && self.transcript.is_none())
            || self
                .result()
                .is_some_and(|result| result.status == EffectStatus::Unknown)
            || (self.dispatch.is_some() && self.result.is_none())
            || self.dispatch_failure.is_some()
    }

    fn add_key(
        &mut self,
        key: &'a ExecutionKey,
        evidence: &'a EvidenceLocator,
        new_source: EvidenceSource,
        conflicts: &mut Vec<SourceConflict>,
    ) {
        if let Some((previous, previous_evidence)) = self.key {
            if previous != key {
                let kind = match (previous_evidence.source, new_source) {
                    (EvidenceSource::Approval, EvidenceSource::Approval) => {
                        SourceConflictKind::InconsistentApproval
                    }
                    (EvidenceSource::Approval, EvidenceSource::Execution) => {
                        SourceConflictKind::ApprovalVsExecution
                    }
                    (EvidenceSource::Approval, EvidenceSource::Transcript) => {
                        SourceConflictKind::ApprovalVsTranscript
                    }
                    (EvidenceSource::Execution, EvidenceSource::Transcript) => {
                        SourceConflictKind::ExecutionVsTranscript
                    }
                    (EvidenceSource::Transcript, _) => SourceConflictKind::InconsistentTranscript,
                    _ => SourceConflictKind::InconsistentExecution,
                };
                conflict(conflicts, kind, previous_evidence, evidence);
            }
        } else {
            self.key = Some((key, evidence));
        }
    }
}

struct Planner<'a> {
    facts: &'a RecoveryFacts,
    works: BTreeMap<&'a str, Work<'a>>,
    actions: Vec<RecoveryAction>,
    dead_letters: Vec<DeadLetterSummary>,
    can_write: bool,
}
/// Builds a recovery plan from persisted facts without applying the proposed operations.
pub fn plan_work_recovery(facts: &RecoveryFacts) -> WorkRecoveryPlan {
    let mut planner = Planner {
        facts,
        works: BTreeMap::new(),
        actions: Vec::new(),
        dead_letters: Vec::new(),
        can_write: false,
    };
    let phases_executed = [
        planner.fold_approvals(),
        planner.reconcile_runs(),
        planner.repair_dangling(),
        planner.rebuild_context(),
    ];
    planner.finish(phases_executed)
}

impl<'a> Planner<'a> {
    // The first phase folds facts. Authorization remains tentative until lease and ledger checks.
    fn fold_approvals(&mut self) -> RecoveryPhase {
        if let RecoveryTrigger::UserResume { work_uid } = &self.facts.trigger {
            self.works.entry(work_uid).or_default();
        }
        let mut approval_ids = BTreeMap::new();
        for approval in &self.facts.approvals {
            let key = &approval.key;
            if !self.facts.trigger.includes(&key.work_uid) {
                continue;
            }
            let work = self.works.entry(&key.work_uid).or_default();
            let call = work
                .calls
                .entry((&key.run_id, &key.tool_call_id))
                .or_default();
            call.add_key(
                key,
                &approval.evidence,
                EvidenceSource::Approval,
                &mut work.conflicts,
            );
            let view = match approval.status {
                ApprovalStatus::Pending | ApprovalStatus::Approved
                    if self.facts.now_ms >= approval.expires_at_ms =>
                {
                    ApprovalView::DueToExpire
                }
                ApprovalStatus::Pending => ApprovalView::Pending,
                ApprovalStatus::Approved => ApprovalView::ApprovedPendingExecution {
                    binding_matches: approval
                        .binding
                        .matches(key, approval.current_binding.as_ref()),
                },
                ApprovalStatus::Denied => ApprovalView::Denied,
                ApprovalStatus::Expired => ApprovalView::Expired,
            };
            let old = approval_ids.insert((&key.work_uid, &approval.approval_id), approval);
            if let Some(previous) = old
                && previous.key != *key
            {
                conflict(
                    &mut work.conflicts,
                    SourceConflictKind::InconsistentApproval,
                    &previous.evidence,
                    &approval.evidence,
                );
            }
            if let Some((previous, _)) = call.approval {
                if previous.approval_id != approval.approval_id
                    || previous.status != approval.status
                    || previous.binding != approval.binding
                    || previous.current_binding != approval.current_binding
                    || previous.expires_at_ms != approval.expires_at_ms
                {
                    conflict(
                        &mut work.conflicts,
                        SourceConflictKind::InconsistentApproval,
                        &previous.evidence,
                        &approval.evidence,
                    );
                }
            } else {
                call.approval = Some((approval, view));
            }
        }
        for execution in &self.facts.executions {
            let key = &execution.key;
            if !self.facts.trigger.includes(&key.work_uid) {
                continue;
            }
            let work = self.works.entry(&key.work_uid).or_default();
            let call = work
                .calls
                .entry((&key.run_id, &key.tool_call_id))
                .or_default();
            call.add_key(
                key,
                &execution.evidence,
                EvidenceSource::Execution,
                &mut work.conflicts,
            );
            let slot = match &execution.phase {
                ExecutionPhase::Dispatched { .. } => &mut call.dispatch,
                ExecutionPhase::Result { .. } => &mut call.result,
                ExecutionPhase::OutcomeUnknown { .. } => &mut call.unknown,
                ExecutionPhase::DispatchWriteFailed => &mut call.dispatch_failure,
            };
            if let Some(previous) = *slot {
                if previous.phase != execution.phase
                    || previous.approval_id != execution.approval_id
                {
                    conflict(
                        &mut work.conflicts,
                        SourceConflictKind::InconsistentExecution,
                        &previous.evidence,
                        &execution.evidence,
                    );
                }
            } else {
                *slot = Some(execution);
            }
        }
        RecoveryPhase::ApprovalFacts
    }

    fn reconcile_runs(&mut self) -> RecoveryPhase {
        let lease = self.facts.lease;
        self.can_write = lease.owned && lease.owner_epoch == lease.current_owner_epoch;
        if !lease.owned {
            audit(&mut self.actions, RecoveryAudit::LeaseUnowned, None);
        }
        if lease.owner_epoch != lease.current_owner_epoch {
            stale_epoch(
                &mut self.actions,
                lease.owner_epoch,
                lease.current_owner_epoch,
                None,
            );
        }

        for run in &self.facts.runs {
            if self.facts.trigger.includes(&run.work_uid) {
                self.works.entry(&run.work_uid).or_default().runs.push(run);
            }
        }
        for transcript in &self.facts.transcript.works {
            if self.facts.trigger.includes(&transcript.work_uid) {
                self.works
                    .entry(&transcript.work_uid)
                    .or_default()
                    .transcripts
                    .push(transcript);
            }
        }
        for fact in &self.facts.background {
            if let BackgroundFact::RunResult(receipt) = fact
                && self.facts.trigger.includes(&receipt.work_uid)
            {
                self.works
                    .entry(&receipt.work_uid)
                    .or_default()
                    .receipts
                    .push(receipt);
            }
        }

        for work in self.works.values_mut() {
            work.reconcile(
                self.facts,
                self.can_write,
                &mut self.actions,
                &mut self.dead_letters,
            );
        }
        if self.can_write && !matches!(self.facts.trigger, RecoveryTrigger::UserResume { .. }) {
            reconcile_background(self.facts, &mut self.actions);
        }
        RecoveryPhase::RunReconcile
    }

    fn repair_dangling(&mut self) -> RecoveryPhase {
        for work in self.works.values_mut() {
            if work.frozen || work.mode() != RecoveryMode::ResumeForward {
                continue;
            }
            work.repair_calls(self.facts, &mut self.actions);
        }
        RecoveryPhase::DanglingRepair
    }

    fn rebuild_context(&mut self) -> RecoveryPhase {
        for (work_uid, work) in &self.works {
            if let [transcript] = work.transcripts.as_slice()
                && work
                    .current
                    .is_none_or(|run| run.work_id == transcript.work_id)
            {
                let source = select_context(transcript, &work.run_index, &mut self.actions);
                self.actions.push(RecoveryAction::RebuildContext {
                    work_uid: (*work_uid).to_owned(),
                    source,
                });
            }
            if !work.frozen && !work.resume_blocked {
                work.continue_work(self.facts, &mut self.actions);
            }
        }
        RecoveryPhase::ContextRebuild
    }

    fn finish(self, phases_executed: [RecoveryPhase; 4]) -> WorkRecoveryPlan {
        use NondeterminismSource::*;
        let conflicts: Vec<_> = self
            .works
            .into_values()
            .flat_map(|work| work.conflicts)
            .collect();
        let report = RecoveryReport {
            ephemeral: true,
            trigger: (&self.facts.trigger).into(),
            nondeterminism_sources: [
                ModelSampling,
                TimeAndRandomness,
                ExternalState,
                ToolAndBinaryVersions,
                FilesystemState,
            ],
            planned_write_count: self
                .actions
                .iter()
                .filter(|action| action.requires_write())
                .count(),
            diagnostics: self
                .actions
                .iter()
                .filter_map(|action| match action {
                    RecoveryAction::Audit { diagnostic, .. } => Some(*diagnostic),
                    _ => None,
                })
                .collect(),
            proposals: self
                .actions
                .iter()
                .filter_map(|action| match action {
                    RecoveryAction::Propose { proposal } => Some(RecoveryProposalSummary {
                        action: proposal.action,
                        reason: proposal.reason.clone(),
                        evidence: proposal.evidence.clone(),
                    }),
                    _ => None,
                })
                .collect(),
            conflicts: conflicts.clone(),
            dead_letters: self.dead_letters,
        };
        WorkRecoveryPlan {
            phases_executed,
            write_epoch: self
                .can_write
                .then_some(self.facts.lease.current_owner_epoch),
            actions: self.actions,
            conflicts,
            report,
        }
    }
}

impl<'a> Work<'a> {
    fn mode(&self) -> RecoveryMode {
        self.transcripts
            .first()
            .map_or(RecoveryMode::ResumeForward, |t| t.mode)
    }

    fn reconcile(
        &mut self,
        facts: &RecoveryFacts,
        can_write: bool,
        actions: &mut Vec<RecoveryAction>,
        dead_letters: &mut Vec<DeadLetterSummary>,
    ) {
        let mut by_id = BTreeMap::<_, &RunFact>::new();
        let mut by_seq = BTreeMap::<_, &RunFact>::new();
        for &run in &self.runs {
            let previous = by_id.get(run.run_id.as_str()).copied();
            let sequence_owner = by_seq.get(&run.run_seq).copied();
            if let Some(other) = previous.or(sequence_owner) {
                if !same_ledger_record(run, other) {
                    conflict(
                        &mut self.conflicts,
                        SourceConflictKind::InconsistentLedger,
                        &other.evidence,
                        &run.evidence,
                    );
                }
            } else {
                by_id.insert(run.run_id.as_str(), run);
                by_seq.insert(run.run_seq, run);
            }
        }
        self.current = by_seq
            .values()
            .rev()
            .find(|run| run.terminal.is_none())
            .or_else(|| by_seq.values().next_back())
            .copied();

        self.fold_transcript();
        let Some(run) = self.current else {
            self.frozen = true;
            audit(actions, RecoveryAudit::RecoveryInputIncomplete, None);
            return;
        };
        let current_epoch = facts.lease.current_owner_epoch;
        let run_epoch_matches = run.owner_epoch == current_epoch;
        if !run_epoch_matches {
            stale_epoch(actions, run.owner_epoch, current_epoch, Some(&run.evidence));
        }
        self.frozen = !can_write || !run_epoch_matches;

        let mut incomplete = self.transcripts.len() > 1;
        for transcript in &self.transcripts {
            if transcript.work_id != run.work_id {
                let scope = EvidenceLocator::new(EvidenceSource::Transcript, &transcript.work_id);
                conflict(
                    &mut self.conflicts,
                    SourceConflictKind::LedgerVsTranscript,
                    &run.evidence,
                    &scope,
                );
            }
        }
        for call in self.calls.values() {
            let Some((key, evidence)) = call.key else {
                continue;
            };
            let Some(call_run) = by_id.get(key.run_id.as_str()) else {
                incomplete = true;
                audit(
                    actions,
                    RecoveryAudit::RecoveryInputIncomplete,
                    Some(evidence),
                );
                continue;
            };
            if !key.is_complete() || call_run.work_id != key.work_id {
                let kind = match evidence.source {
                    EvidenceSource::Approval => SourceConflictKind::ApprovalVsLedger,
                    EvidenceSource::Transcript => SourceConflictKind::LedgerVsTranscript,
                    _ => SourceConflictKind::InconsistentExecution,
                };
                conflict(&mut self.conflicts, kind, evidence, &call_run.evidence);
            }
            check_call_sources(call, &mut self.conflicts);
        }

        let mut terminal = self.check_transcript_runs(&by_id, &mut incomplete);
        let receipt_actions = self.reconcile_receipts(facts, run, &by_id, &mut terminal, actions);
        self.run_index = by_id;
        if let Some((_, completion)) = terminal {
            let kind = if completion.source == EvidenceSource::Transcript {
                SourceConflictKind::ApprovalVsTranscript
            } else {
                SourceConflictKind::ApprovalVsReceipt
            };
            for ((run_id, _), call) in &self.calls {
                if *run_id == run.run_id
                    && call.dispatch.is_none()
                    && let Some((
                        approval,
                        ApprovalView::Pending | ApprovalView::ApprovedPendingExecution { .. },
                    )) = call.approval
                {
                    conflict(&mut self.conflicts, kind, &approval.evidence, completion);
                }
            }
        }

        if let Some(letter) = &run.dead_letter {
            dead_letters.push(DeadLetterSummary {
                attempts: letter.attempts,
                first_seen_ms: letter.first_seen_ms,
                last_seen_ms: letter.last_seen_ms,
                evidence: letter.evidence.clone(),
            });
        }
        if !self.conflicts.is_empty() {
            if !self.frozen {
                reconcile_manually(actions, run, ReconciliationCause::SourceConflict);
            }
            for conflict in &self.conflicts {
                propose(
                    actions,
                    facts,
                    run,
                    self.mode(),
                    RecoveryProposalAction::Escalate,
                    ProposalReason::SourceConflict,
                    conflict.evidence.to_vec(),
                );
            }
            self.frozen = true;
        }
        if let Some(letter) = &run.dead_letter {
            if !self.frozen {
                reconcile_manually(actions, run, ReconciliationCause::DeadLetter);
            }
            self.frozen = true;
            propose(
                actions,
                facts,
                run,
                self.mode(),
                RecoveryProposalAction::Escalate,
                ProposalReason::DeadLetter,
                vec![letter.evidence.clone()],
            );
        }
        if incomplete {
            audit(actions, RecoveryAudit::RecoveryInputIncomplete, None);
        }
        self.frozen |= incomplete
            || run
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.kind == TerminalKind::NeedsManualReconciliation);
        if self.mode() == RecoveryMode::ResumeForward {
            actions.extend(receipt_actions);
        }
        if self.frozen || self.mode() != RecoveryMode::ResumeForward {
            return;
        }
        if run.terminal.is_none()
            && !self
                .calls
                .iter()
                .any(|((run_id, _), call)| *run_id == run.run_id && call.has_open_call())
        {
            let interrupted = match facts.trigger {
                RecoveryTrigger::Reconnect { network_lost: true }
                    if run.provider_network_attempts >= 3 =>
                {
                    Some(TerminalKind::InterruptedNetwork)
                }
                _ => None,
            };
            if let Some((kind, evidence)) =
                terminal.or(interrupted.map(|kind| (kind, &run.evidence)))
            {
                actions.push(RecoveryAction::FinalizeRun {
                    binding: run.proposal_binding(),
                    expected_revision: run.revision,
                    terminal: kind,
                    evidence: evidence.clone(),
                });
                self.resume_blocked = true;
            }
        }
    }

    fn fold_transcript(&mut self) {
        for transcript in &self.transcripts {
            for fact in &transcript.calls {
                let key = &fact.key;
                if key.work_uid != transcript.work_uid || key.work_id != transcript.work_id {
                    let scope =
                        EvidenceLocator::new(EvidenceSource::Transcript, &transcript.work_uid);
                    conflict(
                        &mut self.conflicts,
                        SourceConflictKind::InconsistentTranscript,
                        &scope,
                        &fact.evidence,
                    );
                    continue;
                }
                let call = self
                    .calls
                    .entry((&key.run_id, &key.tool_call_id))
                    .or_default();
                call.add_key(
                    key,
                    &fact.evidence,
                    EvidenceSource::Transcript,
                    &mut self.conflicts,
                );
                if let Some(previous) = call.transcript {
                    if previous.outcome != fact.outcome || previous.effect != fact.effect {
                        conflict(
                            &mut self.conflicts,
                            SourceConflictKind::InconsistentTranscript,
                            &previous.evidence,
                            &fact.evidence,
                        );
                    }
                } else {
                    call.transcript = Some(fact);
                }
            }
        }
    }

    fn check_transcript_runs(
        &mut self,
        by_id: &BTreeMap<&str, &'a RunFact>,
        incomplete: &mut bool,
    ) -> Option<(TerminalKind, &'a EvidenceLocator)> {
        let mut ready = None;
        for transcript in &self.transcripts {
            for claim in &transcript.runs {
                let Some(&run) = by_id.get(claim.run_id.as_str()) else {
                    *incomplete = true;
                    continue;
                };
                match (&claim.state, &run.terminal) {
                    (TranscriptRunState::ReadyToFinalize { kind }, None)
                        if self
                            .current
                            .is_some_and(|current| current.run_id == run.run_id) =>
                    {
                        merge_terminal(&mut ready, *kind, &claim.evidence, &mut self.conflicts);
                    }
                    (TranscriptRunState::ReadyToFinalize { .. }, None) => {}
                    (TranscriptRunState::ReadyToFinalize { kind }, Some(terminal))
                        if *kind == terminal.kind => {}
                    (TranscriptRunState::Terminal { terminal }, Some(ledger))
                        if terminal == ledger => {}
                    _ => conflict(
                        &mut self.conflicts,
                        SourceConflictKind::LedgerVsTranscript,
                        &run.evidence,
                        &claim.evidence,
                    ),
                }
            }
        }
        ready
    }

    fn reconcile_receipts(
        &mut self,
        facts: &RecoveryFacts,
        current: &RunFact,
        by_id: &BTreeMap<&str, &'a RunFact>,
        terminal: &mut Option<(TerminalKind, &'a EvidenceLocator)>,
        actions: &mut Vec<RecoveryAction>,
    ) -> Vec<RecoveryAction> {
        let mut archives = Vec::new();
        let mut seen = BTreeMap::<_, &TerminalReceipt>::new();
        let mut current_receipt_seen = false;
        self.receipts.sort_by_key(|receipt| {
            (
                receipt.run_seq,
                receipt.terminal.terminal_seq,
                receipt.run_id.as_str(),
                &receipt.evidence,
            )
        });
        for &receipt in &self.receipts {
            if receipt.owner_epoch != facts.lease.current_owner_epoch {
                stale_epoch(
                    actions,
                    receipt.owner_epoch,
                    facts.lease.current_owner_epoch,
                    Some(&receipt.evidence),
                );
                self.frozen |= receipt.run_id == current.run_id;
                archives.push(RecoveryAction::ArchiveLateResult {
                    archive: LateResultArchived {
                        receipt: receipt.clone(),
                        reason: LateResultReason::StaleEpoch,
                        archived_at_ms: facts.now_ms,
                    },
                });
                if receipt.challenges_acceptance {
                    propose(
                        &mut archives,
                        facts,
                        current,
                        self.mode(),
                        RecoveryProposalAction::ReviewLateResult,
                        ProposalReason::LateEvidence,
                        vec![receipt.evidence.clone()],
                    );
                }
                continue;
            }
            let Some(&run) = by_id.get(receipt.run_id.as_str()) else {
                self.frozen = true;
                audit(
                    actions,
                    RecoveryAudit::RecoveryInputIncomplete,
                    Some(&receipt.evidence),
                );
                continue;
            };
            if receipt.run_seq != run.run_seq || receipt.work_id != run.work_id {
                conflict(
                    &mut self.conflicts,
                    SourceConflictKind::LedgerVsReceipt,
                    &run.evidence,
                    &receipt.evidence,
                );
                continue;
            }
            let identity = (receipt.run_id.as_str(), receipt.terminal.terminal_seq);
            if let Some(old) = seen.insert(identity, receipt) {
                if old.terminal != receipt.terminal {
                    conflict(
                        &mut self.conflicts,
                        SourceConflictKind::LedgerVsReceipt,
                        &old.evidence,
                        &receipt.evidence,
                    );
                }
                continue;
            }
            let reason = if receipt.run_id != current.run_id {
                LateResultReason::StaleRun
            } else if let Some(stored) = &current.terminal {
                if receipt.terminal.terminal_seq >= stored.terminal_seq
                    && receipt.terminal.kind != stored.kind
                {
                    conflict(
                        &mut self.conflicts,
                        SourceConflictKind::LedgerVsReceipt,
                        &current.evidence,
                        &receipt.evidence,
                    );
                    continue;
                }
                LateResultReason::DuplicateTerminal
            } else if current_receipt_seen {
                LateResultReason::DuplicateTerminal
            } else {
                current_receipt_seen = true;
                merge_terminal(
                    terminal,
                    receipt.terminal.kind,
                    &receipt.evidence,
                    &mut self.conflicts,
                );
                continue;
            };
            archives.push(RecoveryAction::ArchiveLateResult {
                archive: LateResultArchived {
                    receipt: receipt.clone(),
                    reason,
                    archived_at_ms: facts.now_ms,
                },
            });
            if receipt.challenges_acceptance {
                propose(
                    &mut archives,
                    facts,
                    current,
                    self.mode(),
                    RecoveryProposalAction::ReviewLateResult,
                    ProposalReason::LateEvidence,
                    vec![receipt.evidence.clone()],
                );
            }
        }
        archives
    }

    fn repair_calls(&mut self, facts: &RecoveryFacts, actions: &mut Vec<RecoveryAction>) {
        let Some(run) = self.current else {
            return;
        };
        let mut unknown_evidence = Vec::new();
        for ((run_id, _), call) in &self.calls {
            if *run_id != run.run_id || run.terminal.is_some() {
                continue;
            }
            let Some(call_run) = self.run_index.get(run_id) else {
                continue;
            };
            if call_run.owner_epoch != facts.lease.current_owner_epoch {
                continue;
            }
            if let Some(evidence) = repair_unknown(call, facts, actions) {
                unknown_evidence.push(evidence);
            }
        }
        if !unknown_evidence.is_empty() {
            reconcile_manually(actions, run, ReconciliationCause::OutcomeUnknown);
            propose(
                actions,
                facts,
                run,
                self.mode(),
                RecoveryProposalAction::MarkExecuted,
                ProposalReason::OutcomeUnknown,
                unknown_evidence,
            );
            self.frozen = true;
            return;
        }

        let drift = resume_drift(run);
        for ((run_id, _), call) in &self.calls {
            let Some((key, evidence)) = call.key else {
                continue;
            };
            let Some(call_run) = self.run_index.get(run_id) else {
                continue;
            };
            if call_run.owner_epoch != facts.lease.current_owner_epoch {
                stale_epoch(
                    actions,
                    call_run.owner_epoch,
                    facts.lease.current_owner_epoch,
                    Some(evidence),
                );
                continue;
            }
            let current = *run_id == run.run_id;
            let writable_call = current && run.terminal.is_none();
            if call.dispatch_failure.is_some() {
                audit(
                    actions,
                    RecoveryAudit::DispatchPersistenceFailed {
                        error: EnvErrorKind::Permanent,
                    },
                    call.dispatch_failure.map(|failure| &failure.evidence),
                );
                self.resume_blocked |= current;
            }
            let dangling = call.transcript.is_some_and(|entry| entry.outcome.is_none());
            if let Some(result) = call.result() {
                if writable_call && (dangling || call.transcript.is_none()) {
                    if dangling
                        && result
                            .result_ref
                            .as_ref()
                            .is_some_and(|reference| !reference.is_empty())
                    {
                        actions.push(RecoveryAction::RestoreRecordedToolResult {
                            key: key.clone(),
                            result: result.clone(),
                        });
                    } else {
                        audit(
                            actions,
                            RecoveryAudit::TranscriptResultMissing,
                            Some(evidence),
                        );
                        self.resume_blocked = true;
                    }
                }
                continue;
            }
            let Some((approval, view)) = call.approval else {
                if writable_call && dangling {
                    synthesize(
                        actions,
                        call,
                        ToolOutcome::NotExecuted,
                        SyntheticResultReason::Undispatched,
                        evidence,
                    );
                }
                continue;
            };
            if view == ApprovalView::DueToExpire {
                actions.push(RecoveryAction::ExpireApproval {
                    approval_id: approval.approval_id.clone(),
                    key: key.clone(),
                });
            }
            match view {
                ApprovalView::Pending => {
                    actions.push(RecoveryAction::HoldPendingApproval {
                        approval_id: approval.approval_id.clone(),
                    });
                    self.resume_blocked |= current;
                }
                ApprovalView::ApprovedPendingExecution { binding_matches } => {
                    self.resume_blocked |= current;
                    let reason = if !writable_call {
                        Some(ProposalReason::RunTerminal)
                    } else if !drift.is_empty() {
                        Some(ProposalReason::ResumeBindingDrift {
                            fields: drift.clone(),
                        })
                    } else if !binding_matches
                        || run.resume_binding.as_ref().is_some_and(|check| {
                            approval.binding.profile_hash != check.current.profile_hash
                        })
                    {
                        Some(ProposalReason::ApprovalBindingMismatch)
                    } else {
                        None
                    };
                    if let Some(reason) = reason {
                        propose(
                            actions,
                            facts,
                            call_run,
                            self.mode(),
                            RecoveryProposalAction::Resume,
                            reason,
                            vec![approval.evidence.clone(), call_run.evidence.clone()],
                        );
                    } else if call.dispatch_failure.is_none() {
                        actions.push(RecoveryAction::ResumeApprovedExecution {
                            approval_id: approval.approval_id.clone(),
                            key: key.clone(),
                            guard: ApprovedExecutionGuard {
                                run: run.proposal_binding(),
                                expected_revision: run.revision,
                                expires_at_ms: approval.expires_at_ms,
                                binding: approval.binding.clone(),
                            },
                        });
                    }
                }
                ApprovalView::Denied | ApprovalView::Expired | ApprovalView::DueToExpire => {
                    if writable_call && dangling {
                        let reason = if view == ApprovalView::Denied {
                            SyntheticResultReason::ApprovalDenied
                        } else {
                            SyntheticResultReason::ApprovalExpired
                        };
                        synthesize(
                            actions,
                            call,
                            ToolOutcome::NotExecuted,
                            reason,
                            &approval.evidence,
                        );
                    }
                }
            }
        }
    }

    fn continue_work(&self, facts: &RecoveryFacts, actions: &mut Vec<RecoveryAction>) {
        let Some(run) = self.current else {
            return;
        };
        match self.mode() {
            RecoveryMode::ResumeForward => {
                let interrupted = run.terminal.as_ref().is_some_and(|terminal| {
                    matches!(
                        terminal.kind,
                        TerminalKind::Interrupted | TerminalKind::InterruptedNetwork
                    )
                });
                let resume_trigger = matches!(
                    facts.trigger,
                    RecoveryTrigger::UserResume { .. }
                        | RecoveryTrigger::Startup { process_lost: true }
                );
                if interrupted && resume_trigger {
                    let fields = resume_drift(run);
                    if fields.is_empty() {
                        actions.push(RecoveryAction::ResumeForward {
                            binding: run.proposal_binding(),
                            expected_revision: run.revision,
                        });
                    } else {
                        propose(
                            actions,
                            facts,
                            run,
                            self.mode(),
                            RecoveryProposalAction::Resume,
                            ProposalReason::ResumeBindingDrift { fields },
                            vec![run.evidence.clone()],
                        );
                    }
                }
            }
            RecoveryMode::RebuildContext => {}
            RecoveryMode::RestoreWorkspace => {
                if let [transcript] = self.transcripts.as_slice()
                    && let Some(checkpoint_id) = &transcript.workspace_checkpoint_id
                    && matches!(facts.trigger, RecoveryTrigger::UserResume { .. })
                {
                    propose(
                        actions,
                        facts,
                        run,
                        self.mode(),
                        RecoveryProposalAction::RestoreWorkspace,
                        ProposalReason::WorkspaceRestore,
                        vec![EvidenceLocator::new(
                            EvidenceSource::Transcript,
                            checkpoint_id,
                        )],
                    );
                }
            }
            RecoveryMode::ReplayUserPrompt => {
                let [transcript] = self.transcripts.as_slice() else {
                    return;
                };
                let drift = resume_drift(run);
                if !drift.is_empty() {
                    propose(
                        actions,
                        facts,
                        run,
                        self.mode(),
                        RecoveryProposalAction::Resume,
                        ProposalReason::ResumeBindingDrift { fields: drift },
                        vec![run.evidence.clone()],
                    );
                    return;
                }
                match &transcript.user_prompt {
                    Some(UserPromptFact::ReplayDispatched(entry_id)) => {
                        let evidence = EvidenceLocator::new(EvidenceSource::Transcript, entry_id);
                        audit(
                            actions,
                            RecoveryAudit::ReplayAlreadyDispatched,
                            Some(&evidence),
                        );
                    }
                    Some(
                        UserPromptFact::Interrupted(entry_id)
                        | UserPromptFact::ReplayIntent(entry_id),
                    ) if run.terminal.is_none()
                        && !self.calls.values().any(Call::has_open_call)
                        && transcript
                            .entries
                            .last()
                            .is_some_and(|entry| entry.entry_id == *entry_id) =>
                    {
                        actions.push(RecoveryAction::ReplayUserPrompt {
                            binding: run.proposal_binding(),
                            entry_id: entry_id.clone(),
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

fn same_ledger_record(left: &RunFact, right: &RunFact) -> bool {
    left.work_id == right.work_id
        && left.run_id == right.run_id
        && left.run_seq == right.run_seq
        && left.terminal == right.terminal
        && left.owner_epoch == right.owner_epoch
        && left.revision == right.revision
        && left.plan_hash == right.plan_hash
        && left.resume_binding == right.resume_binding
        && left.dead_letter == right.dead_letter
        && left.provider_network_attempts == right.provider_network_attempts
}

fn check_call_sources(call: &Call<'_>, conflicts: &mut Vec<SourceConflict>) {
    let execution = [
        call.dispatch,
        call.result,
        call.unknown,
        call.dispatch_failure,
    ];
    if let Some((approval, _)) = call.approval {
        for fact in execution.into_iter().flatten() {
            let scope_mismatch = matches!(
                &fact.phase, ExecutionPhase::Dispatched { resource_scope, .. }
                    if *resource_scope != approval.binding.resource_scope
            );
            if fact.approval_id.as_deref() != Some(&approval.approval_id)
                || scope_mismatch
                || (approval.status != ApprovalStatus::Approved
                    && !matches!(fact.phase, ExecutionPhase::DispatchWriteFailed))
            {
                conflict(
                    conflicts,
                    SourceConflictKind::ApprovalVsExecution,
                    &approval.evidence,
                    &fact.evidence,
                );
            }
        }
        if let Some(transcript) = call.transcript
            && let Some(outcome) = transcript.outcome
        {
            let contradicted = match outcome {
                ToolOutcome::Succeeded | ToolOutcome::Failed | ToolOutcome::OutcomeUnknown => {
                    approval.status != ApprovalStatus::Approved || call.dispatch.is_none()
                }
                ToolOutcome::NotExecuted => {
                    matches!(
                        approval.status,
                        ApprovalStatus::Pending | ApprovalStatus::Approved
                    ) && call.dispatch_failure.is_none()
                }
            };
            if contradicted {
                conflict(
                    conflicts,
                    SourceConflictKind::ApprovalVsTranscript,
                    &approval.evidence,
                    &transcript.evidence,
                );
            }
        }
    } else if let Some(fact) = execution
        .into_iter()
        .flatten()
        .find(|fact| fact.approval_id.is_some())
    {
        let Some((_, evidence)) = call.key else {
            return;
        };
        let missing = EvidenceLocator::new(
            EvidenceSource::Approval,
            fact.approval_id.as_deref().unwrap_or_default(),
        );
        conflict(
            conflicts,
            SourceConflictKind::ApprovalVsExecution,
            &missing,
            evidence,
        );
    }

    if let Some((_, evidence)) = call.key {
        for fact in [call.result, call.unknown].into_iter().flatten() {
            if call.dispatch.is_none() {
                let missing =
                    EvidenceLocator::new(EvidenceSource::Execution, &fact.key.tool_call_id);
                conflict(
                    conflicts,
                    SourceConflictKind::InconsistentExecution,
                    &missing,
                    evidence,
                );
            }
        }
    }
    if let (Some(unknown), Some(result)) = (call.unknown, call.result)
        && call
            .result()
            .is_some_and(|result| result.status != EffectStatus::Unknown)
    {
        conflict(
            conflicts,
            SourceConflictKind::InconsistentExecution,
            &unknown.evidence,
            &result.evidence,
        );
    }

    if let Some(transcript) = call.transcript
        && let Some(observed) = transcript.outcome
    {
        let expected = execution_outcome(call);
        if let Some((outcome, evidence)) = expected
            && outcome != observed
        {
            conflict(
                conflicts,
                SourceConflictKind::ExecutionVsTranscript,
                evidence,
                &transcript.evidence,
            );
        }
        if expected.is_none()
            && observed == ToolOutcome::NotExecuted
            && let Some(dispatch) = call.dispatch
        {
            conflict(
                conflicts,
                SourceConflictKind::ExecutionVsTranscript,
                &dispatch.evidence,
                &transcript.evidence,
            );
        }
    }
}

fn execution_outcome<'a>(call: &Call<'a>) -> Option<(ToolOutcome, &'a EvidenceLocator)> {
    if let Some((fact, result)) = call.result.zip(call.result()) {
        let outcome = match result.status {
            EffectStatus::Succeeded => ToolOutcome::Succeeded,
            EffectStatus::Failed => ToolOutcome::Failed,
            EffectStatus::Unknown => ToolOutcome::OutcomeUnknown,
        };
        Some((outcome, &fact.evidence))
    } else if let Some(unknown) = call.unknown {
        Some((ToolOutcome::OutcomeUnknown, &unknown.evidence))
    } else if call.dispatch.is_none() {
        call.dispatch_failure
            .map(|failure| (ToolOutcome::NotExecuted, &failure.evidence))
    } else {
        None
    }
}

fn repair_unknown(
    call: &Call<'_>,
    facts: &RecoveryFacts,
    actions: &mut Vec<RecoveryAction>,
) -> Option<EvidenceLocator> {
    let dispatch = call.dispatch?;
    if call
        .result()
        .is_some_and(|result| result.status != EffectStatus::Unknown)
    {
        return None;
    }
    let reason = match facts.trigger {
        RecoveryTrigger::Startup { process_lost: true } => UnknownReason::ProcessLostAfterDispatch,
        RecoveryTrigger::Reconnect { network_lost: true } => UnknownReason::NetworkPartition,
        _ => UnknownReason::UnrecordedResult,
    };
    if call.unknown.is_none() && call.result.is_none() {
        actions.push(RecoveryAction::MarkOutcomeUnknown {
            key: dispatch.key.clone(),
            reason,
        });
    }
    let evidence = call.unknown.or(call.result).unwrap_or(dispatch);
    if call.transcript.is_some_and(|entry| entry.outcome.is_none()) {
        synthesize(
            actions,
            call,
            ToolOutcome::OutcomeUnknown,
            SyntheticResultReason::DispatchedWithoutResult,
            &evidence.evidence,
        );
    }
    Some(evidence.evidence.clone())
}

fn select_context(
    transcript: &WorkTranscriptFacts,
    runs: &BTreeMap<&str, &RunFact>,
    actions: &mut Vec<RecoveryAction>,
) -> ContextSource {
    let index = TranscriptIndex::new(&transcript.entries);
    if let Some(checkpoint) = transcript
        .checkpoints_v3
        .iter()
        .filter(|checkpoint| {
            let valid = runs
                .get(checkpoint.run_id.as_str())
                .is_some_and(|run| run.work_id == checkpoint.work_id)
                && checkpoint.validates_index(&transcript.work_uid, &transcript.work_id, &index);
            if !valid {
                let evidence =
                    EvidenceLocator::new(EvidenceSource::Transcript, &checkpoint.base_entry_id);
                audit(actions, RecoveryAudit::RejectedCheckpoint, Some(&evidence));
            }
            valid
        })
        .max_by_key(|checkpoint| {
            index.position(
                checkpoint
                    .covered_entry_ids
                    .last()
                    .expect("validated coverage"),
            )
        })
    {
        return ContextSource::CheckpointV3 {
            checkpoint: checkpoint.clone(),
        };
    }
    let v2_hint = transcript
        .checkpoints_v2
        .iter()
        .rev()
        .find(|checkpoint| index.covered(&checkpoint.covered_entry_ids).is_some())
        .map(|checkpoint| UnboundCheckpointHint {
            checkpoint: checkpoint.clone(),
            unbound: true,
        });
    ContextSource::ScopedTranscript {
        entry_ids: transcript
            .entries
            .iter()
            .map(|entry| entry.entry_id.clone())
            .collect(),
        v2_hint,
    }
}

fn reconcile_background(facts: &RecoveryFacts, actions: &mut Vec<RecoveryAction>) {
    let mut notifications = BTreeMap::new();
    let mut pending = BTreeMap::<_, Vec<_>>::new();
    let process_lost = matches!(
        facts.trigger,
        RecoveryTrigger::Startup { process_lost: true }
    );
    for fact in &facts.background {
        let BackgroundFact::Task(task) = fact else {
            continue;
        };
        if task.work_backed {
            continue;
        }
        if task.owner_epoch != facts.lease.current_owner_epoch {
            stale_epoch(
                actions,
                task.owner_epoch,
                facts.lease.current_owner_epoch,
                Some(&task.evidence),
            );
            continue;
        }
        if let BackgroundState::Terminal {
            terminal_seq,
            notified,
        } = task.state
        {
            let already_notified = notifications
                .entry((task.task_id.as_str(), terminal_seq))
                .or_insert(false);
            *already_notified |= notified;
        } else if process_lost {
            pending.entry(task.task_id.as_str()).or_default().push(task);
        }
    }
    let tasks_with_terminal: BTreeSet<_> =
        notifications.keys().map(|(task_id, _)| *task_id).collect();
    for (task_id, records) in pending {
        if tasks_with_terminal.contains(task_id) {
            continue;
        }
        let evidence = records
            .iter()
            .find(|task| task.state == BackgroundState::Dispatched || task.attempts > 0);
        if let Some(task) = evidence {
            audit(
                actions,
                RecoveryAudit::BackgroundOutcomeUnknown,
                Some(&task.evidence),
            );
        } else {
            actions.push(RecoveryAction::MarkBackgroundNeverStarted {
                task_id: task_id.to_owned(),
            });
        }
    }
    for ((task_id, terminal_seq), notified) in notifications {
        if !notified {
            actions.push(RecoveryAction::NotifyBackgroundTerminal {
                task_id: task_id.to_owned(),
                terminal_seq,
            });
        }
    }
}

fn merge_terminal<'a>(
    terminal: &mut Option<(TerminalKind, &'a EvidenceLocator)>,
    kind: TerminalKind,
    evidence: &'a EvidenceLocator,
    conflicts: &mut Vec<SourceConflict>,
) {
    if let Some((previous, citation)) = *terminal {
        if previous != kind {
            let conflict_kind = if citation.source == evidence.source {
                SourceConflictKind::InconsistentTranscript
            } else {
                SourceConflictKind::ReceiptVsTranscript
            };
            conflict(conflicts, conflict_kind, citation, evidence);
        }
    } else {
        *terminal = Some((kind, evidence));
    }
}

fn conflict(
    conflicts: &mut Vec<SourceConflict>,
    kind: SourceConflictKind,
    left: &EvidenceLocator,
    right: &EvidenceLocator,
) {
    let conflict = SourceConflict {
        kind,
        evidence: [left.clone(), right.clone()],
    };
    if !conflicts.contains(&conflict) {
        conflicts.push(conflict);
    }
}

fn resume_drift(run: &RunFact) -> Vec<ResumeDrift> {
    run.resume_binding.as_ref().map_or_else(
        || vec![ResumeDrift::MissingBinding],
        ResumeBindingCheck::drift,
    )
}

fn propose(
    actions: &mut Vec<RecoveryAction>,
    facts: &RecoveryFacts,
    run: &RunFact,
    mode: RecoveryMode,
    action: RecoveryProposalAction,
    reason: ProposalReason,
    evidence: Vec<EvidenceLocator>,
) {
    let proposal = RecoveryProposal::new(
        run.proposal_binding(),
        mode,
        action,
        reason,
        evidence,
        facts.now_ms,
    );
    actions.push(RecoveryAction::Propose { proposal });
}

fn reconcile_manually(
    actions: &mut Vec<RecoveryAction>,
    run: &RunFact,
    cause: ReconciliationCause,
) {
    if run
        .terminal
        .as_ref()
        .is_none_or(|terminal| terminal.kind != TerminalKind::NeedsManualReconciliation)
    {
        actions.push(RecoveryAction::NeedsManualReconciliation {
            binding: run.proposal_binding(),
            expected_revision: run.revision,
            cause,
            freeze_new_writes: true,
        });
    }
}

fn synthesize(
    actions: &mut Vec<RecoveryAction>,
    call: &Call<'_>,
    outcome: ToolOutcome,
    reason: SyntheticResultReason,
    evidence: &EvidenceLocator,
) {
    if let Some((key, _)) = call.key {
        actions.push(RecoveryAction::SynthesizeToolResult {
            key: key.clone(),
            outcome,
            effect: call.effect(),
            reason,
            synthesized: true,
            evidence: evidence.clone(),
        });
    }
}

fn stale_epoch(
    actions: &mut Vec<RecoveryAction>,
    observed: u64,
    current: u64,
    evidence: Option<&EvidenceLocator>,
) {
    audit(
        actions,
        RecoveryAudit::StaleOwnerEpoch { observed, current },
        evidence,
    );
}

fn audit(
    actions: &mut Vec<RecoveryAction>,
    diagnostic: RecoveryAudit,
    evidence: Option<&EvidenceLocator>,
) {
    actions.push(RecoveryAction::Audit {
        diagnostic,
        evidence: evidence.cloned(),
    });
}
