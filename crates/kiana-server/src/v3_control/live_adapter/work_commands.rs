//! Validates evidence bindings and dispatches live Work mutations.

use async_trait::async_trait;
use kiana_session::{
    subagent::work_store::ReconciliationResolution,
    work_d0::{
        ConversationId,
        control::{PlanDisposition, WorkControl, WorkControlChange},
        ledger::{LedgerChange, LedgerRequest},
    },
};
use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest, check_acceptance_key},
    partitions::{PlanFrontier, PlanNodeState, PlanNodeView, ProgressView},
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
        if command.command == AcceptanceProve
            && command.payload["evidence_refs"].is_null()
            && let Some(legacy) = work.legacy.as_ref().filter(|_| work.current.is_none())
        {
            check_cancelled(context.cancellation)?;
            let result = session
                .work_engine()
                .verify(legacy.work_id)
                .await
                .map_err(|_| wire_error(ErrorCode::Conflict))?;
            let latest = self
                .work(&session, &work.uid, &CancellationToken::new())
                .await?;
            let mut mutation = committed(context, "acceptance.verdict", latest.header());
            mutation.result["verdict"] = json!(result.verdict.as_str());
            mutation.result["reasons"] = json!(result.reasons);
            let decision = latest.acceptance(&session.session_manager().get_branch(None));
            mutation.fact.as_mut().expect("committed fact").payload = value(decision)?;
            return Ok(mutation);
        }

        let mut change = WorkControlChange::from_request(
            command,
            context.client_id,
            context.now_ms,
            context.trace_id,
        );
        if command.command == AcceptanceSubmit {
            change.submission = Some(work.submission_key(&command.payload)?);
        }
        if command.command == AcceptanceProve && work.legacy.is_some() {
            check_evidence(&work, &command.payload)?;
        }
        let mut updated = self.apply_control(&session, work, change, context).await?;
        if command.command.is_live_acceptance() {
            self.clear_acceptance_projection(&session, &updated.uid);
            updated.projection.acceptance = None;
        }
        work_mutation(command.command, updated, &entries, context)
    }

    async fn apply_control(
        &self,
        session: &AgentSession,
        mut work: LiveWork,
        change: WorkControlChange,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<LiveWork> {
        check_cancelled(context.cancellation)?;
        let write = if let Some(current) = &work.current {
            let ledger = Self::ledger(session).ok_or_else(|| wire_error(ErrorCode::NotFound))?;
            ledger
                .commit_async(
                    current.revision,
                    LedgerChange::ApplyControl {
                        request: LedgerRequest {
                            work_uid: current.work_uid.clone(),
                            caller: ConversationId(session.session_id()),
                            expected: current.revision,
                        },
                        change: Box::new(change),
                    },
                )
                .await
                .map(|_| None)
        } else {
            let legacy = work
                .legacy
                .as_ref()
                .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
            session
                .work_engine()
                .apply_control(legacy, change)
                .await
                .map(Some)
        };
        match write {
            Ok(Some(header)) => {
                work.legacy = Some(header);
                Ok(work)
            }
            Ok(None) => {
                self.work(session, &work.uid, &CancellationToken::new())
                    .await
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

    fn clear_acceptance_projection(&self, session: &AgentSession, work_uid: &str) {
        if let Some(projection) = crate::lock_unpoisoned(&self.projections)
            .get_mut(&(session.session_id(), work_uid.to_owned()))
        {
            projection.acceptance = None;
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
        work.projection.acceptance = None;
        self.clear_acceptance_projection(session, &work.uid);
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

    pub(super) fn plan_frontier(&self) -> PlanFrontier {
        let control = self.control();
        let objective = self.header().goal_contract.objective;
        let graph_hash = digest(&json!([
            self.uid,
            control.graph_revision,
            objective,
            control.plan
        ]));
        let mut progress = ProgressView {
            completed: 0,
            total: 0,
            blocked: 0,
        };
        let mut nodes = Vec::new();
        if !objective.is_empty() {
            let state = match control.plan {
                PlanDisposition::Approved => PlanNodeState::Ready,
                PlanDisposition::Rejected => PlanNodeState::Blocked,
                PlanDisposition::Pending => PlanNodeState::Pending,
            };
            progress.total = 1;
            progress.blocked = u32::from(state == PlanNodeState::Blocked);
            nodes.push(PlanNodeView {
                node_id: self.uid.clone(),
                title: objective,
                state: state.into(),
                prerequisites: Vec::new(),
                child_work_uid: None,
            });
        }
        PlanFrontier {
            work_uid: self.uid.clone(),
            graph_rev: control.graph_revision,
            graph_hash,
            nodes,
            progress,
        }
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

fn check_evidence(work: &LiveWork, payload: &Value) -> ProtocolResult<()> {
    if let Some(refs) = payload["evidence_refs"].as_array() {
        for reference in refs {
            let id = reference
                .as_str()
                .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
            work.evidence(id)
                .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        }
    }
    Ok(())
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
