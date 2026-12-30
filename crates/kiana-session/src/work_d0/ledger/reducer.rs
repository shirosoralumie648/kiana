//! 依据账本快照计算下一版 Work。先校验所有者、分离状态和修订号，成功后才更新日志游标。

use super::*;
use kiana_session_core::work_protocol::commands::WorkCommand;

pub(super) fn authorize(
    request: &LedgerRequest,
    owner: &ConversationId,
    detached: bool,
) -> Result<(), CommitError> {
    if detached {
        return Err(CommitError::DetachedWork {
            work: request.work_uid.clone(),
        });
    }
    if &request.caller != owner {
        return Err(CommitError::OwnerMismatch {
            work: request.work_uid.clone(),
            caller: request.caller.clone(),
            owner: owner.clone(),
        });
    }
    Ok(())
}

pub(super) fn reduce_new(
    current: Option<&WorkLedgerV3>,
    expected: WorkRevision,
    change: &LedgerChange,
    seq: JournalSeq,
) -> Result<WorkLedgerV3, CommitError> {
    // Journal replay reproduces committed decisions without reading today's checkout.
    if matches!(
        change,
        LedgerChange::UpdateLifecycle {
            lifecycle: WorkLifecycleV3::UserAcceptedUnverified,
            ..
        }
    ) {
        return Err(CommitError::InvalidTransition(
            "Manual review requires an Owner decision".into(),
        ));
    }
    if let LedgerChange::ApplyControl { request, change } = change
        && change.command == WorkCommand::AcceptanceAcceptUnverified
        && let Some(work) = current
    {
        authorize(request, &work.owner, work.detached)?;
        if work.revision != expected {
            return Err(CommitError::RevisionConflict {
                expected,
                actual: work.revision,
            });
        }
        let successful_run = work
            .run_terminal
            .as_ref()
            .filter(|terminal| terminal.outcome == RunTerminalOutcome::Success)
            .map(|terminal| terminal.run_id.0.as_str());
        work.control.check_manual_review(
            work.lifecycle,
            work.active_run.as_ref().map(|run| run.0.as_str()),
            successful_run,
            request.work_uid.as_str(),
            None, // v3 has an immutable owner
            change,
        )?;
    }
    reduce(current, expected, change, seq)
}

pub(super) fn reduce(
    current: Option<&WorkLedgerV3>,
    expected: WorkRevision,
    change: &LedgerChange,
    seq: JournalSeq,
) -> Result<WorkLedgerV3, CommitError> {
    change.preflight()?;
    let request = change.request();
    if let Some(state) = current {
        authorize(request, &state.owner, state.detached)?;
    }
    let actual = current.map_or(WorkRevision::ZERO, |state| state.revision);
    // 请求与本次提交声明的版本不同属于输入矛盾。只有实际账本已前进时，
    // 调用方才能通过重新读取快照判断是否仍要提交。
    if request.expected != expected {
        return Err(CommitError::InvalidChange(
            "request and commit revisions differ".into(),
        ));
    }
    if actual != expected {
        return Err(CommitError::RevisionConflict { expected, actual });
    }
    let revision = actual
        .next()
        .filter(|revision| revision.0 <= MAX_SAFE_JSON_INTEGER)
        .ok_or_else(|| CommitError::InvalidTransition("work revision exhausted".into()))?;
    if let LedgerChange::CreateWork { owner, .. } = change {
        if current.is_some() {
            return Err(CommitError::InvalidTransition("work already exists".into()));
        }
        return Ok(WorkLedgerV3 {
            work_uid: request.work_uid.clone(),
            owner: owner.clone(),
            detached: false,
            revision,
            lifecycle: WorkLifecycleV3::Open,
            active_run: None,
            run_terminal: None,
            journal_cursor: seq,
            control: WorkControl::default(),
        });
    }

    let mut state = current
        .cloned()
        .ok_or_else(|| CommitError::InvalidTransition("work does not exist".into()))?;
    apply_change(&mut state, change)?;
    state.revision = revision;
    state.journal_cursor = seq;
    Ok(state)
}

