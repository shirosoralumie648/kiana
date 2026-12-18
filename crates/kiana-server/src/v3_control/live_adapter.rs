//! Adapts the active agent session and Work projections to the v3 control interfaces.

mod approval;
mod checks;
mod handoff;
use handoff::session_handoff_packet;
mod inbox;
mod read_partitions;
mod settings;
mod work_commands;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_ai::types::{AssistantContentBlock, Message, UserContent, UserContentBlock};
use kiana_session::{
    agent_session::{AgentSession, AgentSessionUnsubscribe},
    approval_broker::{ApprovalStatus, fold_approvals},
    subagent::{
        WorkVerdict,
        work::{WorkEvidence, WorkResult, WorkTerminal},
        work_store::{WorkHeader as StoredHeader, WorkLifecycle as StoredLifecycle},
    },
    work_d0::{
        CommitError, WorkUid,
        intent::GoalContract as DomainGoal,
        ledger::{DurableWorkLedgerV3, WorkLedgerV3, WorkLifecycleV3},
        routing_types::{ContextStrategy, RoutingDecision, Topology},
        verification::{VerificationOutcome, VerificationRecord},
    },
    work_ops::work_evidence_id as evidence_id,
};
use kiana_session_core::{
    recovery::RecoveryTrigger,
    session_manager::SessionEntry,
    work_protocol::{
        SCHEMA_VERSION, WireState,
        commands::{
            AcceptanceKey, ConversationScope, SessionCompact, SessionHandoff, SessionHandoffResult,
            SessionPrompt, WorkCommandRequest,
        },
        envelope::Request,
        errors::{ErrorCode, ProtocolError},
        foreground::{
            AcceptanceView, AttentionSummary, BudgetSummary, DeadlockDetected, DynamicRouting,
            FailureEvent, FocusResolution, ForegroundSnapshot, GateOutcome, LocalRepair,
            RoutingStrategy, RunState, RunTerminal, SpecTestConflict, TerminalOutcome, Verdict,
            WorkForegroundView, WorkLifecycle,
        },
        partitions::{
            AcceptanceDecider, AcceptanceSnapshot, BudgetNode, BudgetSnapshot, BudgetThreshold,
            CompileReport, CompileStrategy, DecisionRecord, DetailKind, DetailReadParams,
            EvidenceHandle, EvidencePreview, EvidencePreviewParams, EvidenceStatus,
            EvidenceVerdict, FactState, FactVersion, GoalContract, HandoffPacket, InboxItem,
            InboxKind, MustNotChange, MustNotChangeKind, PreviewRequest, PreviewResponse,
            ReceiptsListParams, ReturnView, ReturnWorkRef, SessionHeader, SessionMessage,
            SubPmTree, WorkHeader,
        },
        sanitize::{message_key, sanitize_text},
    },
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use approval::{approval_cas, approval_summary};

use super::{
    dispatcher::{digest, params, value},
    fanout::Fanout,
    traits::{
        ApprovalSink, Fact, ForegroundSource, Mutation, ProtocolResult, ReadData, RequestContext,
        WorkCommandSink, check_cancelled, wire_error,
    },
    turns::{LiveTurns, PromptBuiltin},
};

/// A session can be replaced by legacy RPC at any time. Resolve it at the call boundary.
pub struct LiveAdapter {
    session: Box<dyn Fn() -> Option<AgentSession> + Send + Sync>,
    projections: Mutex<HashMap<(String, String), WorkProjections>>,
    expired: Mutex<HashSet<(String, String)>>,
    clock: Arc<dyn super::traits::Clock + Send + Sync>,
    turns: LiveTurns,
}

/// Optional projections supplied by the domain owner after it commits its facts.
#[derive(Clone, Default)]
pub struct WorkProjections {
    pub goal: Option<GoalContract>,
    pub routing: Option<DynamicRouting>,
    pub local_repair: Option<LocalRepair>,
    pub deadlock: Option<DeadlockDetected>,
    pub failure: Option<FailureEvent>,
    pub compile_reports: HashMap<String, CompileReport>,
    pub acceptance: Option<AcceptanceSnapshot>,
}

impl WorkProjections {
    /// Updates the Work projection with its objective and goal state.
    pub fn set_goal(&mut self, objective: String, goal: &DomainGoal) {
        self.goal = Some(project_goal_contract(objective, goal));
    }

    /// Projects the selected route into the active Work view.
    pub fn set_routing(&mut self, decision: &RoutingDecision) {
        let (strategy, fallback_reason) = match decision.topology {
            Topology::SingleAgent => (
                RoutingStrategy::SingleAgent,
                Some(decision.reason.as_str().into()),
            ),
            Topology::PmWorkers { .. } => (RoutingStrategy::PmWorkers, None),
        };
        self.routing = Some(DynamicRouting {
            strategy: strategy.into(),
            fallback_reason,
        });
    }

    /// Updates the context strategy and compilation report used in the Work projection.
    pub fn set_compile_report(&mut self, strategy: ContextStrategy, mut report: CompileReport) {
        report.strategy = match strategy {
            ContextStrategy::C1Masking => CompileStrategy::C1,
            ContextStrategy::C2ReFold => CompileStrategy::C2ReFold,
            ContextStrategy::C3Sch => CompileStrategy::C3Sch,
        }
        .into();
        self.compile_reports.insert(report.run_id.clone(), report);
    }

    /// Updates the Work view with the latest verification record.
    pub fn project_verification(&mut self, record: &VerificationRecord) {
        if let VerificationOutcome::SpecTestConflict { conflict } = &record.outcome {
            let snapshot = self.acceptance.get_or_insert_with(empty_acceptance);
            snapshot.acceptance = AcceptanceView {
                verdict: Some(Verdict::SpecTestConflict.into()),
                gate_outcome: Some(GateOutcome::SpecTestConflict.into()),
                spec_test_conflict: Some(SpecTestConflict {
                    frozen_clause_refs: vec![conflict.clause_id.0.clone()],
                    reproduction_evidence_refs: vec![conflict.repro_evidence.id.clone()],
                }),
            };
        }
    }
}

impl LiveAdapter {
    pub(crate) fn active_turn_id(&self) -> Option<String> {
        self.turns.active_id()
    }

    /// Adapts a fixed agent session to the v3 control dispatcher.
    pub fn new(session: AgentSession) -> Self {
        Self::dynamic(move || Some(session.clone()))
    }

    /// Adapts the agent session returned by a provider at request time.
    pub fn dynamic(session: impl Fn() -> Option<AgentSession> + Send + Sync + 'static) -> Self {
        Self {
            session: Box::new(session),
            projections: Mutex::new(HashMap::new()),
            expired: Mutex::new(HashSet::new()),
            clock: Arc::new(super::traits::SystemClock),
            turns: LiveTurns::default(),
        }
    }

    /// Supply the server lifetime that owns admitted prompts.
    pub fn with_shutdown(mut self, shutdown: CancellationToken) -> Self {
        self.turns.shutdown = shutdown;
        self
    }

    pub(super) fn stop_turns(&self) {
        self.turns.shutdown.cancel();
    }

    pub(super) fn bind_events(&self, fanout: Arc<Fanout>) -> Option<AgentSessionUnsubscribe> {
        let session = self.session().ok()?;
        let id = session.session_id();
        let clock = Arc::clone(&self.clock);
        Some(session.subscribe(Arc::new(move |event| {
            crate::rpc_mode::publish_session_event(&fanout, &id, event, clock.now_ms());
        })))
    }

    /// Uses the supplied clock for time-sensitive projections and domain operations.
    pub fn with_clock(mut self, clock: Arc<dyn super::traits::Clock + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Installs the shared Work projection provider.
    pub fn set_work_projections(
        &self,
        session_id: &str,
        work_uid: &str,
        projections: WorkProjections,
    ) {
        crate::lock_unpoisoned(&self.projections)
            .insert((session_id.into(), work_uid.into()), projections);
    }

    fn session(&self) -> ProtocolResult<AgentSession> {
        (self.session)().ok_or_else(|| wire_error(ErrorCode::NotFound))
    }

    fn ledger(session: &AgentSession) -> Option<DurableWorkLedgerV3> {
        let store = session.durable_work_store()?;
        Some(DurableWorkLedgerV3::new(store.root(), session.session_id()))
    }

    async fn works(
        &self,
        session: &AgentSession,
        cancel: &CancellationToken,
    ) -> ProtocolResult<Vec<LiveWork>> {
        check_cancelled(cancel)?;
        let records = match session.work_engine().list_records().await {
            Ok(records) => records,
            Err(kiana_session::work_engine::WorkEngineError::LedgerDisabled) => {
                return Ok(Vec::new());
            }
            Err(kiana_session::work_engine::WorkEngineError::Commit(error)) => {
                return Err(commit_error(error));
            }
            Err(_) => return Err(wire_error(ErrorCode::UnsupportedSchema)),
        };
        check_cancelled(cancel)?;
        let session_id = session.session_id();
        let projections = crate::lock_unpoisoned(&self.projections);
        Ok(records
            .into_iter()
            .map(|record| {
                let projection = projections
                    .get(&(session_id.clone(), record.uid.0.clone()))
                    .cloned()
                    .unwrap_or_default();
                LiveWork {
                    uid: record.uid.0,
                    current: record.current,
                    legacy: record.legacy,
                    projection,
                }
            })
            .collect())
    }

    async fn session_handoff(
        &self,
        session: &AgentSession,
        uid: Option<&str>,
        token: &CancellationToken,
    ) -> ProtocolResult<HandoffPacket> {
        let uid = match uid {
            Some(uid) if !uid.is_empty() => uid.to_owned(),
            Some(_) => return Err(wire_error(ErrorCode::InvalidParams)),
            None => match session.work_engine().active_work_uid().await {
                Ok(Some(uid)) => uid.0,
                Ok(None) => {
                    check_cancelled(token)?;
                    return Ok(session_handoff_packet(session));
                }
                Err(_) => return Err(wire_error(ErrorCode::HandoffIncomplete)),
            },
        };
        self.work(session, &uid, token).await?.handoff()
    }

    async fn work(
        &self,
        session: &AgentSession,
        uid: &str,
        cancel: &CancellationToken,
    ) -> ProtocolResult<LiveWork> {
        use kiana_session::work_engine::WorkEngineError;

        check_cancelled(cancel)?;
        let record = session
            .work_engine()
            .status_uid(&WorkUid(uid.to_owned()))
            .await
            .map_err(|error| match error {
                WorkEngineError::NotFound(_) | WorkEngineError::LedgerDisabled => {
                    wire_error(ErrorCode::NotFound)
                }
                WorkEngineError::Commit(error) => commit_error(error),
                _ => wire_error(ErrorCode::UnsupportedSchema),
            })?;
        check_cancelled(cancel)?;
        let projection = crate::lock_unpoisoned(&self.projections)
            .get(&(session.session_id(), uid.to_owned()))
            .cloned()
            .unwrap_or_default();
        Ok(LiveWork {
            uid: record.uid.0,
            current: record.current,
            legacy: record.legacy,
            projection,
        })
    }
}

struct LiveWork {
    uid: String,
    current: Option<WorkLedgerV3>,
    legacy: Option<StoredHeader>,
    projection: WorkProjections,
}

impl LiveWork {
    fn header(&self) -> WorkHeader {
        let mut goal = self
            .projection
            .goal
            .clone()
            .or_else(|| {
                self.control().goal_contract.as_ref().map(|contract| {
                    let objective = self
                        .control()
                        .objective
                        .clone()
                        .or_else(|| self.legacy.as_ref().map(|work| work.objective.clone()))
                        .unwrap_or_default();
                    project_goal_contract(objective, contract)
                })
            })
            .unwrap_or_else(|| GoalContract {
                objective: self
                    .legacy
                    .as_ref()
                    .map(|work| work.objective.clone())
                    .unwrap_or_default(),
                intent_revision: 0,
                // v2 records created before GoalContract persistence do not carry must-not clauses.
                must_not: Vec::new(),
            });
        if let Some(objective) = &self.control().objective {
            goal.objective.clone_from(objective);
            goal.intent_revision = self.control().intent_revision.max(goal.intent_revision);
        }
        let revision = self
            .current
            .as_ref()
            .map(|work| work.revision.0)
            .unwrap_or_else(|| self.legacy.as_ref().map_or(0, |work| work.revision));
        let contract_hash = digest(&json!([
            &self.uid,
            &goal,
            self.legacy
                .as_ref()
                .map(|work| (&work.constraints, &work.acceptance_criteria))
        ]));
        WorkHeader {
            work_uid: self.uid.clone(),
            revision,
            owner_epoch: self.legacy.as_ref().map_or(0, |work| work.owner_epoch),
            lifecycle: self.lifecycle().into(),
            contract_hash,
            reference: self.uid.clone(),
            goal_contract: goal,
        }
    }

    fn lifecycle(&self) -> WorkLifecycle {
        if let Some(current) = &self.current {
            return match current.lifecycle {
                WorkLifecycleV3::Open => WorkLifecycle::Open,
                WorkLifecycleV3::Running => WorkLifecycle::Running,
                WorkLifecycleV3::AwaitingApproval => WorkLifecycle::AwaitingApproval,
                WorkLifecycleV3::Submitted => WorkLifecycle::Submitted,
                WorkLifecycleV3::Accepted => WorkLifecycle::Accepted,
                WorkLifecycleV3::UserAcceptedUnverified => WorkLifecycle::UserAcceptedUnverified,
                WorkLifecycleV3::NeedsManualReconciliation => {
                    WorkLifecycle::NeedsManualReconciliation
                }
                WorkLifecycleV3::Rejected => WorkLifecycle::Rejected,
                WorkLifecycleV3::Closed => WorkLifecycle::Closed,
                WorkLifecycleV3::Archived => WorkLifecycle::Archived,
            };
        }
        match self.legacy.as_ref().map(|work| work.state) {
            None | Some(StoredLifecycle::Open) => WorkLifecycle::Open,
            Some(StoredLifecycle::Running) => WorkLifecycle::Running,
            Some(StoredLifecycle::AwaitingApproval) => WorkLifecycle::AwaitingApproval,
            Some(StoredLifecycle::Submitted) => WorkLifecycle::Submitted,
            Some(StoredLifecycle::Accepted) => WorkLifecycle::Accepted,
            Some(StoredLifecycle::UserAcceptedUnverified) => WorkLifecycle::UserAcceptedUnverified,
            Some(StoredLifecycle::NeedsManualReconciliation) => {
                WorkLifecycle::NeedsManualReconciliation
            }
            Some(StoredLifecycle::Rejected) => WorkLifecycle::Rejected,
            Some(StoredLifecycle::Closed) => WorkLifecycle::Closed,
            Some(StoredLifecycle::Archived) => WorkLifecycle::Archived,
        }
    }

    fn results(&self) -> impl Iterator<Item = (&str, &WorkResult)> {
        self.legacy
            .iter()
            .flat_map(|work| work.runs.iter())
            .filter_map(|(id, run)| Some((id.as_str(), run.terminal_result()?)))
    }

    fn acceptance(&self, entries: &[SessionEntry]) -> AcceptanceSnapshot {
        if let Some(snapshot) = &self.projection.acceptance {
            return snapshot.clone();
        }
        let mut snapshot = empty_acceptance();
        snapshot.acceptance_key = self.acceptance_key();
        self.add_workflow_findings(&mut snapshot);
        if let Some(proof) = &self.control().acceptance.proof
            && let Some((verdict, outcome)) = match (proof.verdict, self.lifecycle()) {
                (WorkVerdict::Accepted, WorkLifecycle::Accepted) => {
                    Some((Verdict::Passed, GateOutcome::Accept))
                }
                (WorkVerdict::Rejected, WorkLifecycle::Rejected) => {
                    Some((Verdict::Failed, GateOutcome::Reject))
                }
                (WorkVerdict::Unverified, WorkLifecycle::Submitted) => {
                    Some((Verdict::Unverified, GateOutcome::StaySubmitted))
                }
                _ => None,
            }
        {
            snapshot.acceptance.verdict = Some(verdict.into());
            snapshot.acceptance.gate_outcome = Some(outcome.into());
            snapshot.tested_sha.clone_from(&proof.workspace_revision);
            if verdict == Verdict::Passed {
                snapshot.accepted_sha.clone_from(&proof.workspace_revision);
            }
            snapshot.decider = Some(AcceptanceDecider::Gate.into());
            return snapshot;
        }
        let historical = entries
            .iter()
            .rev()
            .filter_map(|entry| {
                let SessionEntry::Custom(entry) = entry else {
                    return None;
                };
                (entry.custom_type == "kiana.work.verification")
                    .then_some(entry.data.as_ref()?)
                    .filter(|data| data["workUid"] == self.uid)
            })
            .next();
        match self.lifecycle() {
            WorkLifecycle::NeedsManualReconciliation => {
                snapshot.acceptance.verdict = Some(Verdict::Unverified.into());
                snapshot.acceptance.gate_outcome =
                    Some(GateOutcome::NeedsManualReconciliation.into());
            }
            WorkLifecycle::UserAcceptedUnverified => {
                snapshot.decider = Some(AcceptanceDecider::UserOverride.into());
                snapshot.acceptance.verdict = Some(Verdict::UserAcceptedUnverified.into());
                snapshot.acceptance.gate_outcome = Some(GateOutcome::StaySubmitted.into());
            }
            WorkLifecycle::Open if self.control().acceptance.superseded => {
                snapshot.acceptance.gate_outcome = Some(GateOutcome::Superseded.into());
            }
            WorkLifecycle::Submitted if self.control().budget.accepted_partial => {
                snapshot.acceptance.verdict = Some(Verdict::Unverified.into());
                snapshot.acceptance.gate_outcome = Some(GateOutcome::StaySubmitted.into());
            }
            lifecycle => {
                if let Some(data) = historical {
                    let verdict = match (data["verdict"].as_str(), lifecycle) {
                        (Some("accepted"), WorkLifecycle::Accepted) => {
                            Some((Verdict::Passed, GateOutcome::Accept))
                        }
                        (Some("rejected"), WorkLifecycle::Rejected) => {
                            Some((Verdict::Failed, GateOutcome::Reject))
                        }
                        (
                            Some("unverified"),
                            WorkLifecycle::Submitted
                            | WorkLifecycle::UserAcceptedUnverified
                            | WorkLifecycle::Running
                            | WorkLifecycle::AwaitingApproval,
                        ) => Some((Verdict::Unverified, GateOutcome::StaySubmitted)),
                        _ => None,
                    };
                    if let Some((verdict, outcome)) = verdict {
                        snapshot.acceptance.verdict = Some(verdict.into());
                        snapshot.acceptance.gate_outcome = Some(outcome.into());
                        snapshot.tested_sha = data["workspaceRevision"].as_str().map(str::to_owned);
                    }
                }
            }
        }
        snapshot
    }

    fn acceptance_key(&self) -> Option<AcceptanceKey> {
        let control = self.control();
        if let Some(key) = &control.acceptance.key {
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
            .then(|| work_commands::ledger_acceptance_key(self, state));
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

    fn budget(&self) -> BudgetSnapshot {
        let limit_micro_usd = self.control().budget.limit();
        let used_micro_usd = self.results().fold(0u64, |total, (_, result)| {
            total.saturating_add((result.usage.cost * 1_000_000.0).round() as u64)
        });
        BudgetSnapshot {
            work_uid: self.uid.clone(),
            root: BudgetNode {
                budget_id: self.uid.clone(),
                used_micro_usd,
                limit_micro_usd,
                threshold: BudgetThreshold::for_usage(used_micro_usd, limit_micro_usd).into(),
                children: Vec::new(),
            },
        }
    }

    fn evidence(&self, cursor: &str) -> Option<&WorkEvidence> {
        self.results().find_map(|(run, result)| {
            result
                .evidence
                .iter()
                .find(|item| evidence_id(run, item.seq) == cursor)
        })
    }

    fn evidence_preview(
        &self,
        id: &str,
        view: Option<PreviewRequest>,
        paged: bool,
    ) -> ProtocolResult<EvidencePreview> {
        self.evidence_preview_with_artifacts(id, view, paged, None)
    }

    fn evidence_preview_with_artifacts(
        &self,
        id: &str,
        view: Option<PreviewRequest>,
        paged: bool,
        artifact_store: Option<&kiana_core::artifact_store::ArtifactStore>,
    ) -> ProtocolResult<EvidencePreview> {
        if id.contains(['/', '\\', ':', '\0']) || id == ".." {
            return Err(wire_error(ErrorCode::NotFound));
        }
        let evidence = self
            .evidence(id)
            .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        if let Some(view) = &view {
            view.validate(paged).map_err(wire_error)?;
        }
        if let Some(output) = &evidence.output {
            let verified =
                kiana_session::subagent::result::sha256_json(output) == evidence.output_sha256;
            let status = if verified {
                EvidenceStatus::Available
            } else {
                EvidenceStatus::Stale
            };
            let preview = match (verified.then_some(output), view) {
                (Some(output), Some(PreviewRequest::Text { max_bytes })) => {
                    let content = output
                        .as_str()
                        .map_or_else(|| kiana_json::js_object::stringify(output), str::to_owned);
                    let actual = content.len() as u64;
                    let limit = u64::from(max_bytes);
                    Some(if actual > limit {
                        PreviewResponse::TooLarge { limit, actual }
                    } else {
                        PreviewResponse::Text {
                            content,
                            truncated: false,
                        }
                    })
                }
                (Some(_), Some(_)) => Some(PreviewResponse::Unsupported {
                    reason: "preview_type_unavailable".into(),
                }),
                _ => None,
            };
            return Ok(EvidencePreview {
                evidence: EvidenceHandle {
                    evidence_id: id.to_owned(),
                    status: status.into(),
                    observed_version: evidence.output_sha256.clone(),
                    source_version: evidence.output_sha256.clone(),
                    verdict: EvidenceVerdict::Unverifiable.into(),
                },
                preview,
            });
        }
        if let Some(artifact) = &evidence.output_artifact {
            let artifact_id = artifact
                .uri
                .strip_prefix(kiana_core::artifact_store::ARTIFACT_SCHEME)
                .unwrap_or(&artifact.uri);
            let loaded = artifact_store.and_then(|store| store.read(artifact_id).ok());
            let (status, verified_text) = match loaded {
                Some(raw)
                    if raw.len() as u64 == artifact.byte_len
                        && kiana_session::subagent::result::sha256_hex(raw.as_bytes())
                            == artifact.sha256
                        && artifact.sha256 == evidence.output_sha256 =>
                {
                    (EvidenceStatus::Available, Some(raw))
                }
                Some(_) => (EvidenceStatus::Stale, None),
                None if artifact.preview.is_some() => (EvidenceStatus::Available, None),
                None => (EvidenceStatus::Missing, None),
            };
            let preview = match view {
                Some(PreviewRequest::Text { max_bytes }) => {
                    let limit = max_bytes as usize;
                    if let Some(raw) = verified_text {
                        let truncated = raw.len() > limit;
                        let content = if truncated {
                            truncate_utf8(&raw, limit)
                        } else {
                            raw
                        };
                        Some(PreviewResponse::Text { content, truncated })
                    } else if let Some(head) = &artifact.preview {
                        let truncated =
                            head.len() > limit || (head.len() as u64) < artifact.byte_len;
                        let content = if head.len() > limit {
                            truncate_utf8(head, limit)
                        } else {
                            head.clone()
                        };
                        Some(PreviewResponse::Text { content, truncated })
                    } else {
                        None
                    }
                }
                Some(_) if status == EvidenceStatus::Available => {
                    Some(PreviewResponse::Unsupported {
                        reason: "preview_type_unavailable".into(),
                    })
                }
                _ => None,
            };
            let verdict = if status == EvidenceStatus::Available && artifact_store.is_some() {
                EvidenceVerdict::Verified
            } else {
                EvidenceVerdict::Unverifiable
            };
            return Ok(EvidencePreview {
                evidence: EvidenceHandle {
                    evidence_id: id.to_owned(),
                    status: status.into(),
                    observed_version: artifact.sha256.clone(),
                    source_version: evidence.output_sha256.clone(),
                    verdict: verdict.into(),
                },
                preview,
            });
        }
        Ok(EvidencePreview {
            evidence: EvidenceHandle {
                evidence_id: id.to_owned(),
                status: EvidenceStatus::Missing.into(),
                observed_version: evidence.output_sha256.clone(),
                source_version: evidence.output_sha256.clone(),
                verdict: EvidenceVerdict::Unverifiable.into(),
            },
            preview: None,
        })
    }

    fn return_view(
        &self,
        entries: &[SessionEntry],
        last_decision: Option<DecisionRecord>,
        now_ms: u64,
    ) -> ReturnView {
        let acceptance = self.acceptance(entries);
        let owed = matches!(
            self.lifecycle(),
            WorkLifecycle::Submitted | WorkLifecycle::NeedsManualReconciliation
        );
        ReturnView {
            work: ReturnWorkRef {
                work_uid: self.uid.clone(),
                evidence_staleness: Vec::new(),
            },
            objective: self.header().goal_contract.objective,
            acceptance: owed.then_some(acceptance).into_iter().collect(),
            last_decision,
            unseen_receipts: Vec::new(),
            stale_facts: Vec::new(),
            generated_at_ms: now_ms,
        }
    }

    fn foreground(&self, entries: &[SessionEntry], pending: u32) -> WorkForegroundView {
        let lifecycle = self.lifecycle();
        let terminal = if let Some(current) = &self.current {
            use kiana_session::work_d0::ledger::RunTerminalOutcome::*;
            current
                .run_terminal
                .as_ref()
                .map(|projection| match projection.outcome {
                    Success => TerminalOutcome::Success,
                    Failed => TerminalOutcome::Failed,
                    Cancelled => TerminalOutcome::Cancelled,
                    TimedOut => TerminalOutcome::TimedOut,
                    Suspended | Skipped => TerminalOutcome::Interrupted,
                })
        } else {
            self.legacy
                .as_ref()
                .and_then(StoredHeader::tip_run)
                .and_then(|run| run.terminal_result())
                .map(|result| match result.terminal {
                    WorkTerminal::Success { .. } => TerminalOutcome::Success,
                    WorkTerminal::Failed { .. } => TerminalOutcome::Failed,
                    WorkTerminal::Cancelled { .. } => TerminalOutcome::Cancelled,
                    WorkTerminal::TimedOut { .. } => TerminalOutcome::TimedOut,
                    _ => TerminalOutcome::Interrupted,
                })
        };
        let state = match (lifecycle, terminal) {
            (WorkLifecycle::AwaitingApproval, _) => RunState::AwaitingApproval,
            (WorkLifecycle::Running, _) => RunState::Running,
            (_, Some(_)) => RunState::Terminal,
            _ => RunState::Pending,
        };
        let budget = self.budget().root;
        WorkForegroundView {
            work_uid: self.uid.clone(),
            header_revision: self.header().revision,
            lifecycle: lifecycle.into(),
            run_terminal: RunTerminal {
                state: state.into(),
                terminal: terminal
                    .filter(|_| state == RunState::Terminal)
                    .map(Into::into),
            },
            last_receipt_status: self.receipts().pop().map(|receipt| receipt.status),
            acceptance: self.acceptance(entries).acceptance,
            budget_summary: BudgetSummary {
                used_micro_usd: budget.used_micro_usd,
                limit_micro_usd: budget.limit_micro_usd,
            },
            attention_summary: AttentionSummary {
                blocking: pending,
                open: pending,
            },
            timeline_cursor: self
                .current
                .as_ref()
                .map(|work| work.journal_cursor.0.to_string())
                .unwrap_or_default(),
            as_of_seq: 0,
            incomplete: self.current.is_none(),
            routing: Some(self.projection.routing.clone().unwrap_or_default()),
            local_repair: self.projection.local_repair.clone(),
            deadlock_detected: self.projection.deadlock.clone(),
            failure_event: self.projection.failure.clone(),
        }
    }
}

fn empty_acceptance() -> AcceptanceSnapshot {
    AcceptanceSnapshot {
        acceptance_key: None,
        acceptance: AcceptanceView {
            verdict: None,
            gate_outcome: None,
            spec_test_conflict: None,
        },
        tested_sha: None,
        accepted_sha: None,
        reasons: Vec::new(),
        findings: Vec::new(),
        decider: None,
        deadline_at_ms: None,
    }
}

#[async_trait(?Send)]
impl ForegroundSource for LiveAdapter {
    async fn extend_snapshot(
        &self,
        snapshot: &mut Value,
        token: &CancellationToken,
    ) -> ProtocolResult<()> {
        let Some(session) = (self.session)() else {
            snapshot["prompt_mode"] = json!("AgentPrecision");
            return Ok(());
        };
        snapshot["prompt_mode"] = json!(format!("{:?}", session.prompt_mode()));
        snapshot["pm_home"] = json!(session.on_pm_home());
        snapshot["active_turn"] = self.active_turn_id().map_or(
            Value::Null,
            |id| json!({"turn_id":id,"conversation_scope":session.marked_conversation()}),
        );
        snapshot["active_work_id"] = json!(session.active_work().map(|id| id.0));
        let entries = session.session_manager().get_branch(None);
        snapshot["approvals"] = Value::Array(
            fold_approvals(&entries, self.clock.now_ms())
                .into_iter()
                .filter(|view| view.status == ApprovalStatus::Pending)
                .map(|view| {
                    approval_summary(&view, &approval_cas(&view, &entries), &session.session_id())
                })
                .collect(),
        );
        let Some(views) = snapshot["work_views"].as_array_mut() else {
            return Ok(());
        };
        if views.is_empty() {
            return Ok(());
        }
        let works = self.works(&session, token).await?;
        for view in views {
            let Some(work) = works.iter().find(|w| view["work_uid"] == w.uid) else {
                continue;
            };
            let header = work.header();
            if !work.is_writable_by(&session.session_id())
                || view["header_revision"] != header.revision
            {
                continue;
            }
            let lifecycle = work.lifecycle();
            let mut commands = serde_json::Map::new();
            let mut params = json!({
                "work_uid": work.uid,
                "expected_revision": header.revision,
                "expected_owner_epoch": header.owner_epoch,
            });
            if matches!(lifecycle, WorkLifecycle::Open | WorkLifecycle::Rejected) {
                commands.insert("acceptance.submit".into(), params.clone());
            }
            let acceptance = work.acceptance(&entries);
            if let Some(key) = acceptance.acceptance_key
                && acceptance.acceptance.spec_test_conflict.is_none()
            {
                params["acceptance_key"] = value(key)?;
                if lifecycle == WorkLifecycle::Submitted {
                    commands.insert("acceptance.prove".into(), params.clone());
                    commands.insert("acceptance.replan".into(), params.clone());
                    let mut accept = params.clone();
                    // Suggested reason only. A client must ask the user before supplying confirm=true.
                    accept["payload"] = json!({"reason_code":"user_accepted_unverified"});
                    commands.insert("acceptance.accept_unverified".into(), accept);
                }
                if matches!(
                    lifecycle,
                    WorkLifecycle::Submitted
                        | WorkLifecycle::NeedsManualReconciliation
                        | WorkLifecycle::Accepted
                        | WorkLifecycle::UserAcceptedUnverified
                        | WorkLifecycle::Rejected
                ) {
                    params["payload"] = json!({"confirm": true});
                    commands.insert("acceptance.close_or_reconcile".into(), params);
                }
            }
            view["commands"] = Value::Object(commands);
        }
        Ok(())
    }

    fn session_id(&self) -> String {
        (self.session)().map_or_else(|| "daemon".into(), |session| session.session_id())
    }

    async fn ledger_schema(&self) -> ProtocolResult<u32> {
        let Some(ledger) = (self.session)().and_then(|session| Self::ledger(&session)) else {
            return Ok(SCHEMA_VERSION);
        };
        match ledger.snapshot().await {
            Ok(snapshot) => Ok(snapshot.map_or(SCHEMA_VERSION, |snapshot| snapshot.schema_version)),
            Err(CommitError::UnsupportedSchema(version)) => Ok(version),
            Err(error) => Err(commit_error(error)),
        }
    }

    async fn snapshot(&self, token: &CancellationToken) -> ProtocolResult<ForegroundSnapshot> {
        check_cancelled(token)?;
        let mut snapshot = ForegroundSnapshot {
            schema_version: SCHEMA_VERSION,
            session_id: self.session_id(),
            watermark_seq: 0,
            focus: FocusResolution::None,
            candidates: Vec::new(),
            inbox_counts: Default::default(),
            work_views: Vec::new(),
            incomplete: false,
        };
        if let Some(session) = (self.session)() {
            let works = self.works(&session, token).await?;
            let entries = session.session_manager().get_branch(None);
            let mut pending = HashMap::<String, u32>::new();
            for approval in fold_approvals(&entries, self.clock.now_ms()) {
                if let (ApprovalStatus::Pending, Some(uid)) =
                    (approval.status, approval.record.work_uid)
                {
                    *pending.entry(uid).or_default() += 1;
                }
            }
            snapshot.work_views = works
                .iter()
                .map(|work| {
                    work.foreground(
                        &entries,
                        pending.get(&work.uid).copied().unwrap_or_default(),
                    )
                })
                .collect();
        }
        Ok(snapshot)
    }

    async fn work_header(
        &self,
        work_uid: &str,
        token: &CancellationToken,
    ) -> ProtocolResult<WorkHeader> {
        Ok(self.work(&self.session()?, work_uid, token).await?.header())
    }

    async fn read(
        &self,
        request: &Request,
        _as_of_seq: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        check_cancelled(token)?;
        let session = (self.session)();
        match request.method.as_str() {
            "config.get" => {
                return self.read_config(session.as_ref(), params(request)?).await;
            }
            "inbox.list" | "notifications.list" => {
                return self
                    .inbox(
                        session.as_ref(),
                        request.method == "notifications.list",
                        token,
                    )
                    .await;
            }
            "sessions.list" => {
                let entries = session
                    .iter()
                    .map(|session| Ok((session.session_id(), value(session_header(session))?)))
                    .collect::<ProtocolResult<Vec<_>>>()?;
                return Ok(ReadData::Page(entries));
            }
            _ => {}
        }
        let session = session.ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        if matches!(
            request.method.as_str(),
            "sessions.get" | "sessions.messages"
        ) {
            if request.params.get("session_id").and_then(Value::as_str)
                != Some(session.session_id().as_str())
            {
                return Err(wire_error(ErrorCode::NotFound));
            }
            return if request.method == "sessions.get" {
                Ok(ReadData::View(value(session_header(&session))?))
            } else {
                let visible = if let Some(scope) = request.params.get("scope") {
                    let requested = serde_json::from_value::<ConversationScope>(scope.clone())
                        .map_err(|_| wire_error(ErrorCode::InvalidParams))?;
                    session
                        .conversation_entries(&requested)
                        .await
                        .map_err(|_| wire_error(ErrorCode::NotFound))?
                } else {
                    session.foreground_entries()
                };
                let messages = visible
                    .iter()
                    .enumerate()
                    .filter_map(|(index, entry)| {
                        // Only expose user-visible Work notifications. Never
                        // include journal details, raw tool calls or file paths.
                        let (entry_id, body) = match entry {
                            SessionEntry::Message(entry) => (&entry.id, value(&entry.message)),
                            SessionEntry::CustomMessage(entry)
                                if entry.display
                                    && entry.custom_type == "kiana.background-task" =>
                            {
                                let details = entry.details.as_ref()?;
                                if details["pmReport"] != true {
                                    return None;
                                }
                                details["workId"].as_i64()?;
                                details["runId"].as_str()?;
                                (
                                    &entry.id,
                                    Ok(json!({
                                        "role": "background",
                                        "content": entry.content.as_str()?,
                                        "timestamp": details["deliveredAt"],
                                    })),
                                )
                            }
                            _ => return None,
                        };
                        Some(
                            body.and_then(|message| {
                                value(SessionMessage {
                                    entry_id: entry_id.clone(),
                                    timestamp_ms: message["timestamp"].as_u64().unwrap_or_default(),
                                    message,
                                })
                            })
                            .map(|message| (format!("{index:016}:{entry_id}"), message)),
                        )
                    })
                    .collect::<ProtocolResult<Vec<_>>>()?;
                Ok(ReadData::Page(messages))
            };
        }
        let entries = session.session_manager().get_branch(None);
        if request.method == "detail.read" {
            return self
                .detail(&session, &entries, &params(request)?, token)
                .await;
        }
        let uid = required(request, "work_uid")?;
        let work = self.work(&session, uid, token).await?;
        let history = if matches!(
            request.method.as_str(),
            "decisions.list" | "return_view.get"
        ) {
            self.control_history(&session, &work, token).await?
        } else {
            Vec::new()
        };
        let artifact_store = session.artifact_store();
        self.read_work(
            request,
            &work,
            &entries,
            &history,
            artifact_store.as_deref(),
        )
    }
}

impl LiveAdapter {
    fn read_work(
        &self,
        request: &Request,
        work: &LiveWork,
        entries: &[SessionEntry],
        history: &[kiana_session::work_d0::control::WorkControlChange],
        artifact_store: Option<&kiana_core::artifact_store::ArtifactStore>,
    ) -> ProtocolResult<ReadData> {
        let view = match request.method.as_str() {
            "work.header" | "work.get" => value(work.header())?,
            "acceptance.get" => value(work.acceptance(entries))?,
            "return_view.get" => value(work.return_view(
                entries,
                work.decisions(entries, history).pop(),
                self.clock.now_ms(),
            ))?,
            "budget.get" => value(work.budget())?,
            "sub_pm.tree" => value(SubPmTree {
                work_uid: work.uid.clone(),
                children: Vec::new(),
            })?,
            "compile.report" => value(compile_report(work, required(request, "run_id")?)?)?,
            "evidence.preview" => {
                let request: EvidencePreviewParams = params(request)?;
                value(work.evidence_preview_with_artifacts(
                    &request.evidence_id,
                    Some(request.view),
                    request.page.cursor.is_some(),
                    artifact_store,
                )?)?
            }
            "facts.list" => {
                return Ok(ReadData::Page(
                    work.control()
                        .facts
                        .iter()
                        .map(|(id, fact)| {
                            Ok((
                                id.clone(),
                                value(FactVersion {
                                    fact_id: id.clone(),
                                    version: fact.version,
                                    state: FactState::Current.into(),
                                    needs_review: false,
                                    evidence_refs: fact.evidence_refs.clone(),
                                })?,
                            ))
                        })
                        .collect::<ProtocolResult<_>>()?,
                ));
            }
            "memory_candidates.list" => {
                return Ok(ReadData::Page(
                    work.control()
                        .candidates
                        .iter()
                        .map(|(id, candidate)| Ok((id.clone(), value(candidate)?)))
                        .collect::<ProtocolResult<_>>()?,
                ));
            }
            "decisions.list" => {
                return Ok(ReadData::Page(
                    work.decisions(entries, history)
                        .into_iter()
                        .map(|decision| {
                            Ok((
                                format!("{:016}:{}", decision.decided_at_ms, decision.decision_id),
                                value(decision)?,
                            ))
                        })
                        .collect::<ProtocolResult<_>>()?,
                ));
            }
            "receipts.list" => {
                let filter = params::<ReceiptsListParams>(request)?.status;
                return Ok(ReadData::Page(
                    work.receipts()
                        .into_iter()
                        .filter(|receipt| {
                            filter.is_none_or(|status| receipt.status == status.into())
                        })
                        .map(|receipt| {
                            Ok((
                                format!("{:016}:{}", receipt.finished_at_ms, receipt.receipt_id),
                                value(receipt)?,
                            ))
                        })
                        .collect::<ProtocolResult<_>>()?,
                ));
            }
            "evidence.list" => {
                let mut items = Vec::new();
                for (run, result) in work.results() {
                    for evidence in &result.evidence {
                        let id = evidence_id(run, evidence.seq);
                        let handle = work
                            .evidence_preview_with_artifacts(&id, None, false, artifact_store)?
                            .evidence;
                        items.push((id, value(handle)?));
                    }
                }
                return Ok(ReadData::Page(items));
            }
            "evidence.get" => value(
                work.evidence_preview_with_artifacts(
                    required(request, "evidence_id")?,
                    None,
                    false,
                    artifact_store,
                )?
                .evidence,
            )?,
            "handoff.get" => value(work.handoff()?)?,
            "plan.frontier" => value(work.plan_frontier())?,
            "receipts.get" => {
                let id = required(request, "receipt_id")?;
                let receipt = work
                    .receipts()
                    .into_iter()
                    .find(|receipt| receipt.receipt_id == id)
                    .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
                value(receipt)?
            }
            "plan.diff" => {
                return Err(wire_error(ErrorCode::NotFound));
            }
            _ => return Err(wire_error(ErrorCode::NotImplemented)),
        };
        Ok(ReadData::View(view))
    }

    async fn detail(
        &self,
        session: &AgentSession,
        entries: &[SessionEntry],
        request: &DetailReadParams,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        let id = &request.id;
        let (data, version) = match request.kind {
            DetailKind::ReturnView | DetailKind::Budget => {
                let work = self.work(session, id, token).await?;
                let data = if request.kind == DetailKind::Budget {
                    value(work.budget())?
                } else {
                    let history = self.control_history(session, &work, token).await?;
                    value(work.return_view(
                        entries,
                        work.decisions(entries, &history).pop(),
                        self.clock.now_ms(),
                    ))?
                };
                (data, work.header().revision.to_string())
            }
            DetailKind::Evidence | DetailKind::CompileReport => {
                let artifact_store = session.artifact_store();
                let mut result = None;
                for work in self.works(session, token).await? {
                    if request.kind == DetailKind::Evidence && work.evidence(id).is_some() {
                        let preview = work.evidence_preview_with_artifacts(
                            id,
                            request.view.clone(),
                            request.page.cursor.is_some(),
                            artifact_store.as_deref(),
                        )?;
                        let version = preview.evidence.source_version.clone();
                        let mut data = value(preview)?;
                        if let Some(evidence) = work.evidence(id) {
                            if matches!(evidence.tool.as_str(), "read" | "write" | "edit")
                                && let Some(args) = &evidence.arguments
                                && kiana_session::subagent::result::sha256_json(args)
                                    == evidence.args_sha256
                                && let Some(path) = args["path"].as_str()
                            {
                                data["relative_path"] = json!(path);
                            }
                            if let Some(artifact) = evidence
                                .output_artifact
                                .as_ref()
                                .or(evidence.args_artifact.as_ref())
                            {
                                let truncated = data
                                    .pointer("/preview/truncated")
                                    .and_then(Value::as_bool)
                                    .unwrap_or_else(|| {
                                        artifact.preview.as_ref().is_some_and(|head| {
                                            (head.len() as u64) < artifact.byte_len
                                        })
                                    });
                                data["artifact_uri"] = json!(artifact.uri);
                                data["artifact_sha256"] = json!(artifact.sha256);
                                data["artifact_bytes"] = json!(artifact.byte_len);
                                data["artifact_redacted"] = json!(artifact.redacted);
                                data["truncated"] = json!(truncated);
                            }
                        }
                        result = Some((data, version));
                        break;
                    }
                    if request.kind == DetailKind::CompileReport
                        && let Ok(report) = compile_report(&work, id)
                    {
                        result = Some((value(report)?, work.header().revision.to_string()));
                        break;
                    }
                }
                result.ok_or_else(|| wire_error(ErrorCode::NotFound))?
            }
            DetailKind::Approval => self.approval_partition(session, entries, id)?,
            DetailKind::Audit => {
                self.work(session, id, token).await?;
                // 预览只生成审计报告，不执行恢复计划。
                let plan = tokio::select! {
                    biased;
                    () = token.cancelled() => {
                        check_cancelled(token)?;
                        unreachable!("cancelled recovery audit");
                    }
                    plan = session.preview_work_recovery(RecoveryTrigger::UserResume {
                        work_uid: id.clone(),
                    }) => plan.map_err(|_| wire_error(ErrorCode::SessionBusy))?,
                };
                let data = value(plan.report)?;
                let version = digest(&data);
                (data, version)
            }
            DetailKind::Handoff => {
                let handoff = self.work(session, id, token).await?.handoff()?;
                let version = handoff.source_version.clone();
                (value(handoff)?, version)
            }
            DetailKind::Receipt => {
                let receipt = self
                    .works(session, token)
                    .await?
                    .iter()
                    .find_map(|work| {
                        work.receipts()
                            .into_iter()
                            .find(|receipt| receipt.receipt_id == *id)
                    })
                    .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
                let data = value(receipt)?;
                let version = digest(&data);
                (data, version)
            }
            _ => return Err(wire_error(ErrorCode::NotFound)),
        };
        Ok(ReadData::Detail(
            json!({"kind": request.kind, "data": data}),
            version,
        ))
    }
}

fn project_goal_contract(objective: String, goal: &DomainGoal) -> GoalContract {
    let mut must_not = goal
        .must_not()
        .values()
        .map(|clause| MustNotChange {
            constraint_id: clause.id.0.clone(),
            intent_revision: clause.introduced_at.0,
            change: MustNotChangeKind::Active.into(),
            constraint: Some(clause.text().to_owned()),
        })
        .collect::<Vec<_>>();
    must_not.extend(goal.tombstones().values().map(|tombstone| MustNotChange {
        constraint_id: tombstone.retired.0.clone(),
        intent_revision: tombstone.at.0,
        change: MustNotChangeKind::Tombstone.into(),
        constraint: None,
    }));
    must_not.sort_by_key(|change| (change.intent_revision, change.constraint_id.clone()));
    GoalContract {
        objective,
        intent_revision: goal.revision().0,
        must_not,
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn compile_report<'a>(work: &'a LiveWork, run: &str) -> ProtocolResult<&'a CompileReport> {
    work.projection
        .compile_reports
        .get(run)
        .filter(|report| report.work_uid == work.uid)
        .ok_or_else(|| wire_error(ErrorCode::NotFound))
}

fn session_header(session: &AgentSession) -> SessionHeader {
    SessionHeader {
        session_id: session.session_id(),
        name: session.session_name(),
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

fn required<'a>(request: &'a Request, key: &str) -> ProtocolResult<&'a str> {
    request
        .params
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| wire_error(ErrorCode::InvalidParams))
}

#[async_trait(?Send)]
impl WorkCommandSink for LiveAdapter {
    fn record_inbox_action(&self, ids: &[String], read: bool) -> ProtocolResult<()> {
        self.session()?
            .with_session_manager_mut(|manager| {
                manager
                    .append_custom_entry(inbox::MARKER, Some(json!({ "ids": ids, "read": read })))
            })
            .map(|_| ())
            .map_err(|_| wire_error(ErrorCode::Invalid))
    }

    fn session_features(&self) -> &[&'static str] {
        if self.session().is_err() {
            return &[];
        }
        &[
            "session.prompt",
            "session.prompt.image",
            "session.interrupt",
            "session.compact",
            "session.handoff",
            "session.events",
            "approval.scoped_once",
            "approval.revoke_grant",
            "config.set",
        ]
    }

    async fn work_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        self.execute_work_command(command, context).await
    }

    async fn session_command_with_events(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
    ) -> ProtocolResult<Mutation<Value>> {
        check_cancelled(context.cancellation)?;
        match request.method.as_str() {
            "config.set" => self.set_config(params(request)?, context),
            "session.interrupt" => {
                self.turns
                    .interrupt(self.session()?, params(request)?, context, fanout)
            }
            "session.prompt" => {
                let session = self.session()?;
                let prompt: SessionPrompt = params(request)?;
                LiveTurns::validate_recipient(&session, &prompt).await?;
                let handoff =
                    if let Some(PromptBuiltin::Handoff(uid)) = PromptBuiltin::parse(&prompt.text) {
                        if !prompt.attachments.is_empty() {
                            return Err(wire_error(ErrorCode::InvalidParams));
                        }
                        Some(
                            self.session_handoff(&session, uid, context.cancellation)
                                .await?,
                        )
                    } else {
                        None
                    };
                self.turns.prompt(
                    session,
                    prompt,
                    handoff,
                    context,
                    fanout,
                    Arc::clone(&self.clock),
                )
            }
            "session.compact" => {
                let compact: SessionCompact = params(request)?;
                self.turns
                    .compact(self.session()?, compact.custom_instructions, context)
                    .await
            }
            "session.handoff" => {
                let handoff: SessionHandoff = params(request)?;
                let handoff = self
                    .session_handoff(
                        &self.session()?,
                        handoff.work_uid.as_deref(),
                        context.cancellation,
                    )
                    .await?;
                Ok(Mutation::unchanged(json!(SessionHandoffResult { handoff })))
            }
            "shutdown" => {
                self.stop_turns();
                Ok(Mutation::unchanged(json!({"accepted": true})))
            }
            _ => Err(wire_error(ErrorCode::NotImplemented)),
        }
    }
}

fn committed(
    context: &RequestContext<'_>,
    event: &'static str,
    work: WorkHeader,
) -> Mutation<Value> {
    let payload = if event == "entry_appended" {
        json!({"entry_ids": [context.trace_id], "timeline_cursor": work.revision.to_string(), "work_view": null})
    } else {
        json!({"work_uid": work.work_uid, "revision": work.revision})
    };
    Mutation {
        result: json!({"command_id": context.trace_id, "state": "committed", "server_time_ms": context.now_ms, "trace_id": context.trace_id}),
        fact: Some(Fact {
            event_type: event,
            work: Some(work),
            payload,
        }),
    }
}

fn commit_error(error: CommitError) -> ProtocolError {
    wire_error(match error {
        CommitError::UnsupportedSchema(_) => ErrorCode::UnsupportedSchema,
        CommitError::OwnerMismatch { .. } | CommitError::DetachedWork { .. } => ErrorCode::NotFound,
        CommitError::Storage(_) => ErrorCode::SessionBusy,
        CommitError::InvalidChange(_) => ErrorCode::InvalidParams,
        _ => ErrorCode::Conflict,
    })
}
