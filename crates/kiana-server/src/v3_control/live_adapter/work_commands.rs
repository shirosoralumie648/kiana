//! Validates evidence bindings and dispatches live Work mutations.

use async_trait::async_trait;
use kiana_session::{
    subagent::work_store::ReconciliationResolution,
    work_d0::control::{WorkControl, WorkControlChange},
    work_engine::WorkEngineRecord,
};
use kiana_session_core::work_protocol::commands::{
    WorkCommand, WorkCommandRequest, check_acceptance_key,
};

use super::*;
use crate::v3_control::traits::AcceptanceSink;

impl LiveAdapter {
    pub(super) async fn execute_work_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        use WorkCommand::*;
        command.validate().map_err(wire_error)?;
        let session = self.session()?;
        let work = self
            .work(&session, &command.work_uid, context.cancellation)
            .await?;
        work.check_command(&session.session_id(), command)?;
        let entries = session.session_manager().get_branch(None);
        let acceptance = work.acceptance(&entries);
        if command.command.is_live_acceptance() {
            check_acceptance(command, &acceptance)?;
        }
        if command.command == AcceptanceCloseOrReconcile
            && work.current.is_none()
            && work.lifecycle() == WorkLifecycle::NeedsManualReconciliation
        {
            return self
                .reconcile_legacy(&session, work, command, context)
                .await;
        }
        if command.command == AcceptanceProve {
            return self
                .prove_acceptance(&session, work, &command.payload, context)
                .await;
        }