fn apply_change(state: &mut WorkLedgerV3, change: &LedgerChange) -> Result<(), CommitError> {
    match change {
        LedgerChange::BeginTopLevelRun { run_id, .. } => {
            if let Some(active_run) = &state.active_run {
                return Err(CommitError::ActiveRunConflict {
                    work: state.work_uid.clone(),
                    active_run: active_run.0.clone(),
                });
            }
            if run_id.0.trim().is_empty() {
                return Err(CommitError::InvalidChange(
                    "run ID must be non-empty".into(),
                ));
            }
            if !matches!(
                state.lifecycle,
                WorkLifecycleV3::Open | WorkLifecycleV3::Submitted | WorkLifecycleV3::Rejected
            ) {
                return Err(CommitError::InvalidTransition(
                    "work cannot begin a new run".into(),
                ));
            }
            if !state.control.can_start_run(0) {
                return Err(CommitError::InvalidTransition(
                    "Work admission is paused".into(),
                ));
            }
            state.control.reset_run();
            state.active_run = Some(run_id.clone());
            state.lifecycle = WorkLifecycleV3::Running;
        }
        LedgerChange::FinishTopLevelRun { terminal, .. } => {
            if state.active_run.as_ref() != Some(&terminal.run_id) {
                return Err(CommitError::InvalidTransition(
                    "run is not the active run".into(),
                ));
            }
            state.active_run = None;
            state.control.finish_run();
            state.run_terminal = Some(terminal.clone());
            state.lifecycle = WorkLifecycleV3::Submitted;
        }
        LedgerChange::UpdateLifecycle { lifecycle, .. } => {
            if !state.lifecycle.permits_update_to(*lifecycle)
                || state.active_run.is_some() != lifecycle.requires_active_run()
            {
                return Err(CommitError::InvalidTransition(format!(
                    "cannot change work lifecycle from {:?} to {lifecycle:?}",
                    state.lifecycle
                )));
            }
            state.lifecycle = *lifecycle;
        }
        LedgerChange::ProposeMemoryCandidate { candidate, .. } => {
            state.control.propose_memory_candidate(candidate.clone())?;
        }
        LedgerChange::RelaxProhibition { clause, intent, .. } => {
            crate::work_d0::control::protection::relax(
                &mut state.control,
                &mut state.lifecycle,
                state.active_run.is_some(),
                clause,
                *intent,
            )?;
        }
        LedgerChange::ApplyControl { change, .. } => {
            state.control.apply(
                &mut state.lifecycle,
                state.active_run.as_ref().map(|run| run.0.as_str()),
                change,
            )?;
            if change.command == WorkCommand::RunCancel {
                let run_id = state.active_run.take().expect("checked active run");
                state.control.finish_run();
                state.run_terminal = Some(RunTerminalProjection {
                    run_id,
                    outcome: RunTerminalOutcome::Cancelled,
                });
                state.lifecycle = WorkLifecycleV3::Submitted;
            }
        }
        LedgerChange::RecordAcceptanceProof { proof, .. } => {
            state.control.record_acceptance_proof(
                &mut state.lifecycle,
                state.run_terminal.as_ref().map(|run| run.run_id.0.as_str()),
                proof.clone(),
            )?;
        }
        LedgerChange::RecordAuditEvent { event, .. } => {
            if event.trim().is_empty() {
                return Err(CommitError::InvalidChange(
                    "audit event must be non-empty".into(),
                ));
            }
        }
        LedgerChange::RecordVerificationOutcome {
            candidate,
            intent,
            record,
            ..
        } => {
            record_outcome(state, candidate, intent, record)?;
        }
        LedgerChange::CreateWork { .. } => unreachable!(),
    }
    Ok(())
}

fn record_outcome(
    state: &mut WorkLedgerV3,
    candidate: &CandidateRevision,
    intent: &IntentRevision,
    record: &VerificationRecord,
) -> Result<(), CommitError> {
    if state.lifecycle != WorkLifecycleV3::Submitted || state.active_run.is_some() {
        return Err(CommitError::InvalidTransition(
            "verification outcome requires a submitted work with no active run".into(),
        ));
    }
    if state.control.goal_contract.is_some() && intent.0 != state.control.intent_revision {
        return Err(CommitError::InvalidTransition(
            "the confirmed intent has changed".into(),
        ));
    }
    let projection = evaluate_acceptance_transition(
        &state.work_uid,
        candidate,
        *intent,
        record,
        WriteAuthoritySource::IndependentVerifier,
    )
    .map_err(|error| CommitError::InvalidTransition(error.to_string()))?;
    state.lifecycle = match projection {
        LifecycleProjection::Accepted => WorkLifecycleV3::Accepted,
        LifecycleProjection::Rejected => WorkLifecycleV3::Rejected,
        LifecycleProjection::ConflictEscalated => WorkLifecycleV3::NeedsManualReconciliation,
        LifecycleProjection::UserAcceptedUnverified { .. } => {
            WorkLifecycleV3::UserAcceptedUnverified
        }
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_manual_acceptance_replays_but_cannot_be_written_again() {
        let owner = ConversationId("owner".into());
        let uid = WorkUid("work".into());
        let submitted = WorkLedgerV3 {
            work_uid: uid.clone(),
            owner: owner.clone(),
            detached: false,
            revision: WorkRevision(4),
            lifecycle: WorkLifecycleV3::Submitted,
            active_run: None,
            run_terminal: None,
            journal_cursor: JournalSeq(4),
            control: Default::default(),
        };
        let change = LedgerChange::ApplyControl {
            request: LedgerRequest {
                work_uid: uid,
                caller: owner,
                expected: submitted.revision,
            },
            change: Box::new(WorkControlChange {
                command: WorkCommand::AcceptanceAcceptUnverified,
                payload: serde_json::json!({"confirm":true,"reason_code":"historical"}),
                actor: "user".into(),
                at_ms: 5,
                command_id: "old-event".into(),
                submission: None,
            }),
        };
        let replayed = reduce(Some(&submitted), submitted.revision, &change, JournalSeq(5))
            .expect("historical decisions must remain readable");
        assert_eq!(replayed.lifecycle, WorkLifecycleV3::UserAcceptedUnverified);
        assert!(replayed.control.manual_acceptance_audit.is_none());
        assert!(reduce_new(Some(&submitted), submitted.revision, &change, JournalSeq(5)).is_err());
    }
}
