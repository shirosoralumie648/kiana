#[path = "pm_v2_governance/workflow_dispatch.rs"]
mod workflow_dispatch;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_evals::work_pm_v2::change_control::{
    ChangeApproval, ChangeControl, ChangeOrigin, ChangeStatus,
};
use kiana_evals::work_pm_v2::delegation::SubPmGrant;
use kiana_evals::work_pm_v2::project_acceptance::{CandidateAcceptance, CandidatePhase};
use kiana_evals::work_pm_v2::ultra_work::{Exploration, explore, strategy_for_mode};
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::PromptMode;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentConfiguration, AgentId, AgentPatch, AgentStatus, AuditKind, Fleet, FleetAuthority,
    FleetContext, FleetError, FleetExecutor, FleetProgress, FleetRead, FleetReceipt,
};
use kiana_session::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterDeliverable, RoleCharterOverrides,
};
use kiana_session::subagent::{CanonicalToolId, IsolationOptions, ToolPermissionSet};
use kiana_session::work_d0::PlanRevision;
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::types::{ClauseId, ConfirmationRef, WorkUid};
use kiana_session::work_pm_v2::{
    ChangeProposal, ChangeRequest, EarsAcceptance, FrozenInterface, WorkActor, WorkInitiation,
    WorkPackage, WorkPhase, WorkProject, WorkProjectError, WorkStrategy, WorkWorkflowRequest,
};
use kiana_session::workflow::{Outcome, WorkflowDefinition, WorkflowStatus};
use serde_json::{Value, json};
use tokio::task::LocalSet;

#[derive(Default)]
struct RecordingExecutor(RefCell<Vec<(AgentId, AgentConfiguration)>>);

impl FleetExecutor for RecordingExecutor {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>> {
        Box::pin(async move {
            let configuration = context.configuration();
            self.0
                .borrow_mut()
                .push((context.agent_id(), configuration.clone()));
            let task = context.task();
            let output = if configuration.role == "reviewer" {
                let line = task.lines().find(|line| line.starts_with('[')).unwrap();
                let candidates: Value = kiana_json::parse_native(line).unwrap();
                assert_eq!(candidates.as_array().unwrap().len(), 2);
                assert_eq!(
                    candidates[0]["artifact_evidence"][0]["excerpt"],
                    "builder evidence"
                );
                json!({
                    "preferred_agent": candidates[0]["agent_id"],
                    "rationale": "First approach better explains the evidence.",
                    "falsified_hypotheses": [candidates[1]["hypothesis"].clone()]
                })
            } else if task.starts_with("Encounter frozen interface") {
                json!({"change_request": interface_change()})
            } else {
                if configuration.role == "builder" {
                    std::fs::write(context.cwd().join("src/owned.txt"), "builder evidence")?;
                }
                json!({"submitted": true})
            };
            context.report(FleetProgress {
                added_tokens: 6,
                added_cost_usd: 0.01,
                ..Default::default()
            })?;
            Ok(FleetRead {
                output: Some(output),
                receipt: Some(FleetReceipt {
                    conclusion: "Submitted".into(),
                    evidence_refs: vec!["src/owned.txt:1".into()],
                    version_anchor: Some("candidate".into()),
                    ..Default::default()
                }),
                ..Default::default()
            })
        })
    }
}

