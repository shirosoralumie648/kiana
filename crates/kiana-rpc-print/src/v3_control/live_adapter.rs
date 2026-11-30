use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_ext_api::events::InputSource;
use kiana_session::{
    agent_session::{AgentSession, PromptOptions},
    approval_broker::{
        APPROVAL_EXECUTION_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalStatus, ApprovalView,
        fold_approvals, fold_executions,
    },
    subagent::{
        work::{WorkEvidence, WorkResult, WorkTerminal},
        work_store::{
            ReconciliationResolution, WorkHeader as StoredHeader, WorkLifecycle as StoredLifecycle,
        },
    },
    work_d0::{
        CommitError, ConversationId, WorkUid,
        intent::GoalContract as DomainGoal,
        ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkLedgerV3, WorkLifecycleV3},
        verification::{VerificationOutcome, VerificationRecord},
    },
    work_d1::{routing::RoutingDecision, types::Topology},
    work_d2::types::ContextStrategy,
};
use kiana_session_core::{
    recovery::RecoveryTrigger,
    session_manager::SessionEntry,
    work_protocol::{
        SCHEMA_VERSION,
        commands::{
            AcceptanceKey, ApprovalCas, ApprovalDecide, ApprovalDecision, ApprovalState,
            SessionPrompt, WorkCommand, WorkCommandRequest, check_acceptance_key,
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
            CompileReport, CompileStrategy, DetailKind, DetailReadParams, EvidenceHandle,
            EvidencePreview, EvidencePreviewParams, EvidenceStatus, EvidenceVerdict, GoalContract,
            InboxItem, InboxKind, MustNotChange, MustNotChangeKind, PreviewRequest,
            PreviewResponse, ReturnView, ReturnWorkRef, SessionHeader, SessionMessage, SubPmTree,
            WorkHeader,
        },
        sanitize::message_key,
    },
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    dispatcher::{digest, params, value},
    traits::{
        AcceptanceSink, ApprovalSink, Fact, ForegroundSource, Mutation, ProtocolResult, ReadData,
        RequestContext, WorkCommandSink, check_cancelled, wire_error,
    },
};

/// A session can be replaced by legacy RPC at any time. Resolve it at the call boundary.
pub struct LiveAdapter {
    session: Box<dyn Fn() -> Option<AgentSession> + Send + Sync>,
    projections: Mutex<HashMap<(String, String), WorkProjections>>,
    expired: Mutex<HashSet<(String, String)>>,
    clock: Arc<dyn super::traits::Clock + Send + Sync>,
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
    pub fn set_goal(&mut self, objective: String, goal: &DomainGoal) {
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
        self.goal = Some(GoalContract {
            objective,
            intent_revision: goal.revision().0,
            must_not,
        });
    }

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

    pub fn set_compile_report(&mut self, strategy: ContextStrategy, mut report: CompileReport) {
        report.strategy = match strategy {
            ContextStrategy::C1Masking => CompileStrategy::C1,
            ContextStrategy::C2ReFold => CompileStrategy::C2ReFold,
            ContextStrategy::C3Sch => CompileStrategy::C3Sch,
        }
        .into();
        self.compile_reports.insert(report.run_id.clone(), report);
    }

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
    pub fn new(session: AgentSession) -> Self {
        Self::dynamic(move || Some(session.clone()))
    }

    pub fn dynamic(session: impl Fn() -> Option<AgentSession> + Send + Sync + 'static) -> Self {
        Self {
            session: Box::new(session),
            projections: Mutex::new(HashMap::new()),
            expired: Mutex::new(HashSet::new()),
            clock: Arc::new(super::traits::SystemClock),
        }
    }

