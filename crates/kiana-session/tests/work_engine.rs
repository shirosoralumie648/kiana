mod common;

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::utils::transcript::get_current_system_message;
use kiana_resources::system_prompt::PromptMode;
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::fleet::SpawnRequest;
use kiana_session::panel_commands::execute_work;
use kiana_session::work_engine::WorkEngineError;
use kiana_session::workflow::{GateDecision, WorkflowStatus};
use kiana_session_core::messages::convert_to_llm;
use serde_json::json;

#[tokio::test]
async fn focus_switches_the_prompt_and_filters_the_work_on_unfocus() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(ContinuityOptions {
                execution: false,
                checkpoints: false,
                background: false,
                ..ContinuityOptions::new(state.path())
            }),
            ..Default::default()
        })
        .await;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = requests.clone();
        harness
            .agent
            .set_transform_context(Some(Arc::new(move |messages, _| {
                sink.lock().unwrap().push(messages.clone());
                Box::pin(async move { messages })
            })));
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message("Work logged", Default::default())),
            FauxResponseStep::Message(faux_assistant_message("Chat logged", Default::default())),
        ]);
        let session = &harness.session;
        let engine = session.work_engine();
        let work = engine
            .create("Repair private-objective", vec!["verify output".into()])
            .await
            .unwrap();
        assert_eq!(engine.prompt_mode(), PromptMode::AgentPrecision);
        let command = format!("focus {}", work.work_id.0);
        assert_eq!(
            execute_work(session, &command).await.unwrap(),
            format!("Active work: {}", work.work_id.0)
        );
        assert_eq!(engine.prompt_mode(), PromptMode::WorkMasterPm);
        session
            .prompt("private-work-turn".into(), PromptOptions::default())
            .await
            .unwrap();
        engine.unfocus().unwrap();
        assert_eq!(engine.prompt_mode(), PromptMode::AgentPrecision);
        session
            .prompt("ordinary-chat-turn".into(), PromptOptions::default())
            .await
            .unwrap();

        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            let work_request = common::json_text(&requests[0]).unwrap();
            let chat_request = common::json_text(&requests[1]).unwrap();
            assert!(mode_contract(&requests[0]).contains("Work Mode (Master PM)"));
            assert!(work_request.contains("private-objective"));
            assert!(work_request.contains("verify output"));
            assert!(mode_contract(&requests[1]).contains("Agent Mode (Precision Execution)"));
            assert!(!chat_request.contains("private-objective"));
            assert!(!chat_request.contains("private-work-turn"));
        }

        session.set_work_legacy(true);
        engine.focus(work.work_id).await.unwrap();
        assert_eq!(engine.prompt_mode(), PromptMode::WorkMasterPm);
        engine.unfocus().unwrap();
        assert_eq!(engine.prompt_mode(), PromptMode::AgentPrecision);
        let branch = session.session_manager().get_branch(None);
        assert!(kiana_session::work_context::legacy_mode_from_entries(
            &branch
        ));
        harness.cleanup();
    })
    .await;
}

fn mode_contract(request: &[AgentMessage]) -> String {
    let messages = convert_to_llm(request);
    let mut sections = get_current_system_message(&messages)
        .unwrap()
        .sections
        .unwrap();
    sections.shift_remove("mode_contract").flatten().unwrap()
}