fn fixture(
    strategy: WorkStrategy,
) -> (
    tempfile::TempDir,
    WorkProject,
    Rc<RecordingExecutor>,
    FleetAuthority,
) {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("source");
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::write(workspace.join("src/owned.txt"), "before").unwrap();
    std::fs::write(workspace.join("src/public.rs"), "fn interface() {}").unwrap();
    git(&workspace, &["init", "-q"]);
    git(&workspace, &["add", "."]);
    git(
        &workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    );
    let executor = Rc::new(RecordingExecutor::default());
    let authority = FleetAuthority {
        issuer: "master-pm".into(),
        model: "faux/model".into(),
        thinking: "high".into(),
        rules: RoleCharterAuthority {
            tools: ToolPermissionSet::from_ids(
                ["read", "grep", "find", "ls", "write"].map(CanonicalToolId::parse),
            ),
            write_scope: vec!["src/**".into()],
            permission_mode: PermissionMode::Workspace,
            max_turns: Some(10),
            max_tokens: Some(100_000),
            max_budget_usd: Some(2.0),
            verification_checks: ["ac-1".into()].into(),
        },
    };
    let fleet = Fleet::with_options(
        RoleRegistry::new(&workspace, temporary.path().join("user"), true),
        &workspace,
        authority.clone(),
        executor.clone(),
        IsolationOptions::default(),
    );
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef("goal-confirmation".into()),
        edit: IntentEdit::Add {
            clause: VersionedClause::Clause {
                id: ClauseId("intent".into()),
                text: "Analyze the ownership model".into(),
            },
        },
    })
    .unwrap();
    let work = WorkProject::new(
        fleet,
        authority.clone(),
        WorkInitiation {
            work: WorkUid("work-1".into()),
            goal,
            acceptance: vec![EarsAcceptance {
                id: ClauseId("ac-1".into()),
                statement: "When ownership is transferred, the runtime shall retain one owner."
                    .into(),
            }],
            max_budget_usd: 1.0,
            strategy,
        },
    )
    .unwrap();
    assert_eq!(work.phase(), WorkPhase::Initiated);
    work.freeze_plan(BTreeMap::from([(
        "interface".into(),
        FrozenInterface {
            signature: "fn interface()".into(),
            protected_paths: vec!["src/public.rs".into()],
        },
    )]))
    .unwrap();
    (temporary, work, executor, authority)
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

fn charter(id: &str, issuer: &str, role: &str) -> RoleCharter {
    RoleCharter {
        charter_id: id.into(),
        issued_by: issuer.into(),
        base_template: role.into(),
        domain_expertise: "Ownership".into(),
        mission: "Check the assigned ownership boundary.".into(),
        project_standards: vec![],
        watch_outs: vec![],
        frozen_interfaces: vec![],
        deliverable_and_checks: RoleCharterDeliverable {
            artifacts: vec!["src/owned.txt".into()],
            required_checks: vec!["ac-1".into()],
        },
        overrides: RoleCharterOverrides {
            write_scope: match role {
                "builder" | "sub-pm" => Some(vec!["src/owned.txt".into()]),
                _ => None,
            },
            ..Default::default()
        },
    }
}