    pub fn with_clock(mut self, clock: Arc<dyn super::traits::Clock + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    pub fn set_work_projections(
        &self,
        session_id: &str,
        work_uid: &str,
        projections: WorkProjections,
    ) {
        self.projections
            .lock()
            .unwrap()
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
        let Some(store) = session.durable_work_store() else {
            return Ok(Vec::new());
        };
        let session_id = session.session_id();
        let ledger = DurableWorkLedgerV3::new(store.root(), &session_id);
        let mut current = match ledger.snapshot().await {
            Ok(snapshot) => snapshot.unwrap_or_default().works,
            Err(CommitError::UnsupportedSchema(_)) => Default::default(),
            Err(error) => return Err(commit_error(error)),
        };
        check_cancelled(cancel)?;
        let legacy = store.list_work_headers(&session_id).await;
        let legacy = match legacy {
            Ok(legacy) => legacy,
            // The D0 adoption marker is no longer a v2 records document.
            Err(_) if !current.is_empty() => Vec::new(),
            Err(_) => return Err(wire_error(ErrorCode::UnsupportedSchema)),
        };
        check_cancelled(cancel)?;
        let projections = self.projections.lock().unwrap();
        let mut works = Vec::with_capacity(current.len() + legacy.len());
        for legacy in legacy {
            let uid = legacy.work_uid.clone();
            let state = current.remove(&WorkUid(uid.clone()));
            let projection = projections
                .get(&(session_id.clone(), uid.clone()))
                .cloned()
                .unwrap_or_default();
            works.push(LiveWork {
                uid,
                current: state,
                legacy: Some(legacy),
                projection,
            });
        }
        for (uid, state) in current {
            let projection = projections
                .get(&(session_id.clone(), uid.0.clone()))
                .cloned()
                .unwrap_or_default();
            works.push(LiveWork {
                uid: uid.0,
                current: Some(state),
                legacy: None,
                projection,
            });
        }
        Ok(works)
    }

    async fn work(
        &self,
        session: &AgentSession,
        uid: &str,
        cancel: &CancellationToken,
    ) -> ProtocolResult<LiveWork> {
        self.works(session, cancel)
            .await?
            .into_iter()
            .find(|work| work.uid == uid)
            .ok_or_else(|| wire_error(ErrorCode::NotFound))
    }

    fn inbox(&self, session: &AgentSession) -> ProtocolResult<ReadData> {
        let entries = session.session_manager().get_branch(None);
        let items = fold_approvals(&entries, self.clock.now_ms())
            .into_iter()
            .filter(|view| view.status == ApprovalStatus::Pending)
            .map(|view| {
                let id = view.record.approval_id;
                let item = InboxItem {
                    id: id.clone(),
                    work_uid: view.record.work_uid.unwrap_or_default(),
                    kind: InboxKind::Approval.into(),
                    dedup_key: id.clone(),
                    message_key: message_key("ApprovalState", "Pending").into(),
                    message_args: Vec::new(),
                    read: false,
                    acknowledged: false,
                    detail_id: id.clone(),
                };
                Ok((id, value(item)?))
            })
            .collect::<ProtocolResult<Vec<_>>>()?;
        Ok(ReadData::Inbox(items))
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
        let goal = self
            .projection
            .goal
            .clone()
            .unwrap_or_else(|| GoalContract {
                objective: self
                    .legacy
                    .as_ref()
                    .map(|work| work.objective.clone())
                    .unwrap_or_default(),
                intent_revision: 0,
                // v2 stores generic constraints. They do not carry a must-not classification.
                must_not: Vec::new(),
            });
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
                snapshot.acceptance_key = self.reconciliation_acceptance_key();
            }
            WorkLifecycle::UserAcceptedUnverified => {
                snapshot.acceptance.verdict = Some(Verdict::UserAcceptedUnverified.into());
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

    /// 为进入 `NeedsManualReconciliation` 的真实 Work 派生确定性权威 `AcceptanceKey`。
    fn reconciliation_acceptance_key(&self) -> Option<AcceptanceKey> {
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
            runner_id: "manual_reconciliation".into(),
            verifier_id: None,
            policy_version: 1,
            hash_scheme: "sha256-kiana-json".into(),
        })
    }

