//! Reads decision, receipt, and handoff partitions from durable Work records.

use kiana_session::work_d0::control::WorkControlChange;
use kiana_session::work_engine::{WorkEngineError, project_record_receipts};
use kiana_session_core::work_protocol::{
    WireState,
    commands::WorkCommand,
    partitions::{DecisionRecord, HandoffPacket, Receipt},
};

use super::*;

const MAX_HANDOFF_EVIDENCE: usize = 64;

impl LiveAdapter {
    pub(super) async fn control_history(
        &self,
        session: &AgentSession,
        work: &LiveWork,
        token: &CancellationToken,
    ) -> ProtocolResult<Vec<WorkControlChange>> {
        let Some(current) = &work.current else {
            return Ok(work.control().last_change.iter().cloned().collect());
        };
        let history = session
            .work_engine()
            .control_history(&current.work_uid, current.journal_cursor)
            .await;
        check_cancelled(token)?;
        let mut history = history.map_err(|error| match error {
            WorkEngineError::Commit(error) => commit_error(error),
            _ => wire_error(ErrorCode::SessionBusy),
        })?;
        if let Some(change) = work
            .legacy
            .as_ref()
            .and_then(|work| work.control.last_change.as_ref())
            && history
                .iter()
                .all(|later| later.command_id != change.command_id)
        {
            history.insert(0, change.clone());
        }
        Ok(history)
    }
}

impl LiveWork {
    pub(super) fn receipts(&self) -> Vec<Receipt> {
        project_record_receipts(
            self.current.as_ref(),
            self.legacy.as_ref(),
            &self.header().goal_contract.objective,
        )
    }

    pub(super) fn decisions(
        &self,
        entries: &[SessionEntry],
        history: &[WorkControlChange],
    ) -> Vec<DecisionRecord> {
        let mut decisions = Vec::new();
        for view in fold_approvals(entries, 0) {
            if view.record.work_uid.as_deref() != Some(&self.uid) {
                continue;
            }
            if let Some(decision) = view.decision {
                decisions.push(DecisionRecord {
                    decision_id: view.record.approval_id,
                    work_uid: self.uid.clone(),
                    round: 0,
                    reason_code: format!("approval.{}", decision.decision.as_str()),
                    selected_refs: vec![view.record.tool_call_id],
                    evidence_refs: Vec::new(),
                    decided_at_ms: decision.decided_at_ms,
                });
            }
        }
        for entry in entries {
            let SessionEntry::Custom(entry) = entry else {
                continue;
            };
            let Some(data) = &entry.data else {
                continue;
            };
            if entry.custom_type != "kiana.work.verification" || data["workUid"] != self.uid {
                continue;
            }
            let (Some(verdict), Some(decided_at_ms)) =
                (data["verdict"].as_str(), data["decidedAtMs"].as_u64())
            else {
                continue;
            };
            decisions.push(DecisionRecord {
                decision_id: entry.id.clone(),
                work_uid: self.uid.clone(),
                round: 0,
                reason_code: format!("verification.{verdict}"),
                selected_refs: data["runId"]
                    .as_str()
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
                evidence_refs: Vec::new(),
                decided_at_ms,
            });
        }
        decisions.extend(
            history
                .iter()
                .filter(|change| is_decision(change.command))
                .map(|change| DecisionRecord {
                    decision_id: change.command_id.clone(),
                    work_uid: self.uid.clone(),
                    round: change
                        .submission
                        .as_ref()
                        .map_or(0, |key| key.submission_seq),
                    reason_code: change.command.as_str().into(),
                    selected_refs: Vec::new(),
                    evidence_refs: change
                        .payload
                        .get("evidence_refs")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    decided_at_ms: change.at_ms,
                }),
        );
        decisions.sort_by(|left, right| {
            (left.decided_at_ms, &left.decision_id).cmp(&(right.decided_at_ms, &right.decision_id))
        });
        decisions
    }