#[tokio::test]
async fn saved_workflow_resumes_after_definition_removal_and_cancels_durably() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let engine = harness.session.work_engine();
        let directory = harness.temp_dir.path().join(".kiana/workflows");
        std::fs::create_dir_all(&directory).unwrap();
        let definition = directory.join("release.yaml");
        std::fs::write(&definition, r#"
schema_version: 1
id: release
entry: review
nodes:
  - {id: review, type: human_gate, next: signoff}
  - {id: signoff, type: human_gate, end: passed}
"#).unwrap();
        let fleet = engine.fleet().unwrap();
        let run = engine.start_workflow(
            &fleet, engine.workflow_definition("release").unwrap(), "release-1", json!({}),
        ).unwrap();
        assert!(matches!(engine.advance_workflow(&run).await.unwrap(), WorkflowStatus::AwaitingHuman(gate) if gate.node_id == "review"));
        run.decide_gate(GateDecision::Approve { output: Some(json!({"reviewed": true})) }).unwrap();
        drop(run);

        std::fs::remove_file(definition).unwrap();
        let engine = harness.session.work_engine();
        assert!(engine.workflow_ids().unwrap().is_empty());
        assert_eq!(engine.workflow_runs().unwrap(), ["release-1"]);
        assert!(matches!(engine.workflow_status("release").unwrap(), WorkflowStatus::AwaitingHuman(gate) if gate.node_id == "signoff"));
        let run = engine.resume_workflow(&fleet, "release-1").unwrap();
        assert!(run.checkpoint("review").unwrap().is_some());
        engine.cancel_workflow("release-1").unwrap();
        assert!(run.cancellation_token().is_cancelled());
        drop(run);
        assert!(matches!(engine.workflow_status("release-1").unwrap(), WorkflowStatus::Failed { message, .. } if message.contains("cancelled")));
        assert!(matches!(engine.resume_workflow(&fleet, "release-1"), Err(WorkEngineError::State(_))));
        assert!(matches!(engine.cancel_workflow("absent"), Err(WorkEngineError::NotFound(_))));
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn role_selection_uses_a_validated_default_for_the_matching_dispatch() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let engine = harness.session.work_engine();
        assert!(engine.active_charter().unwrap().is_none());
        let selected = engine.set_active_charter("scout").unwrap();
        assert_eq!(selected.charter.base_template, "scout");
        assert_eq!(selected.charter.overrides, Default::default());
        assert_eq!(
            harness.session.work_engine().active_charter().unwrap(),
            Some(selected.clone())
        );

        let mut matching = SpawnRequest::new("scout", "Inspect the current test fixtures");
        engine.prepare_dispatch(&mut matching).unwrap();
        assert_eq!(matching.charter, Some(selected.charter));
        let mut other = SpawnRequest::new("builder", "Summarize the implementation");
        engine.prepare_dispatch(&mut other).unwrap();
        assert!(other.charter.is_none());
        assert!(engine.set_active_charter("master-pm").is_err());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn uid_only_focus_and_run_controls_use_the_current_ledger_and_runtime() {
    use kiana_session::subagent::RunId;
    use kiana_session::work_d0::control::WorkControlChange;
    use kiana_session::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest};
    use kiana_session::work_d0::{CommitError, ConversationId, WorkRevision, WorkUid};
    use kiana_session_core::work_protocol::commands::WorkCommand;
    use tokio_util::sync::CancellationToken;

    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(ContinuityOptions::new(state.path())),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let owner = ConversationId(session.session_id());
        let uid = WorkUid("123".into());
        let ledger =
            DurableWorkLedgerV3::new(session.durable_work_store().unwrap().root(), &owner.0);
        let request = |expected| LedgerRequest {
            work_uid: uid.clone(),
            caller: owner.clone(),
            expected,
        };
        let created = ledger
            .commit_async(
                WorkRevision::ZERO,
                LedgerChange::CreateWork {
                    request: request(WorkRevision::ZERO),
                    owner: owner.clone(),
                    detached: false,
                },
            )
            .await
            .unwrap();
        let run = RunId::new("uid-run");
        ledger
            .commit_async(
                created.revision,
                LedgerChange::BeginTopLevelRun {
                    request: request(created.revision),
                    run_id: run.clone(),
                },
            )
            .await
            .unwrap();
        let engine = session.work_engine();
        let initial = engine.status_uid(&uid).await.unwrap();
        assert!(initial.legacy.is_none());
        assert_eq!(engine.list_records().await.unwrap().len(), 1);
        assert_eq!(
            execute_work(session, "focus 123").await.unwrap(),
            "Active work: 123"
        );
        assert_eq!(engine.active_work_uid().await.unwrap().as_ref(), Some(&uid));
        assert_eq!(engine.prompt_mode(), PromptMode::WorkMasterPm);

        let cancel = CancellationToken::new();
        let runtime = engine
            .register_run_runtime(&uid, &run, cancel.clone())
            .await
            .unwrap();
        runtime.attach_worker(harness.agent.downgrade());
        let control = |command, payload| WorkControlChange {
            command,
            payload,
            actor: "tester".into(),
            at_ms: 1,
            command_id: format!("control-{command:?}"),
            submission: None,
        };
        let paused = engine
            .apply_control_record(&initial, control(WorkCommand::RunPause, json!({})))
            .await
            .unwrap();
        assert!(runtime.is_paused());
        assert!(matches!(
            engine
                .apply_control_record(&initial, control(WorkCommand::RunCancel, json!({})))
                .await,
            Err(CommitError::RevisionConflict { .. })
        ));
        assert!(!cancel.is_cancelled());
        let resumed = engine
            .apply_control_record(&paused, control(WorkCommand::RunResume, json!({})))
            .await
            .unwrap();
        assert!(!runtime.is_paused());
        let steered = engine
            .apply_control_record(
                &resumed,
                control(
                    WorkCommand::RunSteer,
                    json!({"text": "use the expected scope"}),
                ),
            )
            .await
            .unwrap();
        assert!(
            common::json_text(&harness.agent.peek_queued_messages())
                .unwrap()
                .contains("use the expected scope")
        );
        engine
            .apply_control_record(&steered, control(WorkCommand::RunCancel, json!({})))
            .await
            .unwrap();
        assert!(cancel.is_cancelled());
        harness.agent.clear_steering_queue();

        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = requests.clone();
        harness
            .agent
            .set_transform_context(Some(Arc::new(move |messages, _| {
                sink.lock().unwrap().push(messages.clone());
                Box::pin(async move { messages })
            })));
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message("Work logged", Default::default())),
            FauxResponseStep::Message(faux_assistant_message("Chat logged", Default::default())),
        ]);
        session
            .prompt("uid-private-turn".into(), PromptOptions::default())
            .await
            .unwrap();
        engine.unfocus().unwrap();
        assert!(engine.active_work_uid().await.unwrap().is_none());
        assert_eq!(engine.prompt_mode(), PromptMode::AgentPrecision);
        session
            .prompt("ordinary-turn".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(
            !common::json_text(&requests.lock().unwrap()[1])
                .unwrap()
                .contains("uid-private-turn")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn fleets_lease_and_restore_tasks_by_session_in_the_same_workspace() {
    use kiana_session::fleet::TaskSpec;
    use kiana_session_core::session_manager::SessionManager;

    common::run(async {
        let first = common::create_harness(common::HarnessOptions::default()).await;
        let workspace = first.session.session_manager();
        let second = common::create_harness(common::HarnessOptions {
            session_manager: Some(
                SessionManager::in_memory(workspace.get_cwd(), None, None).unwrap(),
            ),
            settings_manager: Some(first.settings_manager.clone()),
            ..Default::default()
        })
        .await;
        assert_ne!(first.session.session_id(), second.session.session_id());
        let first_engine = first.session.work_engine();
        let first_fleet = first_engine.fleet().unwrap();
        first_fleet
            .tasks()
            .create(TaskSpec {
                id: "first-task".into(),
                description: "Owned by the first session".into(),
                depends_on: Vec::new(),
                write_scope: Vec::new(),
            })
            .unwrap();
        let second_fleet = second.session.work_engine().fleet().unwrap();
        assert!(second_fleet.tasks().list().is_empty());
        drop(first_fleet);
        assert_eq!(
            first_engine.fleet().unwrap().tasks().list()[0].spec.id,
            "first-task"
        );
        second.cleanup();
        first.cleanup();
    })
    .await;
}

struct RecordingFleet(std::cell::RefCell<Vec<Option<String>>>);

impl kiana_session::fleet::FleetExecutor for RecordingFleet {
    fn run(
        &self,
        context: kiana_session::fleet::FleetContext,
    ) -> futures::future::LocalBoxFuture<
        '_,
        Result<kiana_session::fleet::FleetRead, kiana_session::fleet::FleetError>,
    > {
        Box::pin(async move {
            self.0
                .borrow_mut()
                .push(context.configuration().charter_prompt);
            context.report(kiana_session::fleet::FleetProgress {
                added_cost_usd: 0.1,
                ..Default::default()
            })?;
            Ok(kiana_session::fleet::FleetRead {
                output: Some(json!({})),
                ..Default::default()
            })
        })
    }
}

fn recorded_fleet(
    engine: &kiana_session::work_engine::WorkEngine,
    harness: &common::Harness,
) -> (kiana_session::fleet::Fleet, std::rc::Rc<RecordingFleet>) {
    use kiana_session::fleet::{Fleet, registry::RoleRegistry};
    let recorder = std::rc::Rc::new(RecordingFleet(Default::default()));
    let root = harness.temp_dir.path();
    let roles = RoleRegistry::new(root, root.join("user-roles"), true);
    (
        Fleet::new(roles, root, engine.authority(), recorder.clone()),
        recorder,
    )
}

#[tokio::test]
async fn workflow_applies_the_selected_charter_when_starting_and_resuming() {
    use kiana_session::workflow::WorkflowDefinition;

    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let engine = harness.session.work_engine();
        let (fleet, recorder) = recorded_fleet(&engine, &harness);
        let mut charter = engine.set_active_charter("scout").unwrap().charter;
        charter.mission = "Inspect the current charter directive".into();
        engine.set_charter(charter).unwrap();
        let definition = WorkflowDefinition::from_yaml(
            r#"
schema_version: 1
id: charter-runs
entry: first
nodes:
  - {id: first, type: agent, role: scout, prompt: Inspect, next: gate}
  - {id: gate, type: human_gate, next: second}
  - {id: second, type: agent, role: scout, prompt: Reinspect, end: passed}
"#,
        )
        .unwrap();
        let run = engine
            .start_workflow(&fleet, definition, "selected-charter", json!({}))
            .unwrap();
        assert!(matches!(
            engine.advance_workflow(&run).await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        run.decide_gate(GateDecision::Approve { output: None })
            .unwrap();
        drop(run);
        let resumed = engine.resume_workflow(&fleet, "selected-charter").unwrap();
        assert!(matches!(
            engine.advance_workflow(&resumed).await.unwrap(),
            WorkflowStatus::Finished { .. }
        ));
        let prompts = recorder.0.borrow();
        assert_eq!(prompts.len(), 2);
        assert!(prompts.iter().all(|prompt| {
            prompt
                .as_deref()
                .unwrap()
                .contains("Inspect the current charter directive")
        }));
        harness.cleanup();
    })
    .await;
}

fn test_project(
    engine: &kiana_session::work_engine::WorkEngine,
    fleet: kiana_session::fleet::Fleet,
    uid: kiana_session::work_d0::WorkUid,
) -> kiana_session::work_pm_v2::WorkProject {
    use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
    use kiana_session::work_d0::types::{ClauseId, ConfirmationRef};
    use kiana_session::work_pm_v2::{EarsAcceptance, FrozenInterface, WorkInitiation, WorkProject};

    let id = ClauseId("test-acceptance".into());
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef("confirmed".into()),
        edit: IntentEdit::Add {
            clause: VersionedClause::Clause {
                id: id.clone(),
                text: "Check the saved project".into(),
            },
        },
    })
    .unwrap();
    let mut authority = engine.authority();
    authority
        .rules
        .verification_checks
        .insert(id.as_str().into());
    let project = WorkProject::new(
        fleet,
        authority,
        WorkInitiation {
            work: uid,
            goal,
            acceptance: vec![EarsAcceptance {
                id,
                statement: "When reopened the host shall restore the project".into(),
            }],
            max_budget_usd: 1.0,
            strategy: Default::default(),
        },
    )
    .unwrap();
    project
        .freeze_plan(
            [(
                "interface".into(),
                FrozenInterface {
                    signature: "fn interface()".into(),
                    protected_paths: vec!["src/public.rs".into()],
                },
            )]
            .into(),
        )
        .unwrap();
    project
}