    fn budget(&self) -> BudgetSnapshot {
        let used_micro_usd = self.results().fold(0u64, |total, (_, result)| {
            total.saturating_add((result.usage.cost * 1_000_000.0).round() as u64)
        });
        BudgetSnapshot {
            work_uid: self.uid.clone(),
            root: BudgetNode {
                budget_id: self.uid.clone(),
                used_micro_usd,
                limit_micro_usd: None,
                threshold: BudgetThreshold::for_usage(used_micro_usd, None).into(),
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
        if id.contains(['/', '\\', ':', '\0']) || id == ".." {
            return Err(wire_error(ErrorCode::NotFound));
        }
        let evidence = self
            .evidence(id)
            .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
        if let Some(view) = &view {
            view.validate(paged).map_err(wire_error)?;
        }
        let verified = evidence.output.as_ref().is_some_and(|output| {
            kiana_session::subagent::result::sha256_json(output) == evidence.output_sha256
        });
        let status = match (&evidence.output, verified) {
            (None, _) => EvidenceStatus::Missing,
            (Some(_), true) => EvidenceStatus::Available,
            (Some(_), false) => EvidenceStatus::Stale,
        };
        let preview = match (evidence.output.as_ref().filter(|_| verified), view) {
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
        Ok(EvidencePreview {
            evidence: EvidenceHandle {
                evidence_id: id.to_owned(),
                status: status.into(),
                observed_version: evidence.output_sha256.clone(),
                source_version: evidence.output_sha256.clone(),
                verdict: EvidenceVerdict::Unverifiable.into(),
            },
            preview,
        })
    }

    fn return_view(&self, entries: &[SessionEntry], now_ms: u64) -> ReturnView {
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
            last_decision: None,
            // A run result is not a receipt, and a tool evidence digest is not a receipt id.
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
            last_receipt_status: None,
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

fn evidence_id(run_id: &str, seq: u64) -> String {
    digest(&json!([run_id, seq]))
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
                let mut values = session.as_ref().map_or_else(|| json!({}), |session| {
                    let settings = session.settings_manager();
                    json!({"auto_compaction": settings.get_compaction_enabled(), "auto_retry": settings.get_retry_enabled()})
                });
                if let Some(key) = request.params.get("key").filter(|value| !value.is_null()) {
                    let key = key
                        .as_str()
                        .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
                    values
                        .as_object_mut()
                        .expect("config object")
                        .retain(|name, _| name == key);
                }
                return Ok(ReadData::View(json!({
                    "schema_version": SCHEMA_VERSION, "work_ledger_schema": self.ledger_schema().await?,
                    "version": 0, "values": values,
                })));
            }
            "inbox.list" => {
                return session.as_ref().map_or_else(
                    || Ok(ReadData::Inbox(Vec::new())),
                    |session| self.inbox(session),
                );
            }
            "notifications.list" => return Ok(ReadData::Page(Vec::new())),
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
        let entries = session.session_manager().get_branch(None);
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
                let messages = entries
                    .iter()
                    .enumerate()
                    .filter_map(|(index, entry)| {
                        let SessionEntry::Message(entry) = entry else {
                            return None;
                        };
                        Some(
                            value(&entry.message)
                                .and_then(|message| {
                                    value(SessionMessage {
                                        entry_id: entry.id.clone(),
                                        timestamp_ms: message["timestamp"]
                                            .as_u64()
                                            .unwrap_or_default(),
                                        message,
                                    })
                                })
                                .map(|message| (format!("{index:016}:{}", entry.id), message)),
                        )
                    })
                    .collect::<ProtocolResult<Vec<_>>>()?;
                Ok(ReadData::Page(messages))
            };
        }
        if request.method == "detail.read" {
            return self
                .detail(&session, &entries, &params(request)?, token)
                .await;
        }
        let uid = required(request, "work_uid")?;
        let work = self.work(&session, uid, token).await?;
        let view = match request.method.as_str() {
            "work.header" | "work.get" => value(work.header())?,
            "acceptance.get" => value(work.acceptance(&entries))?,
            "return_view.get" => value(work.return_view(&entries, self.clock.now_ms()))?,
            "budget.get" => value(work.budget())?,
            "sub_pm.tree" => value(SubPmTree {
                work_uid: uid.into(),
                children: Vec::new(),
            })?,
            "compile.report" => value(compile_report(&work, required(request, "run_id")?)?)?,
            "evidence.preview" => {
                let request: EvidencePreviewParams = params(request)?;
                value(work.evidence_preview(
                    &request.evidence_id,
                    Some(request.view),
                    request.page.cursor.is_some(),
                )?)?
            }
            "decisions.list" | "receipts.list" | "facts.list" | "memory_candidates.list" => {
                return Ok(ReadData::Page(Vec::new()));
            }
            "evidence.list" => {
                let mut items = Vec::new();
                for (run, result) in work.results() {
                    for evidence in &result.evidence {
                        let id = evidence_id(run, evidence.seq);
                        let handle = work.evidence_preview(&id, None, false)?.evidence;
                        items.push((id, value(handle)?));
                    }
                }
                return Ok(ReadData::Page(items));
            }
            "evidence.get" => value(
                work.evidence_preview(required(request, "evidence_id")?, None, false)?
                    .evidence,
            )?,
            "handoff.get" => return Err(wire_error(ErrorCode::HandoffIncomplete)),
            "receipts.get" | "plan.frontier" | "plan.diff" => {
                return Err(wire_error(ErrorCode::NotFound));
            }
            _ => return Err(wire_error(ErrorCode::NotImplemented)),
        };
        Ok(ReadData::View(view))
    }
}

impl LiveAdapter {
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
                    value(work.return_view(entries, self.clock.now_ms()))?
                };
                (data, work.header().revision.to_string())
            }
            DetailKind::Evidence | DetailKind::CompileReport => {
                let mut result = None;
                for work in self.works(session, token).await? {
                    if request.kind == DetailKind::Evidence && work.evidence(id).is_some() {
                        let preview = work.evidence_preview(
                            id,
                            request.view.clone(),
                            request.page.cursor.is_some(),
                        )?;
                        let version = preview.evidence.source_version.clone();
                        result = Some((value(preview)?, version));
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
            DetailKind::Approval => {
                let view = find_approval(entries, id, self.clock.now_ms())?;
                let cas = approval_cas(&view, entries);
                (
                    json!({
                        "approval_id": id, "status": cas.status, "decision_seq": cas.decision_seq,
                        "deadline_at_ms": view.record.expires_at_ms,
                        "message_key": message_key("ApprovalState", cas.status.as_str()),
                        "message_args": [],
                        "actions": if cas.status == ApprovalState::Pending { vec![ApprovalDecision::AllowOnce, ApprovalDecision::Deny] } else { Vec::new() },
                    }),
                    cas.decision_seq.to_string(),
                )
            }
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
                self.work(session, id, token).await?;
                return Err(wire_error(ErrorCode::HandoffIncomplete));
            }
            _ => return Err(wire_error(ErrorCode::NotFound)),
        };
        Ok(ReadData::Detail(
            json!({"kind": request.kind, "data": data}),
            version,
        ))
    }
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