    pub(super) fn handoff(&self) -> ProtocolResult<HandoffPacket> {
        let header = self.header();
        let lifecycle = self.lifecycle();
        let summary = header.goal_contract.objective;
        if summary.trim().is_empty() {
            return Err(wire_error(ErrorCode::HandoffIncomplete));
        }
        let mut evidence = self
            .results()
            .flat_map(|(run, result)| {
                result
                    .evidence
                    .iter()
                    .map(move |item| (result.finished_at_ms, run, item))
            })
            .collect::<Vec<_>>();
        evidence.sort_by(|(left_at, left_run, left), (right_at, right_run, right)| {
            (right_at, right_run, right.seq).cmp(&(left_at, left_run, left.seq))
        });
        let omitted = evidence.len().saturating_sub(MAX_HANDOFF_EVIDENCE);
        let mut handles = Vec::new();
        let mut completed = Vec::new();
        for (_, run, item) in evidence.into_iter().take(MAX_HANDOFF_EVIDENCE) {
            let id = evidence_id(run, item.seq);
            let handle = self.evidence_preview(&id, None, false)?.evidence;
            if item.status == "succeeded"
                && handle.status == WireState::Known(EvidenceStatus::Available)
            {
                completed.push(format!("{} completed", item.tool));
            }
            handles.push(handle);
        }
        let source_version = digest(&json!([
            header.work_uid,
            header.revision,
            header.contract_hash,
            handles
        ]));
        for handle in &mut handles {
            // Handoff references the packet's evidence snapshot. The observed version
            // still identifies the original tool output.
            handle.source_version.clone_from(&source_version);
        }
        let mut unknowns = Vec::new();
        if handles.is_empty() {
            unknowns.push("No tool evidence has been recorded for this Work.".into());
        }
        if omitted > 0 {
            unknowns.push(format!(
                "{omitted} older evidence records are available in the evidence list."
            ));
        }
        let (outstanding, next_steps, do_nothing) = handoff_steps(lifecycle);
        Ok(HandoffPacket {
            state: lifecycle.as_str().into(),
            severity: WireState::UnsupportedState("Unknown".into()),
            summary,
            completed,
            outstanding: outstanding.into_iter().map(str::to_owned).collect(),
            risks: (lifecycle == WorkLifecycle::NeedsManualReconciliation)
                .then_some("The recorded outcome requires manual reconciliation.".into())
                .into_iter()
                .collect(),
            unknowns,
            next_steps: next_steps.into_iter().map(str::to_owned).collect(),
            evidence: handles,
            assumptions: Vec::new(),
            do_nothing: Some(do_nothing.into()),
            source_version,
        })
    }
}

fn is_decision(command: WorkCommand) -> bool {
    command.is_live_acceptance()
        || matches!(
            command,
            WorkCommand::PlanApprove
                | WorkCommand::PlanReject
                | WorkCommand::PlanChangeGoal
                | WorkCommand::PlanForceAccept
                | WorkCommand::BudgetAcceptPartial
                | WorkCommand::ReviewContinue
                | WorkCommand::ReviewRequestEvidence
                | WorkCommand::ReviewRequestChange
                | WorkCommand::ReviewReplan
                | WorkCommand::ReviewRevoke
                | WorkCommand::ReviewReassign
        )
}

fn handoff_steps(
    lifecycle: WorkLifecycle,
) -> (Option<&'static str>, Option<&'static str>, &'static str) {
    match lifecycle {
        WorkLifecycle::AwaitingApproval => (
            Some("A tool approval is pending."),
            Some("Review the pending approval."),
            "The tool remains blocked pending approval.",
        ),
        WorkLifecycle::Running => (
            Some("The current run is in progress."),
            None,
            "The current run can continue.",
        ),
        WorkLifecycle::Submitted => (
            Some("Acceptance has not been resolved."),
            Some("Review the submission and its evidence."),
            "The Work remains submitted.",
        ),
        WorkLifecycle::NeedsManualReconciliation => (
            Some("The execution outcome needs reconciliation."),
            Some("Review the recorded execution before deciding."),
            "The execution outcome remains unresolved.",
        ),
        WorkLifecycle::Open => (Some("The Work is open."), None, "The Work remains open."),
        _ => (None, None, "The current Work state is retained."),
    }
}