#[cfg(unix)]
#[tokio::test]
async fn governed_resume_preserves_the_plan_budget_and_pending_change() {
    use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
    use kiana_session::work_d0::types::{ConfirmationRef, PlanRevision, WorkUid};
    use kiana_session::work_pm_v2::{
        ChangeApproval, ChangeProposal, ChangeRequest, ChangeStatus, WorkActor, WorkPackage,
        WorkPhase, WorkWorkflowRequest,
    };
    use kiana_session::workflow::WorkflowDefinition;

    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness
            .session
            .set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Allow)]);
        let engine = harness.session.work_engine();
        let (fleet, _) = recorded_fleet(&engine, &harness);
        let project = test_project(&engine, fleet.clone(), WorkUid("governed".into()));
        let frozen = project.plan().unwrap();
        let run = engine
            .start_governed_workflow(
                &project,
                WorkWorkflowRequest {
                    definition: WorkflowDefinition::from_yaml(
                        r#"
schema_version: 1
id: governed-resume
entry: gate
nodes:
  - {id: gate, type: human_gate, next: check}
  - {id: check, type: command, argv: [printf, scope-checked], end: passed}
"#,
                    )
                    .unwrap(),
                    run_id: "governed-run".into(),
                    inputs: json!({}),
                    checkpoints: engine.workflow_checkpoints().unwrap(),
                    packages: Vec::new(),
                },
            )
            .unwrap();
        assert!(matches!(
            engine.advance_workflow(&run).await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        run.decide_gate(GateDecision::Approve { output: None })
            .unwrap();
        let charter = engine.set_active_charter("scout").unwrap().charter;
        let agent = project
            .dispatch(
                WorkActor::MasterPm,
                WorkPackage {
                    charter,
                    task: "Inspect retained governance state".into(),
                    max_budget_usd: 0.25,
                    isolation: None,
                },
            )
            .await
            .unwrap();
        project.collect(WorkActor::MasterPm, agent).await.unwrap();
        let budget = project.budget().unwrap();
        assert_eq!(budget.spent_usd, 0.1);
        assert_eq!(budget.reserved_usd, 0.15);
        let proposal = ChangeRequest {
            id: "budget-change".into(),
            plan_revision: PlanRevision(1),
            rationale: "Check cap review".into(),
            evidence_refs: vec!["fleet-receipt".into()],
            proposal: ChangeProposal::Budget { limit_usd: 0.8 },
        };
        project
            .request_change(WorkActor::MasterPm, proposal)
            .unwrap();
        let approval = ConfirmationRef("confirmed-budget".into());
        assert!(
            engine
                .approve_change(
                    &fleet,
                    "governed-run",
                    "budget-change",
                    ChangeApproval::User(approval.clone())
                )
                .is_err()
        );
        assert_eq!(
            engine
                .approve_change(
                    &fleet,
                    "governed-run",
                    "budget-change",
                    ChangeApproval::MasterPm
                )
                .unwrap()
                .status,
            ChangeStatus::PendingUser
        );
        drop(run);
        drop(project);

        let restored = engine
            .restore_governed_project(&fleet, "governed-run")
            .unwrap();
        assert_eq!(restored.plan().unwrap(), frozen);
        assert_eq!(restored.budget().unwrap(), budget);
        assert_eq!(restored.phase(), WorkPhase::ChangeControl);
        assert_eq!(
            engine.pending_changes(&fleet, "governed-run").unwrap()[0].status,
            ChangeStatus::PendingUser
        );
        engine
            .reject_change(
                &fleet,
                "governed-run",
                "budget-change",
                ChangeApproval::User(approval),
            )
            .unwrap();
        assert!(restored.pending_changes().is_empty());
        assert_eq!(restored.phase(), WorkPhase::Executing);
        drop(restored);

        let resumed = engine.resume_workflow(&fleet, "governed-run").unwrap();
        assert!(matches!(
            engine.advance_workflow(&resumed).await.unwrap(),
            WorkflowStatus::Finished { .. }
        ));
        let command = resumed.checkpoint("check").unwrap().unwrap();
        assert_eq!(command.artifact["output"]["stdout"], "scope-checked");
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn governed_workflow_commands_use_the_sessions_bash_permission_gate() {
    use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
    use kiana_session::work_d0::WorkUid;
    use kiana_session::work_pm_v2::WorkWorkflowRequest;
    use kiana_session::workflow::WorkflowDefinition;

    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness
            .session
            .set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Deny)]);
        let engine = harness.session.work_engine();
        let fleet = engine.fleet().unwrap();
        let project = test_project(&engine, fleet, WorkUid("governed-deny".into()));
        let run = engine
            .start_governed_workflow(
                &project,
                WorkWorkflowRequest {
                    definition: WorkflowDefinition::from_yaml(
                        r#"
schema_version: 1
id: governed-deny
entry: check
nodes:
  - {id: check, type: command, argv: [touch, forbidden-marker], end: passed}
"#,
                    )
                    .unwrap(),
                    run_id: "governed-denied".into(),
                    inputs: json!({}),
                    checkpoints: engine.workflow_checkpoints().unwrap(),
                    packages: Vec::new(),
                },
            )
            .unwrap();
        let status = engine.advance_workflow(&run).await.unwrap();
        assert!(matches!(status, WorkflowStatus::Failed { node_id, .. } if node_id == "check"));
        assert!(!harness.temp_dir.path().join("forbidden-marker").exists());
        harness.cleanup();
    })
    .await;
}