fn find_approval(entries: &[SessionEntry], id: &str, now: u64) -> ProtocolResult<ApprovalView> {
    fold_approvals(entries, now)
        .into_iter()
        .find(|view| view.record.approval_id == id)
        .ok_or_else(|| wire_error(ErrorCode::NotFound))
}

fn approval_cas(view: &ApprovalView, entries: &[SessionEntry]) -> ApprovalCas {
    let id = &view.record.approval_id;
    let facts = fold_executions(entries);
    let status = match view.status {
        ApprovalStatus::Pending => ApprovalState::Pending,
        ApprovalStatus::Denied => ApprovalState::Denied,
        ApprovalStatus::Expired => ApprovalState::Expired,
        ApprovalStatus::ApprovedPendingExecution => match facts.get(id) {
            Some(facts) if facts.outcome_unknown => ApprovalState::OutcomeUnknown,
            Some(facts) if facts.result_recorded => {
                let failed = entries
                    .iter()
                    .find_map(|entry| {
                        let SessionEntry::Custom(entry) = entry else {
                            return None;
                        };
                        let data = entry.data.as_ref()?;
                        (entry.custom_type == APPROVAL_EXECUTION_CUSTOM_TYPE
                            && data["approvalId"] == *id
                            && data["phase"] == "result")
                            .then(|| {
                                data["result"]["is_error"] == true || data["status"] == "failed"
                            })
                    })
                    .unwrap_or(false);
                if failed {
                    ApprovalState::Failed
                } else {
                    ApprovalState::Executed
                }
            }
            Some(facts) if facts.dispatched => ApprovalState::Executing,
            _ => ApprovalState::ApprovedPendingExecution,
        },
    };
    ApprovalCas {
        approval_id: id.clone(),
        status,
        decision_seq: u64::from(view.decision.is_some() || status == ApprovalState::Expired),
    }
}