        let mut change = WorkControlChange::from_request(
            command,
            context.client_id,
            context.now_ms,
            context.trace_id,
        );
        if command.command == AcceptanceSubmit {
            change.submission = Some(work.submission_key(&command.payload)?);
        } else if command.command == AcceptanceAcceptUnverified {
            if command.expected_revision.is_none() || command.expected_owner_epoch.is_none() {
                return Err(wire_error(ErrorCode::InvalidParams));
            }
            change.submission.clone_from(&command.acceptance_key);
        }
        let updated = self.apply_control(&session, work, change, context).await?;
        work_mutation(command.command, updated, &entries, context)
    }

    async fn prove_acceptance(
        &self,
        session: &AgentSession,
        work: LiveWork,
        payload: &Value,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let references = evidence_refs(payload)?;
        check_cancelled(context.cancellation)?;
        let observed = WorkEngineRecord {
            uid: WorkUid(work.uid.clone()),
            current: work.current,
            legacy: work.legacy,
        };
        let proof = session
            .work_engine()
            .verify_record(&observed, &references, context.now_ms)
            .await
            .map_err(commit_error)?;
        let latest = self
            .work(session, &work.uid, &CancellationToken::new())
            .await?;
        let mut mutation = committed(context, "acceptance.verdict", latest.header());
        mutation.result["verdict"] = json!(proof.verdict.as_str());
        mutation.result["reasons"] = json!(proof.reasons);
        let decision = latest.acceptance(&session.session_manager().get_branch(None));
        mutation.fact.as_mut().expect("committed fact").payload = value(decision)?;
        Ok(mutation)
    }

    async fn apply_control(
        &self,
        session: &AgentSession,
        mut work: LiveWork,
        change: WorkControlChange,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<LiveWork> {
        check_cancelled(context.cancellation)?;
        let observed = WorkEngineRecord {
            uid: WorkUid(work.uid.clone()),
            current: work.current.take(),
            legacy: work.legacy.take(),
        };
        match session
            .work_engine()
            .apply_control_record(&observed, change)
            .await
        {
            Ok(record) => {
                work.current = record.current;
                work.legacy = record.legacy;
                Ok(work)
            }
            Err(error) => {
                let error = commit_error(error);
                if error.code == ErrorCode::Conflict {
                    let latest = self
                        .work(session, &work.uid, &CancellationToken::new())
                        .await?;
                    return Err(ProtocolError::with_data(
                        ErrorCode::Conflict,
                        json!({"current": latest.header()}),
                    ));
                }
                Err(error)
            }
        }
    }

    async fn reconcile_legacy(
        &self,
        session: &AgentSession,
        mut work: LiveWork,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let key = command
            .acceptance_key
            .as_ref()
            .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
        let legacy = work
            .legacy
            .as_ref()
            .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        if legacy
            .tip_run()
            .is_none_or(|run| run.run_id.0 != key.run_id)
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        let (Some(revision), Some(owner_epoch)) =
            (command.expected_revision, command.expected_owner_epoch)
        else {
            return Err(wire_error(ErrorCode::InvalidParams));
        };
        if command.payload["confirm"] != true {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let mut detail = command.payload["detail"]
            .as_object()
            .cloned()
            .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
        detail.insert("resolution".into(), command.payload["outcome"].clone());
        let resolution: ReconciliationResolution = serde_json::from_value(Value::Object(detail))
            .map_err(|_| wire_error(ErrorCode::InvalidParams))?;
        let valid = match &resolution {
            ReconciliationResolution::MarkExecuted { evidence } => !evidence.is_empty(),
            ReconciliationResolution::MarkNotExecutedAndRetry { reason }
            | ReconciliationResolution::Abandon { reason } => !reason.trim().is_empty(),
        };
        if !valid {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        check_cancelled(context.cancellation)?;
        work.legacy = Some(
            session
                .resolve_reconciliation(&work.uid, resolution, revision, owner_epoch)
                .await
                .map_err(|_| wire_error(ErrorCode::Conflict))?,
        );
        let mut snapshot = work.acceptance(&session.session_manager().get_branch(None));
        snapshot.acceptance_key = Some(key.clone());
        snapshot.decider = Some(AcceptanceDecider::ManualReconciliation.into());
        let mut mutation = committed(context, "acceptance.reconciled", work.header());
        mutation.result["closed"] = json!(work.lifecycle() == WorkLifecycle::Closed);
        mutation.fact.as_mut().expect("committed fact").payload = value(snapshot)?;
        Ok(mutation)
    }
}

#[async_trait(?Send)]
impl AcceptanceSink for LiveAdapter {
    async fn acceptance_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        if !command.command.is_live_acceptance() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        self.execute_work_command(command, context).await
    }
}

impl LiveWork {
    pub(super) fn control(&self) -> &WorkControl {
        static EMPTY: std::sync::LazyLock<WorkControl> =
            std::sync::LazyLock::new(WorkControl::default);
        self.current
            .as_ref()
            .map(|work| &work.control)
            .or_else(|| self.legacy.as_ref().map(|work| &work.control))
            .unwrap_or(&EMPTY)
    }

    pub(super) fn is_writable_by(&self, owner: &str) -> bool {
        if let Some(work) = &self.current {
            work.owner.0 == owner && !work.detached
        } else {
            self.legacy
                .as_ref()
                .is_some_and(|work| work.is_writable_by(owner))
        }
    }

    pub(super) fn acceptance_key(&self) -> Option<AcceptanceKey> {
        let control = self.control();
        if let Some(key) = control
            .manual_review_key()
            .or(control.acceptance.key.as_ref())
        {
            return Some(key.clone());
        }
        if control.acceptance.superseded {
            return None;
        }
        if let Some(state) = &self.current {
            return (control.acceptance.proof.is_some()
                || matches!(
                    state.lifecycle,
                    WorkLifecycleV3::Submitted
                        | WorkLifecycleV3::Rejected
                        | WorkLifecycleV3::NeedsManualReconciliation
                ))
            .then(|| ledger_acceptance_key(self, state));
        }
        let legacy = self.legacy.as_ref()?;
        let tip = legacy.tip_run()?;
        let criteria_hash = digest(&json!(legacy.acceptance_criteria));
        let artifact_digest = digest(&json!({
            "work_uid": legacy.work_uid,
            "run_id": tip.run_id.0,
            "run_seq": tip.run_seq,
        }));
        Some(AcceptanceKey {
            work_uid: legacy.work_uid.clone(),
            run_id: tip.run_id.0.clone(),
            submission_seq: tip.run_seq,
            epoch: legacy.owner_epoch,
            criteria_version: 1,
            criteria_hash,
            base: String::new(),
            head: String::new(),
            artifact_digest,
            test_source_hash: String::new(),
            env: "local".into(),
            runner_id: if legacy.state == StoredLifecycle::NeedsManualReconciliation {
                "manual_reconciliation"
            } else {
                "local"
            }
            .into(),
            verifier_id: None,
            policy_version: 1,
            hash_scheme: "sha256-kiana-json".into(),
        })
    }

    fn check_command(&self, owner: &str, command: &WorkCommandRequest) -> ProtocolResult<()> {
        if !self.is_writable_by(owner) {
            return Err(wire_error(ErrorCode::NotFound));
        }
        if matches!(
            command.command,
            WorkCommand::MemoryCandidatePromote | WorkCommand::MemoryCandidateDiscard
        ) && let Some(id) = command.payload["candidate_id"].as_str()
            && !self.control().candidates.contains_key(id)
        {
            return Err(wire_error(ErrorCode::NotFound));
        }
        if let Some(repair) = &self.projection.local_repair {
            command.check_repair_generation(repair.generation)?;
        }
        let header = self.header();
        if command
            .expected_revision
            .is_some_and(|rev| rev != header.revision)
            || command
                .expected_owner_epoch
                .is_some_and(|epoch| epoch != header.owner_epoch)
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": header}),
            ));
        }
        use WorkCommand::*;
        if matches!(
            command.command,
            PlanApprove | PlanReject | PlanChangeGoal | PlanForceAccept
        ) && command.expected_graph_rev.is_none()
        {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        if let (Some(expected), Some(hash)) =
            (command.expected_graph_rev, command.graph_hash.as_ref())
        {
            let frontier = self.plan_frontier();
            if expected != frontier.graph_rev || *hash != frontier.graph_hash {
                return Err(ProtocolError::with_data(
                    ErrorCode::Conflict,
                    json!({"current": frontier}),
                ));
            }
        }
        Ok(())
    }

    fn submission_key(&self, payload: &Value) -> ProtocolResult<AcceptanceKey> {
        let mut key = self.acceptance_key().unwrap_or_else(|| empty_key(self));
        key.submission_seq = self
            .header()
            .revision
            .checked_add(1)
            .ok_or_else(|| wire_error(ErrorCode::Capacity))?;
        if let Some(submission) = payload.get("submission") {
            let Some(metadata) = submission.as_object() else {
                return Err(wire_error(ErrorCode::InvalidParams));
            };
            let mut wire = value(&key)?;
            let fields = wire.as_object_mut().expect("acceptance key object");
            for (field, data) in metadata {
                if matches!(
                    field.as_str(),
                    "work_uid" | "run_id" | "submission_seq" | "epoch" | "hash_scheme"
                ) || (!fields.contains_key(field) && field != "verifier_id")
                {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                fields.insert(field.clone(), data.clone());
            }
            key = serde_json::from_value(wire).map_err(|_| wire_error(ErrorCode::InvalidParams))?;
        }
        Ok(key)
    }
}