fn package(id: &str, issuer: &str, role: &str, budget: f64) -> WorkPackage {
    WorkPackage {
        charter: charter(id, issuer, role),
        task: "Investigate the ownership model".into(),
        max_budget_usd: budget,
        isolation: None,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn maw_08_master_fleet_and_sub_pm_workflow_share_one_fleet_audit() {
    LocalSet::new()
        .run_until(async {
            let (temporary, work, executor, authority) = fixture(WorkStrategy::Standard);
            let uid = WorkUid("work-1".into());
            let plan = work.plan().unwrap();
            let grant = SubPmGrant::issue(
                uid.clone(),
                &work,
                &authority,
                &charter("sub-1", "master-pm", "sub-pm"),
            )
            .unwrap();
            let id = work
                .dispatch(
                    WorkActor::MasterPm,
                    package("master-scout", "master-pm", "scout", 0.1),
                )
                .await
                .unwrap();
            assert_eq!(
                work.collect(WorkActor::MasterPm, id)
                    .await
                    .unwrap()
                    .0
                    .status,
                AgentStatus::Completed
            );
            let definition = WorkflowDefinition::from_yaml(
                r#"
schema_version: 1
id: work
entry: build
nodes:
  - id: build
    type: agent
    role: builder
    write_scope: ["src/owned.txt"]
"#,
            )
            .unwrap();
            let run = work
                .start_workflow(
                    WorkActor::MasterPm,
                    WorkWorkflowRequest {
                        definition,
                        run_id: "governed-run".into(),
                        inputs: json!({}),
                        checkpoints: WorkflowCheckpointStore::new(
                            temporary.path().join("checkpoints"),
                        ),
                        packages: vec![
                            grant
                                .prepare_package(
                                    &uid,
                                    &plan,
                                    package("sub-builder", grant.id(), "builder", 0.1),
                                )
                                .unwrap(),
                        ],
                    },
                )
                .unwrap();
            assert!(matches!(
                run.run_until_blocked().await.unwrap(),
                WorkflowStatus::Finished {
                    outcome: Outcome::Passed,
                    ..
                }
            ));
            assert!(run.checkpoint("build").unwrap().is_some());
            let audit = work.fleet().audit();
            let calls = executor.0.borrow();
            assert_eq!(audit.len(), 2);
            assert_eq!(calls.len(), 2);
            assert!(audit.iter().all(|event| event.kind == AuditKind::Spawn));
            assert_eq!(audit[0].agent_id, id);
            assert_eq!(audit[1].agent_id, calls[1].0);
            assert_eq!(calls[1].1.write_scope, ["src/owned.txt"]);
            assert!(
                calls
                    .iter()
                    .all(|(_, config)| config.charter_prompt.is_some())
            );
            assert!(
                work.agent_charters()
                    .iter()
                    .any(|(_, charter)| charter.charter_id == "sub-builder"
                        && charter.issued_by == authority.issuer)
            );
        })
        .await;
}

fn interface_change() -> ChangeRequest {
    ChangeRequest {
        id: "change-1".into(),
        plan_revision: PlanRevision(1),
        rationale: "The interface cannot represent an empty owner.".into(),
        evidence_refs: vec!["src/public.rs:1".into()],
        proposal: ChangeProposal::FrozenInterface {
            id: "interface".into(),
            replacement: FrozenInterface {
                signature: "fn interface(owner: Option<Owner>)".into(),
                protected_paths: vec!["src/public.rs".into()],
            },
        },
    }
}

#[tokio::test(flavor = "current_thread")]
async fn maw_09_sub_pm_escalates_and_charter_cannot_escape_frozen_boundaries() {
    LocalSet::new()
        .run_until(async {
            let (_temporary, work, _, authority) = fixture(WorkStrategy::Standard);
            let uid = WorkUid("work-1".into());
            let plan = work.plan().unwrap();
            let grant = SubPmGrant::issue(
                uid.clone(),
                &work,
                &authority,
                &charter("sub-1", "master-pm", "sub-pm"),
            )
            .unwrap();
            let mut changes =
                ChangeControl::for_project(&work, authority.rules.max_budget_usd).unwrap();
            changes
                .record_fact(
                    "dependent".into(),
                    "One owner is required".into(),
                    ["interface".into()].into(),
                )
                .unwrap();
            changes
                .record_fact(
                    "independent".into(),
                    "Build fixture exists".into(),
                    BTreeSet::new(),
                )
                .unwrap();
            let mut escape = package("escape", grant.id(), "builder", 0.1);
            escape.charter.overrides.write_scope = Some(vec!["src/public.rs".into()]);
            assert!(grant.prepare_package(&uid, &plan, escape).is_err());
            let mut illegal_tool = package("more-tools", grant.id(), "builder", 0.1);
            illegal_tool.charter.overrides.tools = Some(vec!["bash".into()]);
            assert!(grant.prepare_package(&uid, &plan, illegal_tool).is_err());
            let mut frozen = package("frozen", "master-pm", "builder", 0.1);
            frozen.charter.overrides.write_scope = Some(vec!["src/public.rs".into()]);
            assert!(matches!(
                work.dispatch(WorkActor::MasterPm, frozen).await,
                Err(WorkProjectError::Blocked(_))
            ));
            assert!(work.fleet().audit().is_empty());

            let mut worker = package("blocked", grant.id(), "builder", 0.1);
            worker.task = "Encounter frozen interface".into();
            let id = grant.dispatch(worker).await.unwrap();
            assert_eq!(grant.charters()[0].1.issued_by, grant.id());
            assert!(
                work.fleet()
                    .patch(
                        id,
                        AgentPatch {
                            max_budget_usd: Some(0.2),
                            ..Default::default()
                        }
                    )
                    .is_err()
            );
            let (_, read) = grant.collect(id).await.unwrap();
            assert_eq!(work.phase(), WorkPhase::ChangeControl);
            let change =
                serde_json::from_value(read.output.unwrap()["change_request"].clone()).unwrap();
            changes
                .request_change(grant.worker_origin(id).unwrap(), change)
                .await
                .unwrap();
            let records = changes.changes();
            assert_eq!(records[0].status, ChangeStatus::PendingMaster);
            assert_eq!(
                records[0].origin,
                ChangeOrigin::Worker {
                    agent: id,
                    sub_pm: Some(grant.id().into())
                }
            );
            assert!(changes.has_pending_change());
            let approved = changes
                .approve_change("change-1", ChangeApproval::MasterPm)
                .unwrap();
            assert_eq!(
                approved.status,
                ChangeStatus::Approved {
                    revision: PlanRevision(2)
                }
            );
            assert!(changes.fact("dependent").unwrap().starts_with("[STALE]"));
            assert_eq!(
                changes.fact("independent").as_deref(),
                Some("Build fixture exists")
            );
            assert!(
                grant
                    .prepare_package(
                        &uid,
                        changes.plan(),
                        package("stale", grant.id(), "scout", 0.1)
                    )
                    .is_err()
            );
            assert_eq!(
                changes.plan().interfaces["interface"].signature,
                "fn interface(owner: Option<Owner>)"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn sub_pm_dispatch_tracks_the_sum_of_worker_reservations() {
    LocalSet::new()
        .run_until(async {
            let (_temporary, work, _, authority) = fixture(WorkStrategy::Standard);
            let mut sub_pm = charter("sub-budget", "master-pm", "sub-pm");
            sub_pm.overrides.max_budget_usd = Some(0.25);
            let grant =
                SubPmGrant::issue(WorkUid("work-1".into()), &work, &authority, &sub_pm).unwrap();
            let first = grant
                .dispatch(package("first", grant.id(), "scout", 0.15))
                .await
                .unwrap();
            grant.collect(first).await.unwrap();
            let next = grant
                .dispatch(package("second", grant.id(), "scout", 0.15))
                .await;
            assert!(matches!(next, Err(WorkProjectError::Budget(_))));
            assert_eq!(work.fleet().audit().len(), 1);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_09_budget_changes_require_master_review_then_user_confirmation() {
    let (_temporary, work, _, authority) = fixture(WorkStrategy::Standard);
    let grant = SubPmGrant::issue(
        WorkUid("work-1".into()),
        &work,
        &authority,
        &charter("sub-1", "master-pm", "sub-pm"),
    )
    .unwrap();
    let mut changes = ChangeControl::for_project(&work, authority.rules.max_budget_usd).unwrap();
    let request = ChangeRequest {
        id: "budget-1".into(),
        plan_revision: PlanRevision(1),
        rationale: "Independent comparisons need another budget slot".into(),
        evidence_refs: vec!["estimate-1".into()],
        proposal: ChangeProposal::Budget { limit_usd: 1.5 },
    };
    let record = changes
        .request_change(ChangeOrigin::SubPm(grant.id().into()), request)
        .await
        .unwrap();
    assert_eq!(record.origin, ChangeOrigin::SubPm(grant.id().into()));
    let user = || ChangeApproval::User(ConfirmationRef("user-budget-confirmation".into()));
    assert!(changes.approve_change("budget-1", user()).is_err());
    let escalation = changes
        .approve_change("budget-1", ChangeApproval::MasterPm)
        .unwrap();
    assert!(escalation.master_reviewed);
    assert_eq!(escalation.status, ChangeStatus::PendingUser);
    assert_eq!(changes.budget_limit_usd(), 1.0);
    let approved = changes.approve_change("budget-1", user()).unwrap();
    assert_eq!(
        approved.status,
        ChangeStatus::Approved {
            revision: PlanRevision(2)
        }
    );
    assert_eq!(changes.budget_limit_usd(), 1.5);
}

struct IndependentSuite;

#[async_trait::async_trait(?Send)]
impl kiana_evals::work_d3::verifier::HostSuiteRunner for IndependentSuite {
    async fn run(
        &self,
        _: &kiana_evals::work_d3::workspace::MaterializedWorkspace,
        _: &kiana_evals::work_d3::workspace::TestSuiteManifest,
        _: &kiana_evals::work_d3::workspace::EnvironmentFingerprint,
        _: &tokio_util::sync::CancellationToken,
    ) -> Result<
        kiana_evals::work_d3::verifier::RawSuiteExecution,
        kiana_evals::work_d3::VerifierError,
    > {
        use kiana_evals::work_d3::verifier::{RawSuiteExecution, SuiteExitClassification};
        Ok(RawSuiteExecution {
            exit_code: Some(0),
            exit_classification: SuiteExitClassification::Exited,
            observed_check_ids: vec!["ac-1".into()],
            stdout_stderr_log: b"independent ownership check passed".to_vec(),
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn maw_11_submission_only_closes_after_independent_frozen_acceptance() {
    use kiana_evals::work_d3::verifier::{IndependentHostVerifier, VerificationInputs};
    use kiana_evals::work_d3::workspace::{
        EnvironmentFingerprint, FrozenManifest, TestSuiteManifest, baseline_digest,
    };
    use kiana_evals::work_d3::{
        CompositeRevision, FrozenSpecDigest, VerificationRequest, VerifierProfileDigest,
    };
    use kiana_evals::work_pm_v2::sub_pm::CompositeVerificationState;
    use kiana_session::work_d0::types::{CandidateRevision, WorkRevision};
    use tokio_util::sync::CancellationToken;

    let (temporary, work, _, _) = fixture(WorkStrategy::Standard);
    let base = BTreeMap::new();
    let blobs = BTreeMap::new();
    let candidate = FrozenManifest::new(BTreeMap::new()).unwrap();
    let mut acceptance = CandidateAcceptance::new(WorkUid("work-1".into()), &work);
    let spec = acceptance.verification_spec().unwrap();
    let suite = TestSuiteManifest::new(
        BTreeMap::new(),
        vec!["ac-1".into()],
        vec!["trusted-fixture".into()],
    )
    .unwrap();
    let profile = VerifierProfileDigest::from_bytes(b"read-only ownership verifier");
    let environment = EnvironmentFingerprint::new("test", "test", "fixtures", BTreeMap::new());
    let cancel = CancellationToken::new();
    let request = VerificationRequest {
        work: WorkUid("work-1".into()),
        candidate: CandidateRevision("candidate-1".into()),
        artifacts: candidate.digest.clone(),
        spec: spec.digest.clone(),
        intent: spec.intent,
        base: baseline_digest(&base, &cancel).unwrap(),
        suite: suite.digest.clone(),
        profile: profile.clone(),
        environment: environment.digest.clone(),
    };
    let composite = CompositeRevision {
        work: request.work.clone(),
        revision: request.candidate.clone(),
        component_revisions: vec![],
        base: request.base.clone(),
        merged_tree: request.artifacts.clone(),
        intent: request.intent,
        spec: request.spec.clone(),
    };
    let changed_spec = FrozenSpecDigest::from_bytes(b"unapproved replacement");
    assert!(
        acceptance
            .submit_candidate(
                CompositeRevision {
                    spec: changed_spec.clone(),
                    ..composite.clone()
                },
                VerificationRequest {
                    spec: changed_spec,
                    ..request.clone()
                },
                WorkRevision::ZERO,
            )
            .is_err()
    );
    acceptance
        .submit_candidate(composite, request.clone(), WorkRevision::ZERO)
        .unwrap();
    assert_eq!(acceptance.phase(), CandidatePhase::Submitted);

    let verifier = IndependentHostVerifier::new(
        VerificationInputs {
            base_files: &base,
            candidate: &candidate,
            candidate_blobs: &blobs,
            spec: &spec,
            suite: &suite,
            test_blobs: &blobs,
            profile: &profile,
            environment: &environment,
            work_root: temporary.path(),
        },
        &IndependentSuite,
    );
    let result = acceptance
        .verify_submitted(&verifier, request, &cancel)
        .await
        .unwrap();
    assert!(matches!(result, CompositeVerificationState::Passed { .. }));
    assert_eq!(acceptance.phase(), CandidatePhase::Accepted);
}

fn alternatives(budget: f64) -> Vec<Exploration> {
    (1..=2)
        .map(|index| Exploration {
            hypothesis: format!("option {index}"),
            falsification: format!("failure condition {index}"),
            package: package(&format!("option-{index}"), "master-pm", "builder", budget),
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn maw_04_ultra_work_fans_out_isolated_builders_then_cross_checks_at_eighty_percent() {
    LocalSet::new()
        .run_until(async {
            let (temporary, work, executor, _) = fixture(WorkStrategy::UltraWork);
            let reviewer = package("review", "master-pm", "reviewer", 0.2);
            let over_cap = explore(&work, alternatives(0.5), reviewer.clone())
                .await
                .unwrap_err();
            assert!(matches!(over_cap, WorkProjectError::Budget(_)));
            assert!(work.fleet().audit().is_empty());

            let result = explore(&work, alternatives(0.3), reviewer).await.unwrap();
            assert_eq!(result.explorations.len(), 2);
            let mut trees = BTreeSet::new();
            for alternative in &result.explorations {
                assert_eq!(alternative.agent.status, AgentStatus::Completed);
                assert!(trees.insert(alternative.agent.worktree.as_ref().unwrap()));
            }
            let source = temporary.path().join("source/src/owned.txt");
            assert_eq!(std::fs::read_to_string(source).unwrap(), "before");
            {
                let log = executor.0.borrow();
                let (reviewer_id, reviewer) = log.last().unwrap();
                assert_eq!(result.reviewer, Some(*reviewer_id));
                assert_eq!(reviewer.permission_mode, PermissionMode::ReadOnly);
                assert!(reviewer.write_scope.is_empty());
                assert!(!reviewer.tools.contains(&"write".to_owned()));
            }
            assert!(result.decision.unwrap().preferred_agent.is_some());
            assert_eq!(work.phase(), WorkPhase::Executing);
            let budget = work.budget().unwrap();
            assert!(budget.warning);
            assert!(budget.spent_usd < 1.0);

            assert!(matches!(
                work.dispatch(
                    WorkActor::MasterPm,
                    package("over-budget", "master-pm", "scout", 0.21),
                )
                .await,
                Err(WorkProjectError::Budget(_))
            ));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_11_standard_work_runs_one_proposal_and_agent_mode_cannot_enable_ultra_work() {
    assert_eq!(
        strategy_for_mode(PromptMode::AgentPrecision, WorkStrategy::UltraWork),
        WorkStrategy::Standard
    );
    LocalSet::new()
        .run_until(async {
            let (_temporary, work, executor, _) = fixture(WorkStrategy::Standard);
            let result = explore(
                &work,
                alternatives(0.1),
                package("review", "master-pm", "reviewer", 0.1),
            )
            .await
            .unwrap();
            assert_eq!(result.explorations.len(), 1);
            assert!(result.reviewer.is_none());
            assert!(result.decision.is_none());
            assert_eq!(executor.0.borrow().len(), 1);
            assert_eq!(work.fleet().audit().len(), 1);
        })
        .await;
}