#[async_trait(?Send)]
impl ApprovalSink for LiveAdapter {
    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>> {
        let session = self.session()?;
        let entries = session.session_manager().get_branch(None);
        let view = find_approval(&entries, &request.approval_id, context.now_ms)?;
        let current = approval_cas(&view, &entries);
        let decision = match request.decision {
            ApprovalDecision::AllowOnce if request.scope.is_none() => {
                ApprovalDecisionKind::Approved
            }
            ApprovalDecision::Deny if request.scope.is_none() => ApprovalDecisionKind::Denied,
            _ => return Err(wire_error(ErrorCode::FeatureDeferred)),
        };
        if request.decision_seq == 0
            && view
                .decision
                .as_ref()
                .is_some_and(|record| record.decision == decision)
        {
            return Ok(Mutation::unchanged(current));
        }
        if current.status != ApprovalState::Pending || current.decision_seq != request.decision_seq
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": current}),
            ));
        }
        let work = if let Some(uid) = &view.record.work_uid {
            Some(
                self.work(&session, uid, context.cancellation)
                    .await?
                    .header(),
            )
        } else {
            None
        };
        check_cancelled(context.cancellation)?;
        let result = match decision {
            ApprovalDecisionKind::Approved => session.approve_work(&request.approval_id).await,
            ApprovalDecisionKind::Denied => {
                session
                    .deny_work(&request.approval_id, request.reason.clone())
                    .await
            }
            ApprovalDecisionKind::Expired => unreachable!(),
        }
        .map_err(|_| wire_error(ErrorCode::Conflict))?;
        let current = approval_cas(&result, &session.session_manager().get_branch(None));
        if !result
            .decision
            .as_ref()
            .is_some_and(|record| record.decision == decision)
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": current}),
            ));
        }
        Ok(Mutation {
            result: current.clone(),
            fact: work.map(|work| Fact { event_type: "approval.decided", work: Some(work), payload: json!({
                "approval_id": request.approval_id, "decision": request.decision, "decision_seq": current.decision_seq,
                "decided_by": context.client_id, "decided_at_ms": context.now_ms,
            }) }),
        })
    }

    async fn expire(&self, context: &RequestContext<'_>) -> ProtocolResult<Vec<Fact>> {
        let Some(session) = (self.session)() else {
            return Ok(Vec::new());
        };
        let entries = session.session_manager().get_branch(None);
        let mut facts = Vec::new();
        for view in fold_approvals(&entries, context.now_ms) {
            if view.status != ApprovalStatus::Expired {
                continue;
            }
            let key = (session.session_id(), view.record.approval_id.clone());
            if self.expired.lock().unwrap().contains(&key) {
                continue;
            }
            let Some(uid) = view.record.work_uid.as_deref() else {
                continue;
            };
            let Ok(work) = self.work(&session, uid, context.cancellation).await else {
                continue;
            };
            check_cancelled(context.cancellation)?;
            self.expired.lock().unwrap().insert(key);
            facts.push(Fact {
                event_type: "approval.expired",
                work: Some(work.header()),
                payload: json!({
                    "approval_id": view.record.approval_id, "decision_seq": 1,
                }),
            });
        }
        Ok(facts)
    }
}