pub(super) fn ledger_acceptance_key(work: &LiveWork, state: &WorkLedgerV3) -> AcceptanceKey {
    let mut key = empty_key(work);
    key.submission_seq = state.run_terminal.as_ref().map_or(0, |_| {
        // The run identifier remains the submission binding as later metadata writes update revision.
        1
    });
    if state.lifecycle == WorkLifecycleV3::NeedsManualReconciliation {
        key.runner_id = "manual_reconciliation".into();
    }
    key
}

fn empty_key(work: &LiveWork) -> AcceptanceKey {
    let goal = work.header().goal_contract;
    let run = work
        .current
        .as_ref()
        .and_then(|state| state.run_terminal.as_ref());
    let run_id = run.map_or_else(String::new, |run| run.run_id.0.clone());
    AcceptanceKey {
        work_uid: work.uid.clone(),
        run_id,
        submission_seq: 0,
        epoch: work.header().owner_epoch,
        criteria_version: goal.intent_revision.saturating_add(1),
        criteria_hash: digest(&json!(goal)),
        base: String::new(),
        head: String::new(),
        artifact_digest: digest(&json!([work.uid, run])),
        test_source_hash: String::new(),
        env: "local".into(),
        runner_id: "local".into(),
        verifier_id: None,
        policy_version: 1,
        hash_scheme: "sha256-kiana-json".into(),
    }
}

fn check_acceptance(
    command: &WorkCommandRequest,
    current: &AcceptanceSnapshot,
) -> ProtocolResult<()> {
    if current.acceptance.spec_test_conflict.is_some()
        || (current.acceptance.gate_outcome == Some(GateOutcome::NeedsManualReconciliation.into())
            && command.command != WorkCommand::AcceptanceCloseOrReconcile)
    {
        return Err(ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({"current": current}),
        ));
    }
    if let Some(expected) = &command.acceptance_key {
        let authoritative = current.acceptance_key.as_ref().ok_or_else(|| {
            ProtocolError::with_data(ErrorCode::Conflict, json!({"current": current}))
        })?;
        check_acceptance_key(expected, authoritative)?;
    }
    Ok(())
}

fn evidence_refs(payload: &Value) -> ProtocolResult<Vec<&str>> {
    if !payload.is_null() && !payload.is_object() {
        return Err(wire_error(ErrorCode::InvalidParams));
    }
    if payload["evidence_refs"].is_null() {
        return Ok(Vec::new());
    }
    payload["evidence_refs"]
        .as_array()
        .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?
        .iter()
        .map(|reference| {
            reference
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| wire_error(ErrorCode::InvalidParams))
        })
        .collect()
}

fn work_mutation(
    command: WorkCommand,
    work: LiveWork,
    entries: &[SessionEntry],
    context: &RequestContext<'_>,
) -> ProtocolResult<Mutation<Value>> {
    use WorkCommand::*;
    let event = match command {
        AcceptanceSubmit => "acceptance.submitted",
        AcceptanceReplan => "acceptance.superseded",
        AcceptanceCloseOrReconcile | AcceptanceAcceptUnverified => "acceptance.decided",
        _ => "entry_appended",
    };
    let mut mutation = committed(context, event, work.header());
    let result = &mut mutation.result;
    match command {
        AcceptanceSubmit => {
            let key = work.acceptance_key();
            result["submission_seq"] = json!(key.as_ref().map(|key| key.submission_seq));
            result["acceptance_key"] = value(key)?;
        }
        AcceptanceReplan | ReviewReplan => {
            result["new_plan_revision"] = json!(work.control().graph_revision);
        }
        AcceptanceCloseOrReconcile => {
            result["closed"] = json!(work.lifecycle() == WorkLifecycle::Closed)
        }
        AcceptanceAcceptUnverified => result["user_accepted_unverified"] = json!(true),
        _ => {}
    }
    if event.starts_with("acceptance.") {
        let mut snapshot = work.acceptance(entries);
        if command == AcceptanceReplan {
            snapshot.acceptance.gate_outcome = Some(GateOutcome::Superseded.into());
        }
        mutation.fact.as_mut().expect("committed fact").payload = value(snapshot)?;
    }
    Ok(mutation)
}
