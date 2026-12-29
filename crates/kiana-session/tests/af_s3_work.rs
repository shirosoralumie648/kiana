use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_policy::PermissionMode;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentConfiguration, AgentId, Fleet, FleetAuthority, FleetContext, FleetError, FleetExecutor,
    FleetProgress, FleetRead, FleetReceipt,
};
use kiana_session::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterDeliverable, RoleCharterOverrides,
};
use kiana_session::subagent::{CanonicalToolId, IsolationOptions, ToolPermissionSet};
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::types::{ClauseId, ConfirmationRef, PlanRevision, WorkUid};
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

fn fixture(strategy: WorkStrategy) -> (tempfile::TempDir, WorkProject, Rc<RecordingExecutor>) {
    fixture_with_executor(strategy, Rc::new(RecordingExecutor::default()))
}

fn fixture_with_executor<T: FleetExecutor + 'static>(
    strategy: WorkStrategy,
    executor: Rc<T>,
) -> (tempfile::TempDir, WorkProject, Rc<T>) {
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
        authority,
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
    (temporary, work, executor)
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
async fn maw_04_governed_workflow_compares_hypotheses_only_with_complete_metadata() {
    LocalSet::new().run_until(async {
        let (temporary, work, executor) = fixture(WorkStrategy::UltraWork);
        let request = |complete: bool| {
            let mut second = json!({"hypothesis": "Two owners"});
            if complete {
                second["falsification"] = json!("Find a transfer with two live owners");
            }
            WorkWorkflowRequest {
                definition: WorkflowDefinition::from_value(json!({
                    "schema_version": 1,
                    "id": "compare",
                    "entry": "compare",
                    "nodes": [{
                        "id": "compare",
                        "type": "fleet",
                        "aggregate": "all",
                        "fan_out": [
                            {
                                "role": "builder",
                                "write_scope": ["src/owned.txt"],
                                "inputs": {
                                    "hypothesis": "One owner",
                                    "falsification": "Find a transfer with no owner"
                                }
                            },
                            {
                                "role": "builder",
                                "write_scope": ["src/owned.txt"],
                                "inputs": second,
                            }
                        ]
                    }]
                })).unwrap(),
                run_id: format!("comparison-{complete}"),
                inputs: json!({}),
                checkpoints: WorkflowCheckpointStore::new(temporary.path().join("runs")),
                packages: vec![
                    package("builder", "master-pm", "builder", 0.25),
                    package("reviewer", "master-pm", "reviewer", 0.2),
                ],
            }
        };
        let invalid = work.start_workflow(WorkActor::MasterPm, request(false)).unwrap();
        assert!(matches!(invalid.run_until_blocked().await.unwrap(), WorkflowStatus::Failed { message, .. } if message.contains("falsification")));
        assert!(work.fleet().audit().is_empty());
        let valid = work.start_workflow(WorkActor::MasterPm, request(true)).unwrap();
        assert!(matches!(valid.run_until_blocked().await.unwrap(), WorkflowStatus::Finished { outcome: Outcome::Passed, .. }));
        assert_eq!(executor.0.borrow().len(), 3);
        let reviewer = executor.0.borrow().last().unwrap().0;
        let decision = work.fleet().read(reviewer).unwrap().output.unwrap();
        assert_eq!(decision["falsified_hypotheses"], json!(["Two owners"]));
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_04_work_handoff_reserves_and_tracks_a_second_budget() {
    LocalSet::new()
        .run_until(async {
            let (_temporary, work, _) = fixture(WorkStrategy::Standard);
            let first = work
                .dispatch(
                    WorkActor::MasterPm,
                    package("predecessor", "master-pm", "builder", 0.55),
                )
                .await
                .unwrap();
            let (before, _) = work.collect(WorkActor::MasterPm, first).await.unwrap();
            assert!(matches!(
                work.handoff(
                    WorkActor::MasterPm,
                    first,
                    package("over-budget", "master-pm", "builder", 0.5),
                )
                .await,
                Err(WorkProjectError::Budget(_))
            ));
            let successor = work
                .handoff(
                    WorkActor::MasterPm,
                    first,
                    package("successor", "master-pm", "builder", 0.3),
                )
                .await
                .unwrap();
            let (after, _) = work.collect(WorkActor::MasterPm, successor).await.unwrap();
            assert_eq!(before.worktree, after.worktree);
            assert!(work.owns_agent(first));
            assert!(work.owns_agent(successor));
            assert!(work.budget().unwrap().warning);
            assert!(
                work.agent_charters()
                    .iter()
                    .any(|(id, charter)| { *id == successor && charter.charter_id == "successor" })
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn worker_change_request_blocks_new_dispatch_and_is_idempotent() {
    LocalSet::new()
        .run_until(async {
            let (_temporary, work, _) = fixture(WorkStrategy::Standard);
            let mut worker = package("blocked", "master-pm", "builder", 0.1);
            worker.task = "Encounter frozen interface".into();
            let id = work.dispatch(WorkActor::MasterPm, worker).await.unwrap();
            for _ in 0..2 {
                work.collect(WorkActor::MasterPm, id).await.unwrap();
                assert_eq!(work.phase(), WorkPhase::ChangeControl);
            }
            assert!(matches!(
                work.dispatch(
                    WorkActor::MasterPm,
                    package("blocked-again", "master-pm", "scout", 0.1)
                )
                .await,
                Err(WorkProjectError::Blocked(_))
            ));
        })
        .await;
}

struct WaitingMembers {
    started: tokio::sync::mpsc::UnboundedSender<(String, AgentId)>,
    release_long: tokio::sync::Notify,
}

impl FleetExecutor for WaitingMembers {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>> {
        Box::pin(async move {
            let role = context.configuration().role;
            self.started
                .send((role.clone(), context.agent_id()))
                .unwrap();
            if role == "builder" {
                context.cancel_token().cancelled().await;
            } else {
                self.release_long.notified().await;
            }
            Ok(FleetRead::default())
        })
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn governed_fleet_cancels_a_timed_out_member_while_its_peer_is_still_running() {
    use kiana_session::fleet::AgentStatus;
    use std::time::Duration;

    LocalSet::new().run_until(async {
        let (started, mut members) = tokio::sync::mpsc::unbounded_channel();
        let executor = Rc::new(WaitingMembers { started, release_long: Default::default() });
        let (temporary, work, executor) = fixture_with_executor(WorkStrategy::Standard, executor);
        let definition = WorkflowDefinition::from_yaml(r#"
schema_version: 1
id: bounded-fanout
entry: gather
nodes:
  - id: gather
    type: fleet
    aggregate: all
    fan_out:
      - {role: builder, write_scope: [src/owned.txt], timeout_ms: 10, retries: 1}
      - {role: reviewer}
"#).unwrap();
        let run = work.start_workflow(WorkActor::MasterPm, WorkWorkflowRequest {
            definition,
            run_id: "bounded-fanout".into(),
            inputs: json!({}),
            checkpoints: WorkflowCheckpointStore::new(temporary.path().join("runs")),
            packages: vec![
                package("builder", "master-pm", "builder", 0.25),
                package("reviewer", "master-pm", "reviewer", 0.2),
            ],
        }).unwrap();
        let fleet = work.fleet();
        let (status, ()) = tokio::join!(run.run_until_blocked(), async {
            let (first_role, first) = members.recv().await.unwrap();
            let (_, second) = members.recv().await.unwrap();
            let (short, long) = if first_role == "builder" {(first, second)} else {(second, first)};
            let short = tokio::time::timeout(Duration::from_secs(1), fleet.wait(short))
                .await.unwrap().unwrap();
            assert_eq!(short.status, AgentStatus::Cancelled);
            assert_eq!(fleet.inspect(long).unwrap().status, AgentStatus::Running);
            executor.release_long.notify_one();
        });
        assert!(matches!(status.unwrap(), WorkflowStatus::Failed { message, .. } if message.contains("10 ms timeout")));
        assert_eq!(fleet.list().len(), 2);
    }).await;
}