#[async_trait(?Send)]
impl WorkCommandSink for LiveAdapter {
    async fn work_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let session = self.session()?;
        let work = self
            .work(&session, &command.work_uid, context.cancellation)
            .await?;
        if let Some(generation) = work
            .projection
            .local_repair
            .as_ref()
            .map(|repair| repair.generation)
        {
            command.check_repair_generation(generation)?;
        }
        if command.command != WorkCommand::WorkArchive {
            return Err(wire_error(ErrorCode::NotImplemented));
        }
        let mut header = work.header();
        check_cancelled(context.cancellation)?;
        if let Some(current) = work.current {
            let ledger = Self::ledger(&session).ok_or_else(|| wire_error(ErrorCode::NotFound))?;
            let receipt = ledger
                .commit_async(
                    current.revision,
                    LedgerChange::UpdateLifecycle {
                        request: LedgerRequest {
                            work_uid: current.work_uid,
                            caller: ConversationId(session.session_id()),
                            expected: current.revision,
                        },
                        lifecycle: WorkLifecycleV3::Archived,
                    },
                )
                .await
                .map_err(commit_error)?;
            header.revision = receipt.revision.0;
        } else {
            let legacy = work.legacy.ok_or_else(|| wire_error(ErrorCode::NotFound))?;
            if !legacy.is_writable_by(&session.session_id()) {
                return Err(wire_error(ErrorCode::NotFound));
            }
            let written = session
                .close_work(legacy.work_id, true)
                .await
                .map_err(|_| wire_error(ErrorCode::Conflict))?;
            header.revision = written.revision;
        }
        header.lifecycle = WorkLifecycle::Archived.into();
        Ok(committed(context, "entry_appended", header))
    }

    async fn session_command(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let session = self.session()?;
        check_cancelled(context.cancellation)?;
        match request.method.as_str() {
            "session.interrupt" => {
                session.abort().await;
                Ok(Mutation::unchanged(json!({"interrupt_seq": 0})))
            }
            "session.prompt" => {
                let prompt: SessionPrompt = params(request)?;
                if !prompt.attachments.is_empty() || prompt.text.trim().is_empty() {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                let trace_id = context.trace_id.to_owned();
                let token = context.cancellation.clone();
                // RPC acknowledgement denotes admission. Session abort remains explicit.
                tokio::task::spawn_local(async move {
                    if !token.is_cancelled() {
                        let _ = session
                            .prompt(
                                prompt.text,
                                PromptOptions {
                                    source: Some(InputSource::Rpc),
                                    ..Default::default()
                                },
                            )
                            .await;
                    }
                });
                Ok(Mutation::unchanged(json!({
                    "turn_id": trace_id, "accepted_seq": 0, "server_time_ms": context.now_ms, "trace_id": trace_id,
                })))
            }
            "shutdown" => Ok(Mutation::unchanged(json!({"accepted": true}))),
            _ => Err(wire_error(ErrorCode::NotImplemented)),
        }
    }
}

