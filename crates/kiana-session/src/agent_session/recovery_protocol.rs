//! Session-owned application of the four-phase recovery plan.

use std::collections::{BTreeMap, HashMap, HashSet};

use kiana_agent_core::types::AgentToolResult;
use kiana_ai::types::ToolCall;
use kiana_session_core::recovery as protocol;
use protocol::{
    ApprovalBinding, ApprovalFact, ApprovalStatus, BackgroundFact, CrashSignature,
    DeadLetterDecision, DeadLetterGuard, EffectClass, EffectRegistry, EffectStatus,
    EvidenceLocator, EvidenceSource, ExecutionFact, ExecutionKey, ExecutionPhase, ExecutionResult,
    LeaseView, ProposalBinding, RecoveryAction, RecoveryAudit, RecoveryPhase, RecoveryProposal,
    RunFact, RunTerminalFact, SyntheticResultReason, TerminalKind, ToolOutcome, TranscriptCallFact,
    UnknownReason, WorkTranscriptFacts, plan_work_recovery,
};
pub use protocol::{
    Decider, LateResultArchived, ProposalState, RecoveryDecision, RecoveryFacts, RecoveryReport,
    RecoveryTrigger, TerminalReceipt, WorkRecoveryPlan,
};

use super::*;
use crate::approval_broker::{self as broker, ApprovalView};
use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
use crate::subagent::{WorkId, WorkRecord, WorkRecoveryReport, WorkResult, WorkTerminal};

pub const RECOVERY_PROPOSAL: &str = "kiana.recovery.proposal";
pub const RECOVERY_DECISION: &str = "kiana.recovery.decision";
pub const RECOVERY_DEAD_LETTER: &str = "kiana.recovery.dead_letter";
pub const RECOVERY_STATE: &str = "kiana.recovery.state";
pub const RECOVERY_LATE_RESULT: &str = "kiana.recovery.late_result";
pub const RECOVERY_UNREPLAYABLE: &str = "kiana.recovery.unreplayable";
pub(crate) const RECOVERY_RUN_COMPLETION: &str = "kiana.recovery.run_completion";
pub(crate) const RECOVERY_EXPIRY: &str = "kiana.approval.recovery_expiry";
const CHAT_SCOPE: &str = "session-transcript";

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error("recovery cancelled")]
    Cancelled,
    #[error("recovery write ownership unavailable")]
    Lease,
    #[error("recovery storage: {0}")]
    Storage(String),
    #[error("recovery plan is stale")]
    StalePlan,
    #[error(
        "only an authorized host or user may decide a proposal, and only a user may clear a dead letter"
    )]
    Unauthorized,
    #[error("unknown recovery proposal")]
    UnknownProposal,
    #[error("retry blocked: {0:?}")]
    RetryBlocked(protocol::RetryBlocked),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedRecovery {
    pub report: RecoveryReport,
    pub work: Option<WorkRecoveryReport>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RecoveryState {
    pub guard: DeadLetterGuard,
    pub retry_gate: protocol::RetryGate,
    #[serde(default)]
    pub provider_network_attempts: u8,
}

#[derive(Clone)]
struct ObservedCall {
    call: ToolCall,
    entry_id: String,
    work: Option<(WorkId, String)>,
    outcome: Option<ToolOutcome>,
}

#[derive(Default)]
struct Snapshot {
    headers: Vec<WorkHeader>,
    branch: Vec<SessionEntry>,
    calls: HashMap<String, Vec<ObservedCall>>,
    approvals: HashMap<String, ApprovalView>,
    live: HashSet<WorkId>,
    completions: HashMap<String, (WorkResult, EvidenceLocator)>,
    background: Vec<protocol::BackgroundTaskFact>,
}

impl Snapshot {
    fn work(&self, uid: &str) -> Option<&WorkHeader> {
        self.headers.iter().find(|header| header.work_uid == uid)
    }

    fn chat_call(&self, id: &str) -> Option<&ObservedCall> {
        self.calls.get(id)?.iter().find(|call| call.work.is_none())
    }

    fn work_call(&self, work_id: WorkId, run_id: &str, id: &str) -> Option<&ObservedCall> {
        self.calls
            .get(id)?
            .iter()
            .find(|call| {
                call.work
                    .as_ref()
                    .is_some_and(|(id, run)| *id == work_id && run == run_id)
            })
            .or_else(|| self.chat_call(id))
    }

    fn call(&self, key: &ExecutionKey) -> Option<&ObservedCall> {
        if key.work_uid == CHAT_SCOPE {
            self.chat_call(&key.tool_call_id)
        } else {
            self.work_call(
                WorkId(key.work_id.parse().ok()?),
                &key.run_id,
                &key.tool_call_id,
            )
        }
    }

    fn approval(&self, key: &ExecutionKey) -> Option<&ApprovalView> {
        self.approvals.values().find(|view| {
            view.record.tool_call_id == key.tool_call_id
                && view.record.run_id == key.run_id
                && view.record.work_id.to_string() == key.work_id
        })
    }
}

/// Recovery runs on the session's local executor and shares its writer lease and ledger.
pub struct RecoveryEngine<'a> {
    session: &'a AgentSession,
}

impl<'a> RecoveryEngine<'a> {
    pub fn new(session: &'a AgentSession) -> Self {
        Self { session }
    }

    pub async fn preview(&self, facts: RecoveryFacts) -> WorkRecoveryPlan {
        plan_work_recovery(&facts)
    }

    pub async fn run(
        &self,
        facts: RecoveryFacts,
        cancel: &CancellationToken,
    ) -> Result<RecoveryReport, RecoveryError> {
        let _lock = self.enter(cancel).await?;
        let snapshot = self.snapshot(true, cancel).await?;
        Ok(self
            .run_locked(facts, snapshot, cancel, false)
            .await?
            .report)
    }

    pub(super) async fn run_session(
        &self,
        trigger: RecoveryTrigger,
        cancel: &CancellationToken,
    ) -> Result<AppliedRecovery, RecoveryError> {
        let _lock = self.enter(cancel).await?;
        let snapshot = self.snapshot(true, cancel).await?;
        let facts = self.facts(trigger, &snapshot).await?;
        self.run_locked(facts, snapshot, cancel, true).await
    }

    pub(super) async fn preview_session(
        &self,
        trigger: RecoveryTrigger,
    ) -> Result<WorkRecoveryPlan, RecoveryError> {
        let snapshot = self.snapshot(true, &CancellationToken::new()).await?;
        let facts = self.facts(trigger, &snapshot).await?;
        Ok(self.preview(facts).await)
    }

