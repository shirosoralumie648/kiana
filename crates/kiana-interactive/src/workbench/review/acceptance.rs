use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest},
    errors::ErrorCode,
    foreground::{GateOutcome, SpecTestConflict, Verdict},
    partitions::{
        AcceptanceDecider, AcceptanceReason, AcceptanceSnapshot, FindingSeverity, WorkHeader,
    },
};
use serde_json::{Value, json};

use super::{Confirmation, ReviewAction, command, line, list, state};

pub const ACCEPTANCE_ACTIONS: [WorkCommand; 5] = [
    WorkCommand::AcceptanceSubmit,
    WorkCommand::AcceptanceProve,
    WorkCommand::AcceptanceReplan,
    WorkCommand::AcceptanceCloseOrReconcile,
    WorkCommand::AcceptanceAcceptUnverified,
];

pub const UNVERIFIED_WARNING: &str = "This is NOT a verified pass";

pub struct AcceptanceBarView<'a> {
    pub snapshot: &'a AcceptanceSnapshot,
}

impl AcceptanceBarView<'_> {
    pub fn render(&self, now_ms: u64) -> String {
        let snapshot = self.snapshot;
        let acceptance = &snapshot.acceptance;
        let mut verdict = acceptance
            .verdict
            .as_ref()
            .map(|value| state(value, Verdict::as_str))
            .unwrap_or("Not generated");
        let mut outcome = acceptance
            .gate_outcome
            .as_ref()
            .map(|value| state(value, GateOutcome::as_str))
            .unwrap_or("Not generated");
        let is_conflict = acceptance.spec_test_conflict.is_some()
            || verdict == "SpecTestConflict"
            || outcome == "SpecTestConflict";
        if is_conflict {
            verdict = Verdict::SpecTestConflict.as_str();
            outcome = GateOutcome::SpecTestConflict.as_str();
        }
        let submission = snapshot
            .acceptance_key
            .as_ref()
            .map(|key| key.submission_seq.to_string())
            .unwrap_or_else(|| "Not generated".into());
        let mut rows = vec![format!(
            "Acceptance gate\nVerdict: {verdict}\nGateOutcome: {outcome}\nsubmission_seq: {submission}"
        )];
        match (verdict, outcome) {
            ("Passed", "Accept") => rows.push("Accepted by the gate".into()),
            ("Failed", "Reject") => rows.push("Rejected by the gate".into()),
            ("Unverified", "StaySubmitted" | "NeedsManualReconciliation") => {
                rows.push("Verification unresolved · Submitted".into());
            }
            ("Unverified", _) => rows.push("Verification unresolved".into()),
            ("UserAcceptedUnverified", _) => rows.push(UNVERIFIED_WARNING.into()),
            _ => {}
        }
        if outcome == "NeedsManualReconciliation" {
            rows.push("Review the audit trail before closing or reconciling.".into());
        }
        if let (Some(tested), Some(accepted)) = (&snapshot.tested_sha, &snapshot.accepted_sha)
            && tested != accepted
        {
            rows.push("Warning: tested_sha != accepted_sha".into());
        }
        if let Some(tested) = &snapshot.tested_sha {
            rows.push(format!("tested_sha: {}", line(tested)));
        }
        if let Some(accepted) = &snapshot.accepted_sha {
            rows.push(format!("accepted_sha: {}", line(accepted)));
        }
        if let Some(decider) = &snapshot.decider {
            rows.push(format!(
                "Decider: {}",
                state(decider, AcceptanceDecider::as_str)
            ));
        }
        for reason in &snapshot.reasons {
            rows.push(format!(
                "Reason: {}",
                state(reason, AcceptanceReason::as_str)
            ));
        }
        for finding in &snapshot.findings {
            rows.push(format!(
                "Finding {} · {} · {}\nevidence_refs: {}",
                state(&finding.severity, FindingSeverity::as_str),
                line(&finding.message_key),
                list(&finding.message_args),
                list(&finding.evidence_refs),
            ));
        }
        if let Some(deadline) = snapshot.deadline_at_ms {
            rows.push(format!("deadline_at_ms: {deadline}"));
            if verdict == "Unverified" && now_ms >= deadline {
                rows.push("stale_unverified · Request manual reconciliation".into());
            }
        }
        if let Some(conflict) = &acceptance.spec_test_conflict {
            rows.push(render_spec_test_conflict(conflict));
        } else if is_conflict {
            rows.push(
                "SpecTestConflict · Adjudication required · Conflict references unavailable".into(),
            );
        }
        rows.join("\n")
    }

    pub fn actions(&self, now_ms: u64) -> impl Iterator<Item = WorkCommand> + '_ {
        ACCEPTANCE_ACTIONS
            .into_iter()
            .filter(move |action| self.allows(*action, now_ms))
    }

    fn allows(&self, action: WorkCommand, now_ms: u64) -> bool {
        let acceptance = &self.snapshot.acceptance;
        let consistent_conflict = acceptance.spec_test_conflict.is_none()
            || acceptance.verdict == Some(Verdict::SpecTestConflict.into());
        self.snapshot.acceptance_key.is_some()
            && acceptance.validate().is_ok()
            && consistent_conflict
            && ACCEPTANCE_ACTIONS.contains(&action)
            && (action != WorkCommand::AcceptanceAcceptUnverified
                || (acceptance.verdict == Some(Verdict::Unverified.into())
                    && acceptance.gate_outcome == Some(GateOutcome::StaySubmitted.into())
                    && acceptance.spec_test_conflict.is_none()
                    && self
                        .snapshot
                        .deadline_at_ms
                        .is_none_or(|deadline| now_ms < deadline)))
    }

    pub fn begin_action(
        &self,
        action: WorkCommand,
        header: &WorkHeader,
        mut payload: Value,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<ReviewAction<WorkCommandRequest>, ErrorCode> {
        if !self.allows(action, now_ms) || !payload.is_object() || idempotency_key.trim().is_empty()
        {
            return Err(ErrorCode::InvalidParams);
        }
        if action == WorkCommand::AcceptanceAcceptUnverified {
            if !nonempty_text(&payload["reason_code"]) {
                return Err(ErrorCode::InvalidParams);
            }
            payload["confirm"] = json!(true);
        }
        if action == WorkCommand::AcceptanceProve
            && !payload["evidence_refs"]
                .as_array()
                .is_some_and(|refs| !refs.is_empty() && refs.iter().all(nonempty_text))
        {
            return Err(ErrorCode::InvalidParams);
        }
        let mut request = command(header, action, payload, idempotency_key);
        request.acceptance_key = self.snapshot.acceptance_key.clone();
        request.validate()?;

        let warning = match action {
            WorkCommand::AcceptanceAcceptUnverified => UNVERIFIED_WARNING,
            WorkCommand::AcceptanceCloseOrReconcile => {
                "Close or reconcile the submission with an audit record"
            }
            _ => return Ok(ReviewAction::Ready(request)),
        };
        let prompt = format!(
            "{} · Work {} · revision {}\n{warning}",
            action.as_str(),
            line(&header.work_uid),
            header.revision,
        );
        Ok(ReviewAction::Confirm(Confirmation::new(request, prompt)))
    }

    pub fn confirm(
        &self,
        confirmation: &mut Confirmation<WorkCommandRequest>,
        header: &WorkHeader,
        now_ms: u64,
    ) -> Result<Option<WorkCommandRequest>, ErrorCode> {
        let Some(request) = &confirmation.command else {
            return Ok(None);
        };
        if !matches!(
            request.command,
            WorkCommand::AcceptanceAcceptUnverified | WorkCommand::AcceptanceCloseOrReconcile
        ) || !self.allows(request.command, now_ms)
            || request.acceptance_key != self.snapshot.acceptance_key
            || request.work_uid != header.work_uid
            || request.expected_revision != Some(header.revision)
            || request.expected_owner_epoch != Some(header.owner_epoch)
        {
            confirmation.cancel();
            return Err(ErrorCode::Conflict);
        }
        Ok(confirmation.confirm())
    }
}

fn nonempty_text(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

fn render_spec_test_conflict(conflict: &SpecTestConflict) -> String {
    format!(
        "SpecTestConflict · User adjudication required\n\
         frozen_clause_refs: {}\nreproduction_evidence_refs (read-only): {}\n\
         Review the frozen clauses and reproduction evidence, then choose whether to revise the contract or correct the tests.",
        list(&conflict.frozen_clause_refs),
        list(&conflict.reproduction_evidence_refs),
    )
}