#[async_trait(?Send)]
impl AcceptanceSink for LiveAdapter {
    async fn acceptance_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let session = self.session()?;
        let work = self
            .work(&session, &command.work_uid, context.cancellation)
            .await?;
        let mut header = work.header();
        let legacy = work
            .legacy
            .as_ref()
            .filter(|_| work.current.is_none())
            .ok_or_else(|| wire_error(ErrorCode::FeatureDeferred))?;
        if !legacy.is_writable_by(&session.session_id()) {
            return Err(wire_error(ErrorCode::NotFound));
        }
        let current = work.acceptance(&session.session_manager().get_branch(None));
        if command.command == WorkCommand::AcceptanceCloseOrReconcile
            && legacy.state == StoredLifecycle::NeedsManualReconciliation
            && current.acceptance.spec_test_conflict.is_none()
        {
            let (Some(expected), Some(authoritative)) =
                (&command.acceptance_key, &current.acceptance_key)
            else {
                return Err(ProtocolError::with_data(
                    ErrorCode::Conflict,
                    json!({"current": current}),
                ));
            };
            check_acceptance_key(expected, authoritative)?;
            if !legacy
                .tip_run()
                .is_some_and(|run| run.run_id.0 == authoritative.run_id)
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
            let resolution: ReconciliationResolution =
                serde_json::from_value(Value::Object(detail))
                    .map_err(|_| wire_error(ErrorCode::InvalidParams))?;
            let valid_resolution = match &resolution {
                ReconciliationResolution::MarkExecuted { evidence } => !evidence.is_empty(),
                ReconciliationResolution::MarkNotExecutedAndRetry { reason }
                | ReconciliationResolution::Abandon { reason } => !reason.trim().is_empty(),
            };
            if !valid_resolution {
                return Err(wire_error(ErrorCode::InvalidParams));
            }
            check_cancelled(context.cancellation)?;
            let written = session
                .resolve_reconciliation(&command.work_uid, resolution, revision, owner_epoch)
                .await
                .map_err(|_| wire_error(ErrorCode::Conflict))?;
            let closed = written.state == StoredLifecycle::Closed;
            let mut reconciled = LiveWork {
                legacy: Some(written),
                ..work
            };
            reconciled.projection.acceptance = None;
            let mut snapshot = reconciled.acceptance(&session.session_manager().get_branch(None));
            snapshot.acceptance_key = Some(authoritative.clone());
            snapshot.decider = Some(AcceptanceDecider::ManualReconciliation.into());
            let mut mutation = committed(context, "acceptance.reconciled", reconciled.header());
            mutation.result["closed"] = json!(closed);
            if let Some(fact) = &mut mutation.fact {
                fact.payload = value(snapshot)?;
            }
            // 已消费的对账投影不能继续遮蔽账本的新状态。
            if let Some(projection) = self
                .projections
                .lock()
                .unwrap()
                .get_mut(&(session.session_id(), command.work_uid.clone()))
            {
                projection.acceptance = None;
            }
            return Ok(mutation);
        }
        if current.acceptance.gate_outcome == Some(GateOutcome::NeedsManualReconciliation.into())
            || current.acceptance.spec_test_conflict.is_some()
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": current}),
            ));
        }
        if let Some(expected) = &command.acceptance_key {
            let authoritative = current
                .acceptance_key
                .as_ref()
                .ok_or_else(|| wire_error(ErrorCode::Conflict))?;
            check_acceptance_key(expected, authoritative)?;
        }
        check_cancelled(context.cancellation)?;
        let (updated, lifecycle, event) = match command.command {
            WorkCommand::AcceptanceSubmit => (
                session.submit_work(legacy.work_id).await,
                WorkLifecycle::Submitted,
                "acceptance.submitted",
            ),
            WorkCommand::AcceptanceAcceptUnverified => {
                let reason = command.payload["reason_code"]
                    .as_str()
                    .filter(|reason| !reason.trim().is_empty())
                    .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
                (
                    session.force_accept_work(legacy.work_id, reason).await,
                    WorkLifecycle::UserAcceptedUnverified,
                    "acceptance.decided",
                )
            }
            _ => return Err(wire_error(ErrorCode::NotImplemented)),
        };
        header.revision = updated
            .map_err(|_| wire_error(ErrorCode::Conflict))?
            .revision;
        header.lifecycle = lifecycle.into();
        Ok(committed(context, event, header))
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