    async fn enter(
        &self,
        cancel: &CancellationToken,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>, RecoveryError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(RecoveryError::Cancelled),
            guard = self.session.core.recovery_lock.lock() => Ok(guard),
        }
    }

    fn owned(&self) -> bool {
        self.session.execution_refusal().is_none() && !self.session.core.side_active()
    }

    async fn snapshot(
        &self,
        children: bool,
        cancel: &CancellationToken,
    ) -> Result<Snapshot, RecoveryError> {
        check_cancel(cancel)?;
        let branch = self.session.core.branch();
        let approvals = broker::fold_approvals(&branch, 0)
            .into_iter()
            .map(|view| (view.record.approval_id.clone(), view))
            .collect();
        let mut snapshot = Snapshot {
            approvals,
            branch,
            ..Snapshot::default()
        };
        let parent = self.session.session_id();
        if self.owned()
            && let Some(store) = self.session.durable_work_store()
        {
            snapshot.headers = store.list_work_headers(&parent).await.map_err(storage)?;
        }
        for header in &snapshot.headers {
            if let Some(run) = header.active_run()
                && crate::subagent::work_store::work_is_live(&parent, run.work_id, &run.run_id)
            {
                snapshot.live.insert(run.work_id);
            }
        }
        observe_calls(&snapshot.branch, None, &mut snapshot.calls);
        if children {
            for header in &snapshot.headers {
                check_cancel(cancel)?;
                if snapshot.live.contains(&header.work_id) {
                    continue;
                }
                if let Some(run) = header.tip_run()
                    && let Some(path) = run.session_file()
                    && let Ok(entries) = read_child_branch(path)
                {
                    observe_calls(
                        &entries,
                        Some((run.work_id, run.run_id.0.clone())),
                        &mut snapshot.calls,
                    );
                    if let Some(completion) = recorded_completion(&entries, run) {
                        snapshot
                            .completions
                            .insert(run.run_id.0.clone(), completion);
                    }
                }
            }
        }
        if children
            && self.owned()
            && let Some(manager) = self.session.background_task_manager()
        {
            let records = manager.list(&parent).await.map_err(storage)?;
            check_cancel(cancel)?;
            for record in records
                .into_iter()
                .filter(|record| !crate::background::record_is_live(record))
            {
                let state = match record.status {
                    crate::background::BackgroundTaskStatus::Queued => {
                        protocol::BackgroundState::Queued
                    }
                    status if status.is_terminal() => protocol::BackgroundState::Terminal {
                        terminal_seq: record.terminal_seq,
                        notified: record.notified,
                    },
                    _ => protocol::BackgroundState::Dispatched,
                };
                snapshot.background.push(protocol::BackgroundTaskFact {
                    evidence: EvidenceLocator::new(EvidenceSource::Background, &record.task_id),
                    task_id: record.task_id,
                    owner_epoch: 1,
                    work_backed: record.work_backed,
                    attempts: record.attempts.min(u8::MAX.into()) as u8,
                    state,
                });
            }
        }
        Ok(snapshot)
    }

    async fn facts(
        &self,
        trigger: RecoveryTrigger,
        snapshot: &Snapshot,
    ) -> Result<RecoveryFacts, RecoveryError> {
        let now_ms = broker::now_ms();
        let epoch = match &trigger {
            RecoveryTrigger::UserResume { work_uid } => snapshot
                .work(work_uid)
                .map_or(1, |header| header.owner_epoch),
            _ => 1,
        };
        let mut facts = RecoveryFacts {
            now_ms,
            trigger,
            approvals: Vec::new(),
            executions: Vec::new(),
            runs: Vec::new(),
            transcript: protocol::TranscriptFacts::default(),
            background: snapshot
                .background
                .iter()
                .cloned()
                .map(BackgroundFact::Task)
                .collect(),
            lease: LeaseView {
                owned: self.owned(),
                owner_epoch: epoch,
                current_owner_epoch: epoch,
            },
        };
        let mut works = BTreeMap::new();
        for header in &snapshot.headers {
            if !header.is_writable_by(&self.session.session_id())
                || snapshot.live.contains(&header.work_id)
                || (header.runs.is_empty()
                    && !snapshot
                        .approvals
                        .values()
                        .any(|view| view.record.work_id == header.work_id.0))
            {
                continue;
            }
            let work = WorkTranscriptFacts {
                work_uid: header.work_uid.clone(),
                work_id: header.work_id.0.to_string(),
                entries: snapshot
                    .branch
                    .iter()
                    .map(crate::work_context::transcript_entry_fact)
                    .collect(),
                runs: header
                    .active_run()
                    .and_then(|run| {
                        let (result, evidence) = snapshot.completions.get(&run.run_id.0)?;
                        Some(protocol::TranscriptRunFact {
                            run_id: run.run_id.0.clone(),
                            state: protocol::TranscriptRunState::ReadyToFinalize {
                                kind: terminal_kind(&result.terminal),
                            },
                            evidence: evidence.clone(),
                        })
                    })
                    .into_iter()
                    .collect(),
                checkpoints_v3: snapshot
                    .branch
                    .iter()
                    .filter_map(crate::work_context::work_checkpoint_v3)
                    .filter(|checkpoint| {
                        checkpoint.work_uid == header.work_uid
                            && header.runs.contains_key(&checkpoint.run_id)
                    })
                    .collect(),
                checkpoints_v2: crate::work_context::unbound_work_checkpoint_hint(
                    &snapshot.branch,
                    header.work_id,
                    Some(&header.work_uid),
                )
                .map(|hint| hint.checkpoint)
                .into_iter()
                .collect(),
                ..Default::default()
            };
            works.insert(header.work_uid.clone(), work);
            for run in header.runs.values() {
                let mut fact = run_fact(header, run);
                fact.resume_binding = self.resume_binding(run);
                let state = self.state(&fact.work_uid, &fact.run_id);
                fact.dead_letter = state.guard.dead_letter().cloned();
                fact.provider_network_attempts = state.provider_network_attempts;
                facts.runs.push(fact);
            }
        }
        let mut owned_calls = HashSet::new();
        for view in snapshot.approvals.values() {
            let record = &view.record;
            owned_calls.insert(record.tool_call_id.as_str());
            let Some(header) = snapshot.headers.iter().find(|header| {
                header.work_id.0 == record.work_id && header.runs.contains_key(&record.run_id)
            }) else {
                continue;
            };
            if !works.contains_key(&header.work_uid) {
                continue;
            }
            let work_uid = record
                .work_uid
                .clone()
                .unwrap_or_else(|| header.work_uid.clone());
            let key = ExecutionKey {
                work_uid,
                work_id: record.work_id.to_string(),
                run_id: record.run_id.clone(),
                tool_call_id: record.tool_call_id.clone(),
                args_digest: record.args_digest.clone(),
            };
            let binding = ApprovalBinding {
                args_digest: record.args_digest.clone(),
                resource_scope: broker::args_digest(&record.resource_scope),
                policy_version: record.policy_version.to_string(),
                profile_hash: record.profile_hash.clone().unwrap_or_default(),
                permission_mode: record.permission_mode.clone(),
            };
            let normalized_status = if self.approval_expired(&record.approval_id) {
                ApprovalStatus::Expired
            } else {
                match view.status {
                    broker::ApprovalStatus::Pending => ApprovalStatus::Pending,
                    broker::ApprovalStatus::ApprovedPendingExecution => ApprovalStatus::Approved,
                    broker::ApprovalStatus::Denied => ApprovalStatus::Denied,
                    broker::ApprovalStatus::Expired => ApprovalStatus::Expired,
                }
            };
            if header
                .runs
                .get(&record.run_id)
                .is_some_and(WorkRecord::is_terminal)
                && header
                    .reconciliation
                    .iter()
                    .any(|fact| fact.run_id.0 == record.run_id)
            {
                // This Run was already manually reconciled and terminalized; ignore its
                // pre-reconciliation approval/outcome_unknown trail on later recovery passes.
                continue;
            }
            if matches!(
                normalized_status,
                ApprovalStatus::Denied | ApprovalStatus::Expired
            ) && header
                .runs
                .get(&record.run_id)
                .is_some_and(WorkRecord::is_terminal)
                && !snapshot
                    .branch
                    .iter()
                    .any(|entry| execution_phase(entry, &record.approval_id).is_some())
            {
                // A closed approval with no execution facts cannot affect an already
                // terminal Run. Older cancellation records may lack an args digest.
                continue;
            }
            let current_binding = if normalized_status == ApprovalStatus::Approved
                && now_ms < record.expires_at_ms
                && !has_execution(&snapshot.branch, &record.approval_id, "dispatch")
            {
                snapshot
                    .work_call(WorkId(record.work_id), &record.run_id, &record.tool_call_id)
                    .and_then(|call| {
                        let run = header.active_run()?;
                        self.preview_approval_binding(run, call)
                    })
            } else {
                None
            };
            facts
                .executions
                .extend(execution_facts(snapshot, &key, &binding, view));
            if let Some(call) =
                snapshot.work_call(WorkId(record.work_id), &record.run_id, &record.tool_call_id)
            {
                let work = works.get_mut(&header.work_uid).expect("eligible Work");
                work.calls.push(call_fact(key.clone(), call));
            }
            facts.approvals.push(ApprovalFact {
                approval_id: record.approval_id.clone(),
                key,
                status: normalized_status,
                expires_at_ms: record.expires_at_ms,
                binding,
                current_binding,
                evidence: EvidenceLocator::new(EvidenceSource::Approval, &record.approval_id),
            });
        }

        for call in snapshot
            .calls
            .values()
            .flatten()
            .filter(|call| !owned_calls.contains(call.call.id.as_str()))
        {
            let Some((id, run_id)) = &call.work else {
                continue;
            };
            let Some(header) = snapshot.headers.iter().find(|header| {
                header.work_id == *id
                    && header
                        .active_run_id
                        .as_ref()
                        .is_some_and(|run| run.0 == *run_id)
            }) else {
                continue;
            };
            let Some(transcript) = works.get_mut(&header.work_uid) else {
                continue;
            };
            let key = ExecutionKey {
                work_uid: header.work_uid.clone(),
                work_id: id.0.to_string(),
                run_id: run_id.clone(),
                tool_call_id: call.call.id.clone(),
                args_digest: String::new(),
            };
            transcript.calls.push(call_fact(key, call));
        }

        facts.transcript.works = works.into_values().collect();
        self.add_chat_facts(snapshot, &mut facts, &owned_calls);
        Ok(facts)
    }

    fn add_chat_facts(
        &self,
        snapshot: &Snapshot,
        facts: &mut RecoveryFacts,
        owned_calls: &HashSet<&str>,
    ) {
        let classification = protocol::classify_recovery(&snapshot.branch);
        let chat_run = self.session.session_id();
        if let Some(turn) = classification.interrupted_turn {
            let mut transcript = WorkTranscriptFacts {
                work_uid: CHAT_SCOPE.to_owned(),
                work_id: CHAT_SCOPE.to_owned(),
                ..Default::default()
            };
            for call in turn.dangling_calls {
                if owned_calls.contains(call.call_id.as_str()) {
                    continue;
                }
                let Some(call) = snapshot.chat_call(&call.call_id) else {
                    continue;
                };
                let key = ExecutionKey {
                    work_uid: CHAT_SCOPE.to_owned(),
                    work_id: CHAT_SCOPE.to_owned(),
                    run_id: chat_run.clone(),
                    tool_call_id: call.call.id.clone(),
                    args_digest: broker::args_digest(&serde_json::json!(call.call.arguments)),
                };
                transcript.calls.push(call_fact(key, call));
            }
            if !transcript.calls.is_empty() {
                facts.transcript.works.push(transcript);
                facts.runs.push(RunFact {
                    work_uid: CHAT_SCOPE.to_owned(),
                    work_id: CHAT_SCOPE.to_owned(),
                    run_id: chat_run.clone(),
                    run_seq: 1,
                    revision: 0,
                    owner_epoch: facts.lease.current_owner_epoch,
                    terminal: None,
                    plan_hash: String::new(),
                    resume_binding: None,
                    provider_network_attempts: 0,
                    dead_letter: None,
                    evidence: EvidenceLocator::new(EvidenceSource::Transcript, &chat_run),
                    created_at_ms: 0,
                    finished_at_ms: None,
                });
            }
        }
    }

    pub(super) fn initialize_chat(&self) -> Result<(), RecoveryError> {
        let mut snapshot = Snapshot {
            branch: self.session.core.branch(),
            ..Default::default()
        };
        observe_calls(&snapshot.branch, None, &mut snapshot.calls);
        let approvals = broker::fold_approvals(&snapshot.branch, broker::now_ms());
        let owned_calls = approvals
            .iter()
            .map(|view| view.record.tool_call_id.as_str())
            .collect();
        let mut facts = RecoveryFacts {
            now_ms: broker::now_ms(),
            trigger: RecoveryTrigger::Startup { process_lost: true },
            approvals: Vec::new(),
            executions: Vec::new(),
            runs: Vec::new(),
            transcript: protocol::TranscriptFacts::default(),
            background: Vec::new(),
            lease: LeaseView {
                owned: self.owned(),
                owner_epoch: 1,
                current_owner_epoch: 1,
            },
        };
        self.add_chat_facts(&snapshot, &mut facts, &owned_calls);
        let plan = plan_work_recovery(&facts);
        if plan.write_epoch.is_some() && self.session.durable_work_store().is_none() {
            for action in &plan.actions {
                if let RecoveryAction::SynthesizeToolResult {
                    key,
                    outcome,
                    effect,
                    reason,
                    ..
                } = action
                {
                    self.synthesize(key, *outcome, *effect, *reason, &snapshot)?;
                }
            }
            self.record_interrupted_turn(&snapshot.branch)?;
        }
        self.rebuild_session_context(&snapshot.branch);
        Ok(())
    }

    fn preview_approval_binding(
        &self,
        run: &WorkRecord,
        call: &ObservedCall,
    ) -> Option<ApprovalBinding> {
        if call.work.as_ref()? != &(run.work_id, run.run_id.0.clone()) {
            return None;
        }
        self.approved_runtime(run)
            .ok()?
            .recovery_approval_binding(&call.call)
            .ok()
    }

    fn approved_runtime(
        &self,
        run: &WorkRecord,
    ) -> Result<crate::subagent::SubagentRuntime, RecoveryError> {
        let path = run.session_file().ok_or(RecoveryError::StalePlan)?;
        let definition = self
            .session
            .load_subagent_definition(&run.request.profile)
            .map_err(|_| RecoveryError::StalePlan)?;
        if run.request.profile_hash.as_deref()
            != Some(crate::subagent::work::compute_profile_hash(&definition).as_str())
        {
            return Err(RecoveryError::StalePlan);
        }
        self.session
            .resume_subagent(
                definition,
                crate::subagent::SubagentRuntimeOptions {
                    depth: run.request.depth,
                    token_budget: run.request.token_budget,
                    approval: crate::subagent::SubagentApprovalMode::Interactive,
                    ..Default::default()
                },
                path,
            )
            .map_err(|_| RecoveryError::StalePlan)
    }

    fn resume_binding(&self, run: &WorkRecord) -> Option<protocol::ResumeBindingCheck> {
        let recorded = run.recovery_binding.clone()?;
        let current = self
            .session
            .load_subagent_definition(&run.request.profile)
            .ok()
            .map(|definition| self.session.work_resume_binding(&definition))
            .unwrap_or_else(|| protocol::ResumeBinding {
                profile_hash: String::new(),
                tool_schema_hash: String::new(),
                binary_version: None,
                contract_sha256: None,
            });
        Some(protocol::ResumeBindingCheck { recorded, current })
    }

    async fn run_locked(
        &self,
        mut facts: RecoveryFacts,
        snapshot: Snapshot,
        cancel: &CancellationToken,
        session_run: bool,
    ) -> Result<AppliedRecovery, RecoveryError> {
        check_cancel(cancel)?;
        let preliminary = plan_work_recovery(&facts);
        let mut attempts = Vec::new();
        if preliminary.write_epoch.is_some() && self.owned() {
            let targets: HashSet<_> = preliminary.actions.iter().filter_map(action_work).collect();
            for run in &mut facts.runs {
                if run.work_uid == CHAT_SCOPE
                    || run.terminal.is_some()
                    || snapshot.work(&run.work_uid).is_none()
                    || matches!(&facts.trigger, RecoveryTrigger::UserResume { work_uid } if *work_uid != run.work_uid)
                    || (!targets.contains(run.work_uid.as_str())
                        && (!matches!(
                            facts.trigger,
                            RecoveryTrigger::Startup { process_lost: true }
                        ) || facts
                            .approvals
                            .iter()
                            .any(|approval| approval.key.run_id == run.run_id)))
                {
                    continue;
                }
                check_cancel(cancel)?;
                let mut state = self.state(&run.work_uid, &run.run_id);
                if state.guard.in_flight() {
                    self.finish_failure(run, &mut state, facts.now_ms)?;
                }
                if state.guard.begin_attempt() {
                    self.save_state(&run.work_uid, &run.run_id, &state)?;
                    attempts.push((run.clone(), state.clone()));
                }
                run.dead_letter = state.guard.dead_letter().cloned();
            }
        }
        let plan = plan_work_recovery(&facts);
        let mut failure_report = plan.report.clone();
        let mut failed_works = HashSet::new();
        let result = self
            .apply_locked(plan, &[], &snapshot, cancel, session_run, &mut failed_works)
            .await;
        if matches!(result, Err(RecoveryError::Storage(_))) {
            failure_report
                .diagnostics
                .push(RecoveryAudit::RecoveryInputIncomplete);
            self.publish(&failure_report);
        }
        for (run, mut state) in attempts {
            match &result {
                Ok(_) | Err(RecoveryError::Cancelled) => {
                    state.guard.finish_success();
                    self.save_state(&run.work_uid, &run.run_id, &state)?;
                }
                Err(_) if !failed_works.is_empty() && !failed_works.contains(&run.work_uid) => {
                    state.guard.finish_success();
                    self.save_state(&run.work_uid, &run.run_id, &state)?;
                }
                Err(_) => self.finish_failure(&run, &mut state, facts.now_ms)?,
            }
        }
        result
    }

    pub async fn apply(
        &self,
        plan: WorkRecoveryPlan,
        decisions: &[RecoveryDecision],
        cancel: &CancellationToken,
    ) -> Result<AppliedRecovery, RecoveryError> {
        let _lock = self.enter(cancel).await?;
        let snapshot = self.snapshot(true, cancel).await?;
        let mut failure_report = plan.report.clone();
        let mut failed_works = HashSet::new();
        let result = self
            .apply_locked(plan, decisions, &snapshot, cancel, false, &mut failed_works)
            .await;
        if matches!(result, Err(RecoveryError::Storage(_))) {
            failure_report
                .diagnostics
                .push(RecoveryAudit::RecoveryInputIncomplete);
            self.publish(&failure_report);
        }
        result
    }

    async fn apply_locked(
        &self,
        mut plan: WorkRecoveryPlan,
        decisions: &[RecoveryDecision],
        snapshot: &Snapshot,
        cancel: &CancellationToken,
        session_run: bool,
        failed_works: &mut HashSet<String>,
    ) -> Result<AppliedRecovery, RecoveryError> {
        check_cancel(cancel)?;
        let mut work = self
            .session
            .durable_work_store()
            .map(|_| WorkRecoveryReport::default());
        if !self.owned() || plan.write_epoch.is_none() {
            self.publish(&plan.report);
            return Ok(AppliedRecovery {
                report: plan.report,
                work,
            });
        }
        let write_epoch = plan.write_epoch.expect("owned plan");
        let stale: Vec<String> = snapshot
            .headers
            .iter()
            .filter(|header| {
                action_targets_work(&plan.actions, &header.work_uid)
                    && header.owner_epoch != write_epoch
            })
            .map(|header| header.work_uid.clone())
            .collect();
        if !stale.is_empty() {
            failed_works.extend(stale);
            return Err(RecoveryError::StalePlan);
        }
        if session_run
            && matches!(
                plan.report.trigger,
                protocol::RecoveryTriggerSummary::Startup { process_lost: true }
                    | protocol::RecoveryTriggerSummary::BackgroundSweep
            )
            && let Some(report) = &mut work
        {
            let protected = snapshot
                .headers
                .iter()
                .filter(|header| {
                    action_targets_work(&plan.actions, &header.work_uid)
                        || snapshot.approvals.values().any(|approval| {
                            header.active_run().is_some_and(|run| {
                                run.run_id.0 == approval.record.run_id
                                    && run.work_id.0 == approval.record.work_id
                                    && (matches!(
                                        approval.status,
                                        broker::ApprovalStatus::Denied
                                            | broker::ApprovalStatus::Expired
                                    ) || snapshot
                                        .work_call(
                                            run.work_id,
                                            &run.run_id.0,
                                            &approval.record.tool_call_id,
                                        )
                                        .is_none_or(|call| call.outcome.is_none()))
                            })
                        })
                })
                .map(|header| header.work_id)
                .collect();
            self.session
                .reconcile_legacy_work(
                    &snapshot.headers,
                    &snapshot.live,
                    &protected,
                    report,
                    cancel,
                )
                .await?;
        }
        for action in &plan.actions {
            check_cancel(cancel)?;
            if action_work(action)
                .and_then(|uid| snapshot.work(uid))
                .is_some_and(|header| snapshot.live.contains(&header.work_id))
            {
                continue;
            }
            if let Err(err) = self.apply_action(action, snapshot, &mut work, cancel).await {
                if !matches!(err, RecoveryError::Cancelled)
                    && let Some(uid) = action_work(action)
                {
                    failed_works.insert(uid.to_owned());
                }
                return Err(err);
            }
        }

        if session_run {
            for view in snapshot.approvals.values() {
                let reason = match view.status {
                    broker::ApprovalStatus::Denied => "approval_denied",
                    broker::ApprovalStatus::Expired => "approval_expired",
                    _ => continue,
                };
                let record = &view.record;
                let Some(header) = snapshot.headers.iter().find(|header| {
                    header.work_id.0 == record.work_id
                        && header
                            .active_run_id
                            .as_ref()
                            .is_some_and(|run| run.0 == record.run_id)
                }) else {
                    continue;
                };
                if snapshot.live.contains(&header.work_id)
                    || header.state == WorkLifecycle::NeedsManualReconciliation
                    || matches!(&plan.report.trigger, protocol::RecoveryTriggerSummary::UserResume)
                        && !plan.actions.iter().any(|action| matches!(action, RecoveryAction::RebuildContext { work_uid, .. } if *work_uid == header.work_uid))
                {
                    continue;
                }
                check_cancel(cancel)?;
                let Some(store) = self.session.durable_work_store() else {
                    continue;
                };
                let current = match store
                    .load_work(&self.session.session_id(), header.work_id)
                    .await
                    .map_err(storage)
                {
                    Ok(Some(current)) => current,
                    Ok(None) => continue,
                    Err(err) => {
                        failed_works.insert(header.work_uid.clone());
                        return Err(err);
                    }
                };
                if current.revision != header.revision {
                    continue;
                }
                let run = header.active_run().expect("active run");
                if let Err(err) = self.finish_approval(header, run, reason).await {
                    failed_works.insert(header.work_uid.clone());
                    return Err(err);
                }
                if let Some(report) = &mut work {
                    push_unique(&mut report.terminalized, header.work_id);
                }
            }
        }
        if session_run
            && matches!(
                plan.report.trigger,
                protocol::RecoveryTriggerSummary::Startup { process_lost: true }
                    | protocol::RecoveryTriggerSummary::BackgroundSweep
            )
            && let Some(store) = self.session.durable_work_store()
        {
            // Work terminals are authoritative after all planned reconciliation writes.
            check_cancel(cancel)?;
            self.session
                .reconcile_background_work(&store, &self.session.session_id())
                .await;
        }
        for decision in decisions {
            check_cancel(cancel)?;
            self.decide_locked(decision, cancel).await?;
        }
        if session_run {
            self.record_interrupted_turn(&snapshot.branch)?;
            self.rebuild_session_context(&snapshot.branch);
        }
        plan.report.dead_letters.dedup();
        self.publish(&plan.report);
        Ok(AppliedRecovery {
            report: plan.report,
            work,
        })
    }

    async fn apply_action(
        &self,
        action: &RecoveryAction,
        snapshot: &Snapshot,
        work: &mut Option<WorkRecoveryReport>,
        cancel: &CancellationToken,
    ) -> Result<(), RecoveryError> {
        match action {
            RecoveryAction::HoldPendingApproval { approval_id } => {
                if let Some(view) = snapshot.approvals.get(approval_id)
                    && let Some(work) = work.as_mut()
                {
                    push_unique(&mut work.awaiting_approval, WorkId(view.record.work_id));
                }
            }
            RecoveryAction::FinalizeRun {
                binding,
                expected_revision,
                terminal,
                evidence,
            } => {
                self.finalize_run(snapshot, binding, *expected_revision, *terminal, evidence)
                    .await?;
                if let Some(header) = snapshot.work(&binding.work_uid)
                    && let Some(work) = work.as_mut()
                {
                    push_unique(&mut work.terminalized, header.work_id);
                }
            }
            RecoveryAction::NeedsManualReconciliation {
                binding,
                expected_revision,
                ..
            } => {
                if let Some(header) = snapshot.work(&binding.work_uid) {
                    let store = self
                        .session
                        .durable_work_store()
                        .ok_or(RecoveryError::Lease)?;
                    let current = store
                        .load_work(&self.session.session_id(), header.work_id)
                        .await
                        .map_err(storage)?;
                    if current.as_ref().is_none_or(|current| {
                        current.state != WorkLifecycle::NeedsManualReconciliation
                    }) {
                        store
                            .freeze_recovery(
                                &self.session.session_id(),
                                binding,
                                *expected_revision,
                            )
                            .await
                            .map_err(storage)?;
                        self.session.core.invalidate_work_scope();
                    }
                    if let Some(work) = work.as_mut() {
                        push_unique(&mut work.needs_reconciliation, header.work_id);
                    }
                }
            }
            RecoveryAction::ExpireApproval { approval_id, key } => {
                if self.expire(approval_id, key, snapshot).await?
                    && let Some(view) = snapshot.approvals.get(approval_id)
                    && let Some(report) = work.as_mut()
                {
                    push_unique(&mut report.terminalized, WorkId(view.record.work_id));
                }
            }
            RecoveryAction::ResumeApprovedExecution {
                approval_id,
                key,
                guard,
            } => {
                self.resume_approved(approval_id, key, guard, snapshot, cancel)
                    .await?;
            }
            RecoveryAction::MarkOutcomeUnknown { key, reason } => {
                self.mark_unknown(key, *reason, snapshot)?;
            }
            RecoveryAction::SynthesizeToolResult {
                key,
                outcome,
                effect,
                reason,
                ..
            } => {
                self.synthesize(key, *outcome, *effect, *reason, snapshot)?;
            }
            RecoveryAction::RestoreRecordedToolResult { key, result } => {
                self.restore_result(key, result, snapshot)?;
            }
            RecoveryAction::ArchiveLateResult { archive } => {
                self.archive(archive)?;
            }
            RecoveryAction::Propose { proposal } => {
                self.propose(proposal.clone())?;
                if matches!(
                    proposal.reason,
                    protocol::ProposalReason::ApprovalBindingMismatch
                ) && let Some(header) = snapshot.work(&proposal.binding.work_uid)
                    && let Some(report) = work.as_mut()
                {
                    push_unique(&mut report.awaiting_approval, header.work_id);
                }
            }
            RecoveryAction::MarkBackgroundNeverStarted { task_id } => {
                if let Some(manager) = self.session.background_task_manager()
                    && snapshot.background.iter().any(|task| {
                        task.task_id == *task_id && task.state == protocol::BackgroundState::Queued
                    })
                {
                    manager
                        .finish_task(task_id, Self::background_never_started())
                        .await
                        .map_err(storage)?;
                }
            }
            RecoveryAction::Audit {
                diagnostic: RecoveryAudit::TranscriptResultMissing,
                evidence,
            } => {
                self.record_unreplayable(&serde_json::json!({"reason": "transcript_result_missing", "evidence": evidence}))?;
            }
            RecoveryAction::ResumeForward { binding, .. } => {
                if let Some(header) = snapshot.work(&binding.work_uid)
                    && let Some(work) = work.as_mut()
                {
                    push_unique(&mut work.resumable, header.work_id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn background_never_started() -> crate::background::TaskOutcome {
        AgentSession::background_attempt_never_started()
    }

    fn publish(&self, report: &RecoveryReport) {
        *lock(&self.session.core.recovery_report) = Some(report.clone());
        if !report.diagnostics.is_empty()
            || !report.proposals.is_empty()
            || !report.dead_letters.is_empty()
        {
            let mut pending = lock(&self.session.core.pending_recovery_attachment);
            if pending.is_none()
                && crate::work_context::active_work_from_entries(&self.session.core.branch())
                    .is_none()
            {
                *pending = Some(PendingRecoveryAttachment {
                    text: report.to_json_string(),
                    work_id: None,
                    work_uid: None,
                });
            }
        }
    }

    fn record_interrupted_turn(&self, before: &[SessionEntry]) -> Result<(), RecoveryError> {
        if let Some(turn) = protected_transcript_plan(before)
            .classification
            .interrupted_turn
            && !turn.dangling_calls.is_empty()
            && turn
                .dangling_calls
                .iter()
                .all(|call| has_result(&self.session.core.branch(), &call.call_id))
        {
            self.append(protocol::INTERRUPTED_TURN_CUSTOM_TYPE, &serde_json::json!({
                    "assistantEntryId": turn.assistant_entry_id,
                    "synthesized": turn.dangling_calls.len(),
                    "callIds": turn.dangling_calls.iter().map(|call| &call.call_id).collect::<Vec<_>>(),
                }))?;
        }
        Ok(())
    }

    fn rebuild_session_context(&self, before: &[SessionEntry]) {
        let plan = protected_transcript_plan(before);
        let pending = match plan.continuation() {
            Some(RecoveryContinuation::SyntheticToolResults { messages })
                if messages.is_empty() =>
            {
                None
            }
            other => other,
        };
        let needs_refresh = plan.classification.class != RecoveryClass::Clean;
        let mut initial = lock(&self.session.core.initial_recovery);
        if initial.is_none() {
            *lock(&self.session.core.pending_recovery) = pending;
            *initial = Some(plan);
        }
        drop(initial);
        if needs_refresh && !self.session.core.agent.is_streaming() {
            self.session.core.refresh_finalized_context_with_recovery();
        }
    }

    fn append<T: Serialize + ?Sized>(&self, kind: &str, data: &T) -> Result<String, RecoveryError> {
        if !self.owned() {
            return Err(RecoveryError::Lease);
        }
        let data = serde_json::to_value(data).map_err(storage)?;
        self.session.core.with_session_mut(|manager| {
            let transaction = CommitTransaction::begin(manager);
            match manager.append_custom_entry(kind, Some(data)) {
                Ok(id) => Ok(id),
                Err(error) => {
                    transaction.rollback(manager);
                    Err(storage(error))
                }
            }
        })
    }

    fn journal<T: serde::de::DeserializeOwned>(&self, kind: &str) -> Vec<T> {
        self.journal_entries(&[kind])
    }

    fn journal_entries<T: serde::de::DeserializeOwned>(&self, kinds: &[&str]) -> Vec<T> {
        self.session.core.with_session(|manager| {
            manager
                .get_entries()
                .iter()
                .filter_map(|entry| {
                    let SessionEntry::Custom(custom) = entry else {
                        return None;
                    };
                    kinds.contains(&custom.custom_type.as_str()).then_some(())?;
                    serde_json::from_value(custom.data.clone()?).ok()
                })
                .collect()
        })
    }

    fn state(&self, uid: &str, run_id: &str) -> RecoveryState {
        self.journal_entries::<StateEntry>(&[
            RECOVERY_STATE,
            RECOVERY_DEAD_LETTER,
            RECOVERY_DECISION,
        ])
        .into_iter()
        .rev()
        .find(|entry| entry.work_uid == uid && entry.run_id == run_id)
        .map(|entry| entry.state)
        .unwrap_or_default()
    }

    fn save_state(
        &self,
        uid: &str,
        run_id: &str,
        state: &RecoveryState,
    ) -> Result<(), RecoveryError> {
        self.append(
            RECOVERY_STATE,
            &StateEntry {
                work_uid: uid.to_owned(),
                run_id: run_id.to_owned(),
                state: state.clone(),
            },
        )?;
        Ok(())
    }

    fn finish_failure(
        &self,
        run: &RunFact,
        state: &mut RecoveryState,
        now: u64,
    ) -> Result<(), RecoveryError> {
        let signature = CrashSignature {
            phase: RecoveryPhase::DanglingRepair,
            work_uid: run.work_uid.clone(),
            run_id: run.run_id.clone(),
            last_persisted_event_id: None,
            error_class: protocol::ErrorClass::Unknown,
        };
        let letter = state
            .guard
            .finish_failure(&signature, now, run.evidence.clone())
            .cloned();
        if let Some(letter) = letter {
            self.append(RECOVERY_DEAD_LETTER, &serde_json::json!({
                "work_uid": run.work_uid, "run_id": run.run_id, "state": state, "deadLetter": letter,
            }))?;
        } else {
            self.save_state(&run.work_uid, &run.run_id, state)?;
        }
        Ok(())
    }

    pub async fn clear_dead_letter(
        &self,
        uid: &str,
        decider: Decider,
    ) -> Result<bool, RecoveryError> {
        if decider != Decider::User {
            return Err(RecoveryError::Unauthorized);
        }
        let cancel = CancellationToken::new();
        let _lock = self.enter(&cancel).await?;
        if !self.owned() {
            return Err(RecoveryError::Lease);
        }
        let Some(header) = self.snapshot(false, &cancel).await?.work(uid).cloned() else {
            return Ok(false);
        };
        let Some(run) = header.tip_run() else {
            return Ok(false);
        };
        let mut state = self.state(uid, &run.run_id.0);
        if !state
            .guard
            .decide(DeadLetterDecision::ClearDeadLetter, decider)
        {
            return Ok(false);
        }
        // The decision and reset are one durable fact.
        self.append(
            RECOVERY_DECISION,
            &serde_json::json!({
                "work_uid": uid, "run_id": run.run_id.0, "state": state,
                "decision": "clear_dead_letter", "decided_by": decider,
            }),
        )?;
        Ok(true)
    }

    pub async fn set_retry_gate(
        &self,
        uid: &str,
        run_id: &str,
        gate: protocol::RetryGate,
    ) -> Result<(), RecoveryError> {
        let cancel = CancellationToken::new();
        let _lock = self.enter(&cancel).await?;
        let mut state = self.state(uid, run_id);
        state.retry_gate = gate;
        self.save_state(uid, run_id, &state)
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn request_retry(
        &self,
        uid: &str,
        run_id: &str,
        scope: protocol::RetryScope,
        attribution: &protocol::FailureAttribution,
        signal: Option<&protocol::ExternalSignal>,
        action: &protocol::ActionFingerprint,
        cancel: &CancellationToken,
    ) -> Result<(), RecoveryError> {
        let _lock = self.enter(cancel).await?;
        let mut state = self.state(uid, run_id);
        state
            .retry_gate
            .request(scope, attribution, signal, action)
            .map_err(RecoveryError::RetryBlocked)?;
        self.save_state(uid, run_id, &state)
    }

    /// Record one provider-layer network attempt for reconnect reconciliation.
    pub async fn record_provider_network_attempt(
        &self,
        uid: &str,
        run_id: &str,
        cancel: &CancellationToken,
    ) -> Result<u8, RecoveryError> {
        let _lock = self.enter(cancel).await?;
        let mut state = self.state(uid, run_id);
        state.provider_network_attempts = state.provider_network_attempts.saturating_add(1);
        self.save_state(uid, run_id, &state)?;
        Ok(state.provider_network_attempts)
    }

    pub fn recovery_state(&self, uid: &str, run_id: &str) -> RecoveryState {
        self.state(uid, run_id)
    }

    pub fn proposals(&self) -> Vec<RecoveryProposal> {
        let mut proposals = self.journal::<RecoveryProposal>(RECOVERY_PROPOSAL);
        let mut states = HashMap::new();
        for entry in self.journal::<DecisionEntry>(RECOVERY_DECISION) {
            states
                .entry(entry.decision.proposal_id)
                .or_insert(entry.state);
        }
        for proposal in &mut proposals {
            if let Some(state) = states.get(&proposal.proposal_id) {
                proposal.state = *state;
            }
        }
        proposals
    }

    pub fn propose(&self, proposal: RecoveryProposal) -> Result<(), RecoveryError> {
        if proposal.state != ProposalState::Pending {
            return Err(RecoveryError::StalePlan);
        }
        if !self
            .proposals()
            .iter()
            .any(|existing| existing.proposal_id == proposal.proposal_id)
        {
            self.append(RECOVERY_PROPOSAL, &proposal)?;
        }
        Ok(())
    }

    pub async fn decide(&self, decision: RecoveryDecision) -> Result<ProposalState, RecoveryError> {
        let cancel = CancellationToken::new();
        let _lock = self.enter(&cancel).await?;
        self.decide_locked(&decision, &cancel).await
    }

    async fn decide_locked(
        &self,
        decision: &RecoveryDecision,
        cancel: &CancellationToken,
    ) -> Result<ProposalState, RecoveryError> {
        if decision.decided_by == Decider::System {
            return Err(RecoveryError::Unauthorized);
        }
        let mut proposal = self
            .proposals()
            .into_iter()
            .find(|proposal| proposal.proposal_id == decision.proposal_id)
            .ok_or(RecoveryError::UnknownProposal)?;
        if proposal.state != ProposalState::Pending {
            return Ok(proposal.state);
        }
        let snapshot = self.snapshot(false, cancel).await?;
        check_cancel(cancel)?;
        let current = snapshot
            .work(&proposal.binding.work_uid)
            .and_then(|header| Some(run_binding(header, header.tip_run()?)))
            .unwrap_or_else(|| ProposalBinding {
                run_seq: 0,
                ..proposal.binding.clone()
            });
        if let Some(state) = proposal.decide(&current, decision, broker::now_ms()) {
            self.append(
                RECOVERY_DECISION,
                &DecisionEntry {
                    decision: decision.clone(),
                    state,
                },
            )?;
        }
        Ok(proposal.state)
    }

    pub async fn on_late_result(
        &self,
        receipt: TerminalReceipt,
    ) -> Result<Option<LateResultArchived>, RecoveryError> {
        let cancel = CancellationToken::new();
        let _lock = self.enter(&cancel).await?;
        let mut snapshot = self.snapshot(false, &cancel).await?;
        // The archival projection also compares receipts against a live tip. This
        // entry point applies only archive and review actions from the plan.
        snapshot.live.clear();
        let mut facts = self
            .facts(RecoveryTrigger::BackgroundSweep, &snapshot)
            .await?;
        facts.background.push(BackgroundFact::RunResult(receipt));
        let plan = plan_work_recovery(&facts);
        let mut archived = None;
        for action in plan.actions {
            match action {
                RecoveryAction::ArchiveLateResult { archive } => {
                    self.archive(&archive)?;
                    archived = Some(archive);
                }
                RecoveryAction::Propose { proposal }
                    if proposal.action == protocol::RecoveryProposalAction::ReviewLateResult =>
                {
                    self.propose(proposal)?;
                }
                _ => {}
            }
        }
        Ok(archived)
    }

    pub fn late_results(&self, work_uid: &str) -> Vec<LateResultArchived> {
        self.journal::<LateResultArchived>(RECOVERY_LATE_RESULT)
            .into_iter()
            .filter(|archive| archive.receipt.work_uid == work_uid)
            .collect()
    }

    fn archive(&self, archive: &LateResultArchived) -> Result<(), RecoveryError> {
        let receipt = &archive.receipt;
        if !self
            .journal::<LateResultArchived>(RECOVERY_LATE_RESULT)
            .iter()
            .any(|existing| {
                let existing = &existing.receipt;
                existing.work_uid == receipt.work_uid
                    && existing.run_id == receipt.run_id
                    && existing.run_seq == receipt.run_seq
                    && existing.terminal.terminal_seq == receipt.terminal.terminal_seq
                    && existing.owner_epoch == receipt.owner_epoch
            })
        {
            self.append(RECOVERY_LATE_RESULT, archive)?;
        }
        Ok(())
    }

    fn record_unreplayable(&self, payload: &JsonValue) -> Result<(), RecoveryError> {
        if !self
            .journal::<JsonValue>(RECOVERY_UNREPLAYABLE)
            .contains(payload)
        {
            self.append(RECOVERY_UNREPLAYABLE, payload)?;
        }
        Ok(())
    }

    async fn finalize_run(
        &self,
        snapshot: &Snapshot,
        binding: &ProposalBinding,
        revision: u64,
        terminal: TerminalKind,
        _evidence: &EvidenceLocator,
    ) -> Result<(), RecoveryError> {
        let header = snapshot
            .work(&binding.work_uid)
            .ok_or(RecoveryError::StalePlan)?;
        let run = header
            .runs
            .get(&binding.run_id)
            .ok_or(RecoveryError::StalePlan)?;
        if run.is_terminal() {
            return Ok(());
        }
        let store = self
            .session
            .durable_work_store()
            .ok_or(RecoveryError::Lease)?;
        if let Some((result, locator)) = snapshot.completions.get(&binding.run_id)
            && locator == _evidence
            && terminal_kind(&result.terminal) == terminal
        {
            store
                .finish_recovery(
                    &self.session.session_id(),
                    binding,
                    revision,
                    result.clone(),
                )
                .await
                .map_err(storage)?;
            self.session.core.invalidate_work_scope();
            return Ok(());
        }
        let mut result = WorkResult::interrupted(
            &run.request,
            "work interrupted during recovery",
            run.session_file().map(str::to_owned),
            run.created_at_ms,
            broker::now_ms(),
        );
        result.terminal = match terminal {
            TerminalKind::Succeeded => WorkTerminal::Success { output: None },
            TerminalKind::Cancelled => WorkTerminal::Cancelled {
                reason: Some("recovered cancellation".into()),
            },
            TerminalKind::NeedsManualReconciliation => return Err(RecoveryError::StalePlan),
            TerminalKind::Failed => failure_terminal("recovered_failure"),
            TerminalKind::InterruptedNetwork => failure_terminal("interrupted_network"),
            TerminalKind::Interrupted => result.terminal,
        };
        store
            .finish_recovery(&self.session.session_id(), binding, revision, result)
            .await
            .map_err(storage)?;
        self.session.core.invalidate_work_scope();
        Ok(())
    }

    fn approval_expired(&self, id: &str) -> bool {
        self.journal::<String>(RECOVERY_EXPIRY)
            .iter()
            .any(|entry| entry == id)
    }

    async fn expire(
        &self,
        id: &str,
        key: &ExecutionKey,
        snapshot: &Snapshot,
    ) -> Result<bool, RecoveryError> {
        let Some(view) = snapshot.approvals.get(id) else {
            return Ok(false);
        };
        if broker::now_ms() < view.record.expires_at_ms {
            return Ok(false);
        }
        let Some(header) = snapshot.work(&key.work_uid) else {
            return Ok(false);
        };
        if snapshot.live.contains(&header.work_id)
            || has_execution(&self.session.core.branch(), id, "dispatch")
        {
            return Ok(false);
        }
        if view.decision.is_none() {
            self.session
                .core
                .record_approval_expired_decision(id)
                .map_err(storage)?;
        } else if !self.approval_expired(id) {
            self.append(RECOVERY_EXPIRY, id)?;
        }
        if let Some(run) = header.active_run().filter(|run| run.run_id.0 == key.run_id) {
            self.finish_approval(header, run, "approval_expired")
                .await?;
        }
        Ok(true)
    }

    async fn finish_approval(
        &self,
        header: &WorkHeader,
        run: &WorkRecord,
        reason: &str,
    ) -> Result<(), RecoveryError> {
        let mut result = WorkResult::interrupted(
            &run.request,
            "approval closed during recovery",
            run.session_file().map(str::to_owned),
            run.created_at_ms,
            broker::now_ms(),
        );
        result.terminal = failure_terminal(reason);
        let store = self
            .session
            .durable_work_store()
            .ok_or(RecoveryError::Lease)?;
        store
            .finish_recovery(
                &self.session.session_id(),
                &run_binding(header, run),
                header.revision,
                result,
            )
            .await
            .map_err(storage)?;
        self.session.core.invalidate_work_scope();
        Ok(())
    }

    fn mark_unknown(
        &self,
        key: &ExecutionKey,
        reason: UnknownReason,
        snapshot: &Snapshot,
    ) -> Result<(), RecoveryError> {
        let view = snapshot.approval(key);
        let id = view.map_or_else(
            || key.tool_call_id.as_str(),
            |view| view.record.approval_id.as_str(),
        );
        if !has_execution(&self.session.core.branch(), id, "outcome_unknown") {
            let effect = view.map_or(EffectClass::Unknown, |view| {
                EffectRegistry::default().classify_builtin(&view.record.tool)
            });
            self.execution(id, "outcome_unknown", serde_json::json!({
                "toolCallId": key.tool_call_id, "outcomeUnknown": true, "effectClass": effect, "reason": reason,
            }))?;
        }
        Ok(())
    }

    fn execution(&self, id: &str, phase: &str, data: JsonValue) -> Result<String, RecoveryError> {
        self.append(
            broker::APPROVAL_EXECUTION_CUSTOM_TYPE,
            &serde_json::json!({
                "approvalId": id, "phase": phase, "atMs": broker::now_ms(), "data": data,
            }),
        )
    }

    async fn resume_approved(
        &self,
        id: &str,
        key: &ExecutionKey,
        guard: &protocol::ApprovedExecutionGuard,
        snapshot: &Snapshot,
        cancel: &CancellationToken,
    ) -> Result<(), RecoveryError> {
        check_cancel(cancel)?;
        if has_execution(&self.session.core.branch(), id, "dispatch") {
            return Ok(());
        }
        let Some(header) = snapshot.work(&key.work_uid) else {
            return Err(RecoveryError::StalePlan);
        };
        if snapshot.live.contains(&header.work_id) {
            return Err(RecoveryError::StalePlan);
        }
        let store = self
            .session
            .durable_work_store()
            .ok_or(RecoveryError::Lease)?;
        let current = store
            .load_work(&self.session.session_id(), header.work_id)
            .await
            .map_err(storage)?
            .ok_or(RecoveryError::StalePlan)?;
        let run = current.active_run().ok_or(RecoveryError::StalePlan)?;
        if current.revision != guard.expected_revision
            || current.state == WorkLifecycle::NeedsManualReconciliation
            || run_binding(&current, run) != guard.run
        {
            return Err(RecoveryError::StalePlan);
        }
        if broker::now_ms() >= guard.expires_at_ms {
            self.expire(id, key, snapshot).await?;
            return Ok(());
        }
        let observed = snapshot.call(key).ok_or(RecoveryError::StalePlan)?;
        if observed.work.as_ref() != Some(&(run.work_id, run.run_id.0.clone()))
            || observed.outcome.is_some()
            || run.session_file().is_none()
        {
            return Err(RecoveryError::StalePlan);
        }
        let _live = crate::subagent::work_store::WorkLiveGuard::register(
            &self.session.session_id(),
            run.work_id,
            &run.run_id,
        );
        let mut child_writer = SessionManager::open(
            run.session_file().expect("checked session file"),
            None,
            None,
        )
        .map_err(storage)?;
        child_writer
            .acquire_existing_writer_lease()
            .map_err(storage)?;
        if has_result(&child_writer.get_branch(None), &key.tool_call_id) {
            return Err(RecoveryError::StalePlan);
        }
        let runtime = self.approved_runtime(run)?;
        let current_binding = runtime
            .recovery_approval_binding(&observed.call)
            .map_err(|_| RecoveryError::StalePlan)?;
        let live_approval = broker::fold_approvals(&self.session.core.branch(), broker::now_ms())
            .into_iter()
            .find(|view| view.record.approval_id == id)
            .ok_or(RecoveryError::StalePlan)?;
        if current_binding != guard.binding
            || current_binding.args_digest != key.args_digest
            || live_approval.record.run_id != key.run_id
            || live_approval.record.tool_call_id != key.tool_call_id
            || live_approval.record.expires_at_ms != guard.expires_at_ms
            || self.approval_expired(id)
            || live_approval.status != broker::ApprovalStatus::ApprovedPendingExecution
        {
            return Err(RecoveryError::StalePlan);
        }
        check_cancel(cancel)?;
        let effect = EffectRegistry::default().classify_builtin(&observed.call.name);
        self.execution(
            id,
            "dispatch",
            serde_json::json!({
                "tool": observed.call.name, "toolCallId": key.tool_call_id, "effectClass": effect,
            }),
        )?;
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            result = runtime.execute_recovered_approval(&observed.call, cancel) => Some(result),
        };
        let Some(result) = result.filter(|_| !cancel.is_cancelled()) else {
            self.mark_unknown(key, UnknownReason::UnrecordedResult, snapshot)?;
            store
                .freeze_recovery(
                    &self.session.session_id(),
                    &guard.run,
                    guard.expected_revision,
                )
                .await
                .map_err(storage)?;
            self.session.core.invalidate_work_scope();
            return Err(RecoveryError::Cancelled);
        };
        let message = recovered_tool_message(&observed.call, result);
        let mut recorded = serde_json::json!({
            "ok": matches!(&message, AgentMessage::Standard(Message::ToolResult(result)) if !result.is_error),
        });
        let output = serde_json::to_value(&message).map_err(storage)?;
        if kiana_json::js_object::stringify(&output).len() <= 64 * 1024 {
            recorded["output"] = output;
        }
        if let Err(error) = self.execution(id, "result", recorded) {
            let _ = self.mark_unknown(key, UnknownReason::ResultWriteFailed, snapshot);
            store
                .freeze_recovery(
                    &self.session.session_id(),
                    &guard.run,
                    guard.expected_revision,
                )
                .await
                .map_err(storage)?;
            self.session.core.invalidate_work_scope();
            return Err(error);
        }
        child_writer.append_message(message).map_err(storage)?;
        runtime.retain_isolation().map_err(storage)?;
        Ok(())
    }

    fn append_result(
        &self,
        call: &ObservedCall,
        snapshot: &Snapshot,
        message: AgentMessage,
    ) -> Result<(), RecoveryError> {
        if let Some((work_id, run_id)) = &call.work {
            let path = snapshot
                .headers
                .iter()
                .find(|header| header.work_id == *work_id)
                .and_then(|header| header.runs.get(run_id))
                .and_then(WorkRecord::session_file)
                .ok_or(RecoveryError::StalePlan)?;
            let mut manager = SessionManager::open(path, None, None).map_err(storage)?;
            manager.acquire_existing_writer_lease().map_err(storage)?;
            if !has_result(&manager.get_branch(None), &call.call.id) {
                manager.append_message(message).map_err(storage)?;
            }
        } else {
            self.session.core.with_session_mut(|manager| {
                if !has_result(&manager.get_branch(None), &call.call.id) {
                    let transaction = CommitTransaction::begin(manager);
                    if let Err(error) = manager.append_message(message) {
                        transaction.rollback(manager);
                        return Err(storage(error));
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn restore_result(
        &self,
        key: &ExecutionKey,
        result: &ExecutionResult,
        snapshot: &Snapshot,
    ) -> Result<(), RecoveryError> {
        if let Some(reference) = &result.result_ref
            && let Some(output) = self.session.core.with_session(|manager| {
                let SessionEntry::Custom(entry) = manager.get_entry(reference)? else {
                    return None;
                };
                (entry.custom_type == broker::APPROVAL_EXECUTION_CUSTOM_TYPE).then_some(())?;
                let data = entry.data.as_ref()?;
                let approval = snapshot.approval(key)?;
                if data.get("approvalId")?.as_str()? != approval.record.approval_id
                    || data.get("phase")?.as_str()? != "result"
                {
                    return None;
                }
                data.get("data")?.get("output").cloned()
            })
            && let Ok(message) = serde_json::from_value::<AgentMessage>(output)
            && matches!(&message, AgentMessage::Standard(Message::ToolResult(result)) if result.tool_call_id == key.tool_call_id)
            && let Some(call) = snapshot.call(key)
        {
            return self.append_result(call, snapshot, message);
        }
        self.record_unreplayable(&serde_json::json!({
            "reason": "result_reference_unavailable",
            "evidence": EvidenceLocator::new(EvidenceSource::Execution, &key.tool_call_id),
        }))
    }

    fn synthesize(
        &self,
        key: &ExecutionKey,
        outcome: ToolOutcome,
        effect: EffectClass,
        reason: SyntheticResultReason,
        snapshot: &Snapshot,
    ) -> Result<(), RecoveryError> {
        let branch = self.session.core.branch();
        if broker::fold_approvals(&branch, broker::now_ms())
            .iter()
            .any(|view| {
                view.record.tool_call_id == key.tool_call_id
                    && (view.status == broker::ApprovalStatus::Pending
                        || matches!(reason, SyntheticResultReason::Undispatched))
            })
        {
            return Ok(());
        }
        let Some(call) = snapshot.call(key) else {
            return Ok(());
        };
        let mut message = protocol::synthetic_failed_tool_result(
            &protocol::ToolCallRef {
                call_id: call.call.id.clone(),
                tool_name: call.call.name.clone(),
            },
            protocol::DEFAULT_RECOVERY_ERROR_MAX_CHARS,
        );
        if key.work_uid != CHAT_SCOPE
            && let AgentMessage::Standard(Message::ToolResult(result)) = &mut message
        {
            result.is_error = outcome == ToolOutcome::Failed;
            let text = match reason {
                SyntheticResultReason::ApprovalDenied => {
                    "The approval was denied. The tool was not executed."
                }
                SyntheticResultReason::ApprovalExpired => "The approval expired before dispatch.",
                SyntheticResultReason::Undispatched => "The tool was not dispatched.",
                SyntheticResultReason::DispatchedWithoutResult => {
                    "The tool was dispatched. Its outcome is unknown and requires reconciliation."
                }
            };
            result.content = vec![kiana_ai::types::UserContentBlock::Text(TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text: text.to_owned(),
                text_signature: None,
            })];
            result.details = Some(serde_json::json!({
                "kianaRecovery": {"synthesized": true, "reason": reason},
                "outcome": outcome, "outcomeUnknown": outcome == ToolOutcome::OutcomeUnknown, "effectClass": effect,
            }));
        }
        self.append_result(call, snapshot, message)
    }
}

#[derive(Serialize, Deserialize)]
struct StateEntry {
    work_uid: String,
    run_id: String,
    state: RecoveryState,
}

#[derive(Serialize, Deserialize)]
struct DecisionEntry {
    decision: RecoveryDecision,
    state: ProposalState,
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), RecoveryError> {
    if cancel.is_cancelled() {
        Err(RecoveryError::Cancelled)
    } else {
        Ok(())
    }
}

fn storage(error: impl std::fmt::Display) -> RecoveryError {
    RecoveryError::Storage(error.to_string())
}

fn push_unique(values: &mut Vec<WorkId>, value: WorkId) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn failure_terminal(reason: &str) -> WorkTerminal {
    WorkTerminal::Failed {
        error: reason.to_owned(),
        stop_reason: Some(reason.to_owned()),
    }
}

pub(super) fn run_binding(header: &WorkHeader, run: &WorkRecord) -> ProposalBinding {
    ProposalBinding {
        work_uid: header.work_uid.clone(),
        run_id: run.run_id.0.clone(),
        run_seq: run.run_seq,
        terminal_seq: run.is_terminal().then(|| run.terminal_seq()),
        epoch: header.owner_epoch,
        plan_hash: broker::args_digest(&serde_json::json!({
            "planId": run.request.plan_id, "profileHash": run.request.profile_hash,
            "revision": header.revision.to_string(),
        })),
    }
}

fn run_fact(header: &WorkHeader, run: &WorkRecord) -> RunFact {
    let binding = run_binding(header, run);
    let terminal = run.terminal_result().map(|result| RunTerminalFact {
        terminal_seq: run.terminal_seq(),
        kind: terminal_kind(&result.terminal),
    });
    RunFact {
        work_uid: binding.work_uid,
        work_id: header.work_id.0.to_string(),
        run_id: binding.run_id,
        run_seq: binding.run_seq,
        revision: header.revision,
        owner_epoch: binding.epoch,
        terminal,
        plan_hash: binding.plan_hash,
        resume_binding: None,
        provider_network_attempts: 0,
        dead_letter: None,
        evidence: EvidenceLocator::new(EvidenceSource::Ledger, &run.run_id.0),
        created_at_ms: run.created_at_ms,
        finished_at_ms: run.terminal_result().map(|result| result.finished_at_ms),
    }
}

fn terminal_kind(terminal: &WorkTerminal) -> TerminalKind {
    match terminal {
        WorkTerminal::Success { .. } => TerminalKind::Succeeded,
        WorkTerminal::Cancelled { .. } => TerminalKind::Cancelled,
        WorkTerminal::Failed { stop_reason, .. }
            if stop_reason.as_deref() == Some("interrupted") =>
        {
            TerminalKind::Interrupted
        }
        WorkTerminal::Failed { stop_reason, .. }
            if stop_reason.as_deref() == Some("interrupted_network") =>
        {
            TerminalKind::InterruptedNetwork
        }
        _ => TerminalKind::Failed,
    }
}

fn recorded_completion(
    entries: &[SessionEntry],
    run: &WorkRecord,
) -> Option<(WorkResult, EvidenceLocator)> {
    entries.iter().rev().find_map(|entry| {
        let SessionEntry::Custom(custom) = entry else {
            return None;
        };
        (custom.custom_type == RECOVERY_RUN_COMPLETION).then_some(())?;
        let result: WorkResult = serde_json::from_value(custom.data.clone()?).ok()?;
        (result.work_id == run.work_id && result.run_id.as_ref() == Some(&run.run_id)).then(|| {
            (
                result,
                EvidenceLocator::new(EvidenceSource::Transcript, entry.id()),
            )
        })
    })
}

fn action_work(action: &RecoveryAction) -> Option<&str> {
    match action {
        RecoveryAction::MarkOutcomeUnknown { key, .. }
        | RecoveryAction::ExpireApproval { key, .. }
        | RecoveryAction::ResumeApprovedExecution { key, .. }
        | RecoveryAction::RestoreRecordedToolResult { key, .. }
        | RecoveryAction::SynthesizeToolResult { key, .. } => Some(&key.work_uid),
        RecoveryAction::FinalizeRun { binding, .. }
        | RecoveryAction::NeedsManualReconciliation { binding, .. } => Some(&binding.work_uid),
        _ => None,
    }
}

fn action_targets_work(actions: &[RecoveryAction], uid: &str) -> bool {
    actions
        .iter()
        .any(|action| action_work(action) == Some(uid))
}

fn read_child_branch(path: &str) -> Result<Vec<SessionEntry>, SessionManagerError> {
    let entries = kiana_session_core::session_manager::load_entries_from_file(path)?;
    let entries: Vec<_> = entries.iter().filter_map(FileEntry::as_entry).collect();
    let by_id: HashMap<_, _> = entries.iter().map(|entry| (entry.id(), *entry)).collect();
    let mut branch = Vec::new();
    let mut leaf = entries.last().copied();
    while let Some(entry) = leaf {
        if branch.len() == entries.len() {
            break;
        }
        branch.push(entry.clone());
        leaf = entry.parent_id().and_then(|id| by_id.get(id).copied());
    }
    branch.reverse();
    Ok(branch)
}

fn observed_messages(entries: &[SessionEntry]) -> impl Iterator<Item = (&str, &AgentMessage)> {
    entries.iter().filter_map(|entry| {
        let SessionEntry::Message(message) = entry else {
            return None;
        };
        Some((entry.id(), &message.message))
    })
}

fn observe_calls(
    entries: &[SessionEntry],
    work: Option<(WorkId, String)>,
    calls: &mut HashMap<String, Vec<ObservedCall>>,
) {
    let results: HashMap<_, _> = observed_messages(entries)
        .filter_map(|(_, message)| {
            let AgentMessage::Standard(Message::ToolResult(result)) = message else {
                return None;
            };
            Some((result.tool_call_id.as_str(), tool_outcome(result)))
        })
        .collect();
    for (entry_id, message) in observed_messages(entries) {
        if let AgentMessage::Standard(Message::Assistant(assistant)) = message {
            for block in &assistant.content {
                if let AssistantContentBlock::ToolCall(call) = block {
                    calls
                        .entry(call.id.clone())
                        .or_default()
                        .push(ObservedCall {
                            call: call.clone(),
                            entry_id: entry_id.to_owned(),
                            work: work.clone(),
                            outcome: results.get(call.id.as_str()).copied(),
                        });
                }
            }
        }
    }
}

fn has_result(entries: &[SessionEntry], id: &str) -> bool {
    observed_messages(entries).any(|(_, message)| {
        matches!(message, AgentMessage::Standard(Message::ToolResult(result)) if result.tool_call_id == id)
    })
}

fn call_fact(mut key: ExecutionKey, call: &ObservedCall) -> TranscriptCallFact {
    key.args_digest = broker::args_digest(&serde_json::json!(call.call.arguments));
    TranscriptCallFact {
        key,
        effect: EffectRegistry::default().classify_builtin(&call.call.name),
        outcome: call.outcome,
        evidence: EvidenceLocator::new(EvidenceSource::Transcript, &call.entry_id),
    }
}

fn tool_outcome(result: &ToolResultMessage) -> ToolOutcome {
    let details = result.details.as_ref();
    if details
        .and_then(|details| details.get("outcomeUnknown"))
        .and_then(JsonValue::as_bool)
        == Some(true)
    {
        ToolOutcome::OutcomeUnknown
    } else if let Some(outcome) = details
        .and_then(|details| details.get("outcome"))
        .and_then(|outcome| serde_json::from_value(outcome.clone()).ok())
    {
        outcome
    } else if result.is_error {
        ToolOutcome::Failed
    } else {
        ToolOutcome::Succeeded
    }
}

fn execution_phase<'a>(entry: &'a SessionEntry, id: &str) -> Option<(&'a str, &'a JsonValue)> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != broker::APPROVAL_EXECUTION_CUSTOM_TYPE {
        return None;
    }
    let data = custom.data.as_ref()?;
    (data.get("approvalId")?.as_str()? == id).then_some(())?;
    Some((
        data.get("phase")?.as_str()?,
        data.get("data").unwrap_or(&JsonValue::Null),
    ))
}

fn has_execution(entries: &[SessionEntry], id: &str, phase: &str) -> bool {
    entries
        .iter()
        .any(|entry| execution_phase(entry, id).is_some_and(|(observed, _)| observed == phase))
}

fn execution_facts(
    snapshot: &Snapshot,
    key: &ExecutionKey,
    binding: &ApprovalBinding,
    view: &ApprovalView,
) -> Vec<ExecutionFact> {
    let id = &view.record.approval_id;
    snapshot
        .branch
        .iter()
        .filter_map(|entry| {
            let (phase, data) = execution_phase(entry, id)?;
            let phase = match phase {
                "dispatch" => ExecutionPhase::Dispatched {
                    effect: data
                        .get("effectClass")
                        .and_then(|value| serde_json::from_value(value.clone()).ok())
                        .unwrap_or_else(|| {
                            EffectRegistry::default().classify_builtin(&view.record.tool)
                        }),
                    tool: view.record.tool.clone(),
                    resource_scope: binding.resource_scope.clone(),
                },
                "result" => ExecutionPhase::Result {
                    result: ExecutionResult {
                        status: match (
                            data.get("ok").and_then(JsonValue::as_bool),
                            data.get("status").and_then(JsonValue::as_str),
                        ) {
                            (Some(true), _) | (_, Some("succeeded")) => EffectStatus::Succeeded,
                            (Some(false), _) | (_, Some("failed")) => EffectStatus::Failed,
                            _ => EffectStatus::Unknown,
                        },
                        output_digest: None,
                        result_ref: data.get("output").map(|_| entry.id().to_owned()),
                    },
                },
                "outcome_unknown" => ExecutionPhase::OutcomeUnknown {
                    reason: data
                        .get("reason")
                        .and_then(|value| serde_json::from_value(value.clone()).ok())
                        .unwrap_or(UnknownReason::ProcessLostAfterDispatch),
                },
                "dispatch_write_failed" => ExecutionPhase::DispatchWriteFailed,
                _ => return None,
            };
            Some(ExecutionFact {
                key: key.clone(),
                approval_id: Some(id.clone()),
                phase,
                evidence: EvidenceLocator::new(EvidenceSource::Execution, entry.id()),
            })
        })
        .collect()
}

fn recovered_tool_message(
    call: &ToolCall,
    result: Result<AgentToolResult<JsonValue>, crate::subagent::SubagentError>,
) -> AgentMessage {
    use kiana_ai::types::{TextKind, ToolResultMessage, ToolResultRole, UserContentBlock};
    let (content, is_error) = match result {
        Ok(result) => (result.content, result.is_error.unwrap_or(false)),
        Err(error) => (
            vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: error.to_string(),
                text_signature: None,
            })],
            true,
        ),
    };
    AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: call.id.clone(),
        tool_name: call.name.clone(),
        content,
        is_error,
        details: None,
        usage: None,
        nested_calls: None,
        timestamp: now_ms(),
        duration_ms: None,
    }))
}

pub(super) fn protected_transcript_plan(branch: &[SessionEntry]) -> RecoveryPlan {
    use protocol::{CanonicalRepair, RequestViewRepair};
    let owned: HashSet<_> = branch
        .iter()
        .filter_map(broker::parse_request)
        .map(|record| record.tool_call_id)
        .collect();
    let mut plan = protocol::plan_recovery(branch);
    plan.request_view_repairs.retain(|repair| {
        !matches!(repair, RequestViewRepair::InsertSyntheticToolResult { tool_call_id, .. } if owned.contains(tool_call_id))
    });
    plan.canonical_repairs.retain_mut(|repair| match repair {
        CanonicalRepair::AppendSyntheticToolResult { tool_call_id, .. } => {
            !owned.contains(tool_call_id)
        }
        CanonicalRepair::AppendInterruptedTurnMarker { call_ids, .. } => {
            call_ids.retain(|id| !owned.contains(id));
            !call_ids.is_empty()
        }
    });
    if let Some(turn) = &mut plan.classification.interrupted_turn {
        turn.dangling_calls
            .retain(|call| !owned.contains(&call.call_id));
    }
    plan
}
