use crate::common;
#[path = "work_engine/context_edits.rs"]
mod context_edits;
#[path = "work_engine/home_context.rs"]
mod home_context;
#[path = "work_engine/pm.rs"]
mod pm;
#[path = "work_engine/portfolio.rs"]
mod portfolio;
#[cfg(unix)]
#[path = "work_engine/receipts.rs"]
mod receipts;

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
            .create_with_contract(
                "Repair private-objective",
                vec!["verify output".into()],
                Vec::new(),
                vec!["never erase <tag>".into()],
            )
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
            assert!(work_request.contains("never erase &lt;tag&gt;"));
            assert!(!chat_request.contains("never erase"));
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
async fn personal_home_keeps_its_own_conversation_and_does_not_require_an_empty_work() {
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
        harness.set_responses(
            (0..6)
                .map(|_| {
                    FauxResponseStep::Message(faux_assistant_message("ok", Default::default()))
                })
                .collect(),
        );
        let session = &harness.session;
        let engine = session.work_engine();
        session
            .prompt("before-first-marker".into(), Default::default())
            .await
            .unwrap();
        engine.open_pm_home().unwrap();
        assert!(session.on_pm_home());
        assert_eq!(engine.prompt_mode(), PromptMode::WorkMasterPm);
        assert_eq!(engine.active_work(), None);
        session
            .prompt("home-secret".into(), Default::default())
            .await
            .unwrap();
        assert!(engine.list().await.unwrap().is_empty());
        engine.switch_to_agents().unwrap();
        // 已经在 Agents 里再切一次（重新打开会话也走这里），记录不该变长。
        let written = session.session_manager().get_entries().len();
        engine.switch_to_agents().unwrap();
        assert_eq!(session.session_manager().get_entries().len(), written);
        session
            .prompt("agent-secret".into(), Default::default())
            .await
            .unwrap();
        execute_work(
            session,
            "create repair-portfolio --accept file:report exists",
        )
        .await
        .unwrap();
        assert_eq!(engine.active_work().unwrap().0, 1);
        assert!(!session.on_pm_home());
        session
            .prompt("worker-secret".into(), Default::default())
            .await
            .unwrap();
        execute_work(session, "home").await.unwrap();
        session
            .prompt("resume-home".into(), Default::default())
            .await
            .unwrap();
        engine.switch_to_agents().unwrap();
        session
            .prompt("resume-agent".into(), Default::default())
            .await
            .unwrap();
        {
            let raw = requests.lock().unwrap();
            assert_eq!(raw.len(), 6);
            let raw = &raw[1..];
            let rendered: Vec<_> = raw
                .iter()
                .map(|request| common::json_text(request).unwrap())
                .collect();
            assert!(!rendered[0].contains("before-first-marker"));
            assert!(rendered[1].contains("before-first-marker"));
            assert!(!rendered[2].contains("before-first-marker"));
            assert!(!rendered[1].contains("home-secret"));
            assert!(!rendered[2].contains("agent-secret"));
            assert!(!rendered[2].contains("home-secret"));
            assert!(rendered[3].contains("home-secret"));
            assert!(rendered[3].contains("repair-portfolio"));
            assert!(!rendered[3].contains("worker-secret"));
            assert!(!rendered[3].contains("agent-secret"));
            assert!(rendered[4].contains("agent-secret"));
            assert!(!rendered[4].contains("worker-secret"));
            assert!(!rendered[4].contains("home-secret"));
            assert!(mode_contract(&raw[4]).contains("Agent Mode (Precision Execution)"));
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn saved_workflow_resumes_after_definition_removal_and_cancels_durably() {
    use kiana_session::workflow::{GraphEdit, NodePatch};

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
  - {id: signoff, type: human_gate, next: verify}
  - {id: verify, type: agent, role: scout, prompt: Inspect, end: passed}
"#).unwrap();
        let fleet = engine.fleet().unwrap();
        let run = engine.start_workflow(
            &fleet, engine.workflow_definition("release").unwrap(), "release-1", json!({}),
        ).unwrap();
        assert!(matches!(engine.advance_workflow(&run).await.unwrap(), WorkflowStatus::AwaitingHuman(gate) if gate.node_id == "review"));
        let first = engine.workflow_snapshot("release-1").unwrap();
        let old_target = first.gate_target.unwrap();
        assert_eq!(old_target.node_id, "review");
        let revision = run.patch_live(&[GraphEdit::Update {
            node_id: "verify".into(),
            patch: NodePatch {
                model: Some("revised-model".into()),
                ..Default::default()
            },
        }]).unwrap();
        assert!(revision > first.graph_revision);
        assert!(run.decide_gate_at_async(&old_target, GateDecision::Approve { output: None }).await.is_err());
        run.decide_gate(GateDecision::Approve { output: Some(json!({"reviewed": true})) }).unwrap();
        drop(run);

        std::fs::remove_file(definition).unwrap();
        let engine = harness.session.work_engine();
        assert!(engine.workflow_ids().unwrap().is_empty());
        assert_eq!(engine.workflow_runs().unwrap(), ["release-1"]);
        assert!(matches!(engine.workflow_status("release").unwrap(), WorkflowStatus::AwaitingHuman(gate) if gate.node_id == "signoff"));
        let restored = engine.workflow_snapshot("release-1").unwrap();
        assert_eq!(restored.definition.id(), "release");
        assert_eq!(restored.graph_revision, revision);
        assert_eq!(restored.completed, ["review"]);
        assert_eq!(restored.definition.as_value()["nodes"][2]["model"], "revised-model");
        let gate = restored.gate_target.unwrap();
        assert_eq!(gate.node_id, "signoff");
        assert_eq!(gate.graph_revision, revision);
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
            common::json_text(&requests.lock().unwrap()[0])
                .unwrap()
                .contains("workUid: 123")
        );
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
        let workspace_dir = tempfile::tempdir().unwrap();
        let sessions_dir = tempfile::tempdir().unwrap();
        let cwd = workspace_dir.path().to_str().unwrap().to_owned();
        let sessions = sessions_dir.path().to_str().unwrap().to_owned();
        let first = common::create_harness(common::HarnessOptions {
            session_manager: Some(SessionManager::create(&cwd, Some(&sessions), None).unwrap()),
            ..Default::default()
        })
        .await;
        let second = common::create_harness(common::HarnessOptions {
            session_manager: Some(SessionManager::create(&cwd, Some(&sessions), None).unwrap()),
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

#[tokio::test]
async fn ephemeral_and_in_memory_sessions_write_zero_local_fleet_files() {
    use kiana_config::settings::SettingsManager;
    use kiana_session::fleet::TaskSpec;
    use kiana_session_core::session_manager::SessionManager;

    common::run(async {
        // 1. In-memory session must not create <agent_dir>/local-fleet files.
        let in_mem_agent = tempfile::tempdir().unwrap();
        let in_mem_ws = tempfile::tempdir().unwrap();
        let in_mem_cwd = in_mem_ws.path().to_str().unwrap().to_owned();
        let in_mem_settings =
            SettingsManager::create(&in_mem_cwd, in_mem_agent.path().to_str().unwrap());
        let in_mem = common::create_harness(common::HarnessOptions {
            session_manager: Some(SessionManager::in_memory(&in_mem_cwd, None, None).unwrap()),
            settings_manager: Some(in_mem_settings),
            ..Default::default()
        })
        .await;
        let local_fleet_dir = in_mem_agent.path().join("local-fleet");
        let fleet = in_mem.session.work_engine().fleet().unwrap();
        fleet
            .tasks()
            .create(TaskSpec {
                id: "in-mem-task".into(),
                description: "must stay strictly in memory".into(),
                depends_on: Vec::new(),
                write_scope: Vec::new(),
            })
            .unwrap();
        assert_eq!(fleet.tasks().list().len(), 1);
        assert!(
            !local_fleet_dir.exists(),
            "in-memory session must not create local-fleet directory: {}",
            local_fleet_dir.display()
        );
        drop(fleet);
        in_mem.cleanup();

        // 2. Persisted session with ephemeral credential policy must also stay zero-disk for Fleet.
        let ephemeral_agent = tempfile::tempdir().unwrap();
        let workspace_dir = tempfile::tempdir().unwrap();
        let sessions_dir = tempfile::tempdir().unwrap();
        let cwd = workspace_dir.path().to_str().unwrap().to_owned();
        let sessions = sessions_dir.path().to_str().unwrap().to_owned();
        let ephemeral_settings =
            SettingsManager::create(&cwd, ephemeral_agent.path().to_str().unwrap());
        ephemeral_settings.set_cli_overrides(json!({
            "credentials": { "store": "ephemeral" }
        }));
        let ephemeral = common::create_harness(common::HarnessOptions {
            session_manager: Some(SessionManager::create(&cwd, Some(&sessions), None).unwrap()),
            settings_manager: Some(ephemeral_settings),
            ..Default::default()
        })
        .await;
        let ephemeral_fleet_dir = ephemeral_agent.path().join("local-fleet");
        let fleet = ephemeral.session.work_engine().fleet().unwrap();
        fleet
            .tasks()
            .create(TaskSpec {
                id: "ephemeral-task".into(),
                description: "must not touch local-fleet on disk".into(),
                depends_on: Vec::new(),
                write_scope: Vec::new(),
            })
            .unwrap();
        assert_eq!(fleet.tasks().list().len(), 1);
        assert!(
            !ephemeral_fleet_dir.exists(),
            "ephemeral policy session must not create local-fleet directory: {}",
            ephemeral_fleet_dir.display()
        );
        drop(fleet);
        ephemeral.cleanup();
    })
    .await;
}

#[derive(Default)]
struct RecordingFleet(
    std::cell::RefCell<Vec<Option<String>>>,
    std::cell::RefCell<Vec<(String, std::path::PathBuf)>>,
    std::cell::Cell<Option<f64>>,
    std::cell::RefCell<Vec<Option<f64>>>,
);

impl kiana_session::fleet::FleetExecutor for RecordingFleet {
    fn seal_request_budget(&self, _: kiana_session::fleet::AgentId) -> Option<f64> {
        self.2.get()
    }

    fn run(
        &self,
        context: kiana_session::fleet::FleetContext,
    ) -> futures::future::LocalBoxFuture<
        '_,
        Result<kiana_session::fleet::FleetRead, kiana_session::fleet::FleetError>,
    > {
        Box::pin(async move {
            let configuration = context.configuration();
            self.3.borrow_mut().push(configuration.max_budget_usd);
            self.0.borrow_mut().push(configuration.charter_prompt);
            self.1
                .borrow_mut()
                .push((configuration.role.clone(), context.cwd().to_owned()));
            let review = configuration.role == "reviewer"
                && context.task().contains("Cross-check the candidates");
            context.report(kiana_session::fleet::FleetProgress {
                added_cost_usd: 0.1,
                ..Default::default()
            })?;
            if context.task().starts_with("Hold after usage") {
                std::future::pending::<()>().await;
            }
            Ok(kiana_session::fleet::FleetRead {
                output: Some(if review {
                    json!({"preferred_agent":null, "rationale":"Neither proposal is conclusive.", "falsified_hypotheses":[]})
                } else {
                    json!({})
                }),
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
    let recorder = std::rc::Rc::new(RecordingFleet::default());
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
async fn cancelled_and_interrupted_work_workers_keep_their_budget_across_reopen() {
    use kiana_session::fleet::{AgentStatus, CancelPolicy, FleetError};
    use kiana_session::work_d0::WorkUid;
    use kiana_session::work_pm_v2::{WorkActor, WorkPackage, WorkWorkflowRequest};
    use kiana_session::workflow::WorkflowDefinition;

    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let engine = harness.session.work_engine();
        let (fleet, recorder) = recorded_fleet(&engine, &harness);
        let path = harness.temp_dir.path().join("recovery");
        fleet.attach_durable(&path, "worker-recovery").unwrap();
        let project = test_project(&engine, fleet.clone(), WorkUid("retained".into()));
        let run = engine.start_governed_workflow(&project, WorkWorkflowRequest {
            definition: WorkflowDefinition::from_yaml(
                "schema_version: 1\nid: recovery\nentry: gate\nnodes:\n  - {id: gate, type: human_gate, end: passed}\n"
            ).unwrap(),
            run_id: "recovery-run".into(),
            inputs: json!({}),
            checkpoints: engine.workflow_checkpoints().unwrap(),
            packages: Vec::new(),
        }).unwrap();
        let make_package = || WorkPackage {
            charter: engine.set_active_charter("scout").unwrap().charter,
            task: "Hold after usage".into(),
            max_budget_usd: 0.25,
            isolation: None,
        };
        recorder.2.set(Some(0.12));
        let id = project.dispatch(WorkActor::MasterPm, make_package()).await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(fleet.inspect(id).unwrap().status, AgentStatus::Running);
        let read = || engine.inspect_workflow("recovery-run").unwrap().budget.unwrap();
        assert_eq!(read().spent_usd, 0.1);
        fleet.cancel(id, CancelPolicy::Cleanup).await.unwrap();
        // No WorkProject::collect: the workflow waiting on the worker was dropped.
        drop(run);
        drop(project);
        let saved = read();
        assert_eq!(saved.spent_usd, 0.1);
        assert!((saved.reserved_usd - 0.02).abs() < 1e-10);
        let project = engine.restore_governed_project(&fleet, "recovery-run").unwrap();
        let interrupted = project.dispatch(WorkActor::MasterPm, make_package()).await.unwrap();
        tokio::task::yield_now().await;
        fleet.flush_checkpoint().unwrap();
        drop(project);
        drop(fleet);
        tokio::task::yield_now().await;

        let (reopened, fresh) = recorded_fleet(&engine, &harness);
        reopened.attach_durable(&path, "worker-recovery").unwrap();
        assert_eq!(reopened.inspect(interrupted).unwrap().status, AgentStatus::Paused);
        assert!(matches!(reopened.resume(interrupted), Err(FleetError::Permission(_))));
        assert!(fresh.0.borrow().is_empty());
        let recovered = engine.restore_governed_project(&reopened, "recovery-run").unwrap();
        let budget = recovered.budget().unwrap();
        assert!((budget.spent_usd + budget.reserved_usd - 0.37).abs() < 1e-10);
        reopened.cancel(interrupted, CancelPolicy::Cleanup).await.unwrap();
        drop(recovered);
        drop(reopened);
        harness.cleanup();
    }).await;
}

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

#[tokio::test]
async fn personal_pm_workflow_binds_the_selected_contract_workers_and_budget() {
    use kiana_session::workflow::WorkflowDefinition;
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(ContinuityOptions::new(state.path())),
            ..Default::default()
        })
        .await;
        let engine = harness.session.work_engine();
        let (fleet, recorder) = recorded_fleet(&engine, &harness);
        let definition = WorkflowDefinition::from_yaml(
            r#"
schema_version: 1
id: scoped
entry: inspect
nodes:
  - {id: inspect, type: agent, role: scout, prompt: Inspect, next: gate}
  - {id: gate, type: human_gate, next: review}
  - {id: review, type: agent, role: reviewer, prompt: Review, end: passed}
"#,
        )
        .unwrap();
        engine.open_pm_home().unwrap();
        assert!(engine.focused_workflow_target(Some(1.5)).await.is_err());
        let a = engine
            .create_with_contract(
                "Investigate the parser",
                vec!["Preserve all fixtures".into()],
                vec![],
                vec!["Do not commit".into()],
            )
            .await
            .unwrap();
        let b = engine
            .create("Another project", vec!["Existing checks pass".into()])
            .await
            .unwrap();
        engine.focus(a.work_id).await.unwrap();
        let target = engine
            .focused_workflow_target(Some(1.5))
            .await
            .unwrap()
            .unwrap();
        assert!(
            engine
                .start_workflow(&fleet, definition.clone(), "ungoverned", json!({}))
                .is_err()
        );
        assert!(
            engine
                .start_interactive_workflow(
                    &fleet,
                    definition.clone(),
                    "missing-budget",
                    json!({}),
                    None
                )
                .await
                .is_err()
        );
        let mut stale = target.clone();
        stale.expected_revision += 1;
        assert!(
            engine
                .start_focused_workflow(&fleet, definition.clone(), "stale", json!({}), stale)
                .await
                .is_err()
        );
        engine.focus(b.work_id).await.unwrap();
        assert!(
            engine
                .start_focused_workflow(
                    &fleet,
                    definition.clone(),
                    "other",
                    json!({}),
                    target.clone()
                )
                .await
                .is_err()
        );
        assert!(recorder.0.borrow().is_empty());
        engine.focus(a.work_id).await.unwrap();
        let (run, project) = engine
            .start_focused_workflow(&fleet, definition, "scope-a", json!({}), target.clone())
            .await
            .unwrap();
        assert_eq!(project.goal(), a.control.goal_contract.unwrap());
        assert_eq!(project.budget().unwrap().limit_usd, 1.5);
        assert!(matches!(
            engine.advance_workflow(&run).await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        assert_eq!(
            engine
                .latest_workflow_run("scoped", Some(&target.work_uid))
                .unwrap()
                .as_deref(),
            Some("scope-a")
        );
        assert!(
            engine
                .latest_workflow_run("scoped", None)
                .unwrap()
                .is_none()
        );
        assert_eq!(recorder.0.borrow().len(), 1);
        drop(run);
        drop(project);
        let snapshot = engine.inspect_workflow("scope-a").unwrap();
        assert_eq!(snapshot.budget.unwrap().limit_usd, 1.5);
        assert_eq!(snapshot.work_uid, Some(target.work_uid));
        engine.focus(b.work_id).await.unwrap();
        assert!(engine.workflow_runs().unwrap().is_empty());
        assert!(engine.resume_workflow(&fleet, "scope-a").is_err());
        assert!(engine.inspect_workflow("scope-a").is_err());
        assert!(engine.cancel_workflow("scope-a").is_err());
        engine.open_pm_home().unwrap();
        assert!(engine.workflow_status("scoped").is_err());
        engine.switch_to_agents().unwrap();
        assert!(engine.resume_workflow(&fleet, "scope-a").is_err());
        engine.focus(a.work_id).await.unwrap();
        let resumed = engine.resume_workflow(&fleet, "scope-a").unwrap();
        assert!(
            resumed
                .decide_gate(GateDecision::Approve { output: None })
                .is_err()
        );
        resumed
            .decide_gate_async(GateDecision::Approve { output: None })
            .await
            .unwrap();
        assert!(matches!(
            engine.advance_workflow(&resumed).await.unwrap(),
            WorkflowStatus::Finished { .. }
        ));
        assert_eq!(recorder.0.borrow().len(), 2);
        // A change to the Work ledger is independent of both graph and
        // project-plan revisions. The restored gate must not release workers.
        engine.focus(b.work_id).await.unwrap();
        let gated = kiana_session::workflow::WorkflowDefinition::from_yaml(
            r#"
schema_version: 1
id: release
entry: gate
nodes:
  - {id: gate, type: human_gate, next: review}
  - {id: review, type: agent, role: reviewer, prompt: Review, end: passed}
"#,
        )
        .unwrap();
        let held = engine
            .start_interactive_workflow(&fleet, gated, "scope-b", json!({}), Some(1.5))
            .await
            .unwrap();
        assert!(matches!(
            engine.advance_workflow(&held).await.unwrap(),
            WorkflowStatus::AwaitingHuman(_)
        ));
        drop(held);
        let held = engine.resume_workflow(&fleet, "scope-b").unwrap();
        engine.close(b.work_id, true).await.unwrap();
        let error = held
            .decide_gate_async(GateDecision::Approve { output: None })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Work is unavailable"), "{error}");
        assert!(held.replay_node_async("gate").await.is_err());
        assert!(matches!(held.status(), WorkflowStatus::AwaitingHuman(_)));
        assert_eq!(recorder.0.borrow().len(), 2);
        engine.cancel_workflow("scope-b").unwrap();
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ultra_work_choice_pins_review_isolated_candidates_and_the_original_budget() {
    use kiana_session::work_d0::WorkUid;
    use kiana_session::work_pm_v2::WorkStrategy;
    use kiana_session::workflow::WorkflowDefinition;
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(ContinuityOptions::new(state.path())),
            ..Default::default()
        }).await;
        let root = harness.temp_dir.path();
        for args in [vec!["init","-q"], vec!["-c","user.name=Tester","-c","user.email=test@example.invalid",
            "commit","--allow-empty","-qm","fixture"]] {
            assert!(std::process::Command::new("git").current_dir(root).args(args).status().unwrap().success());
        }
        let engine = harness.session.work_engine();
        let (fleet, recorder) = recorded_fleet(&engine, &harness);
        recorder.2.set(Some(0.2)); // 0.1 reported + 0.1 committed per request
        let work = engine.create("Compare two parser designs", vec!["Reject incomplete syntax".into()]).await.unwrap();
        engine.focus(work.work_id).await.unwrap();
        let normal = engine.focused_workflow_target(Some(3.0)).await.unwrap().unwrap();
        let owner = normal.work_uid.clone();
        let mut ultra = normal.clone();
        ultra.strategy = WorkStrategy::UltraWork;
        let definition = |second: &str| WorkflowDefinition::from_value(json!({
            "schema_version":1, "id":"check", "entry":"alternatives", "nodes":[{
                "id":"alternatives", "type":"fleet", "aggregate":"all", "end":"passed",
                "fan_out":[
                    {"role":"scout","inputs":{"hypothesis":"Look ahead","falsification":"Missing terminator"}},
                    {"role":"scout","inputs":{"hypothesis":second,"falsification":"Nested closing token"}}
                ]
            }]
        })).unwrap();
        assert!(engine.start_focused_workflow(&fleet,definition("Look ahead"),"duplicate",json!({}),ultra.clone()).await.is_err());
        assert!(recorder.1.borrow().is_empty());
        let (run, project) = engine.start_focused_workflow(&fleet, definition("Look behind"), "compared", json!({}), ultra).await.unwrap();
        let result = engine.advance_workflow(&run).await.unwrap();
        assert!(matches!(&result, WorkflowStatus::Finished {output, ..} if output == &json!([{}, {}])),"{result:?}");
        let reviews = run.reviews();
        assert_eq!(reviews.len(), 1);
        let activity = fleet.workflow_activity("compared", Some(&owner));
        assert_eq!(activity.total, 3);
        assert_eq!(activity.workers.iter().filter(|worker| worker.role=="scout").count(), 2);
        assert!(activity.workers.iter().all(|worker| worker.node_id=="alternatives" && worker.cost_usd == 0.1));
        assert!(activity.workers.iter().any(|worker| worker.role=="reviewer" && worker.agent_id==reviews[0].reviewer));
        assert_eq!(fleet.workflow_activity("compared", None).total,0);
        assert_eq!(fleet.workflow_activity("other", Some(&owner)).total,0);
        assert_eq!(fleet.workflow_activity("compared", Some(&WorkUid("other".into()))).total,0);
        let projected = serde_json::to_string(&activity).unwrap();
        for secret in ["Look ahead","Look behind","Neither proposal","charter_prompt","worktree","unknowns_and_risks"] {
            assert!(!projected.contains(secret));
        }
        assert_eq!(reviews[0].node_id, "alternatives");
        assert_eq!(reviews[0].rationale, "Neither proposal is conclusive.");
        assert!(reviews[0].preferred_hypothesis.is_none());
        assert_eq!(engine.inspect_workflow_status("check").unwrap().reviews, reviews);
        {
            let observed = recorder.1.borrow();
            assert_eq!(observed.len(), 3);
            assert_eq!(observed[0].0, "scout");
            assert_eq!(observed[1].0, "scout");
            assert_ne!(observed[0].1, root);
            assert_ne!(observed[1].1, root);
            assert_ne!(observed[0].1, observed[1].1);
            assert_eq!(observed[2].0, "reviewer");
        }
        assert!((project.budget().unwrap().spent_usd - 0.3).abs() < 0.000001);
        assert!((project.budget().unwrap().reserved_usd - 0.3).abs() < 0.000001);
        drop(run);
        drop(project);
        assert_eq!(engine.inspect_workflow_status("compared").unwrap().reviews, reviews);
        let (second, standard) = engine.start_focused_workflow(&fleet, definition("Look behind"), "routine", json!({}), normal).await.unwrap();
        assert!(second.reviews().is_empty());
        assert_eq!(standard.strategy(), WorkStrategy::Standard);
        assert!((standard.budget().unwrap().spent_usd - 0.3).abs() < 0.000001);
        assert_eq!(engine.inspect_workflow("compared").unwrap().strategy, Some(WorkStrategy::UltraWork));
        assert_eq!(engine.restore_governed_project(&fleet,"compared").unwrap().strategy(), WorkStrategy::UltraWork);
        assert_eq!(engine.restore_governed_project(&fleet,"routine").unwrap().strategy(), WorkStrategy::Standard);
        assert!(matches!(engine.advance_workflow(&second).await.unwrap(), WorkflowStatus::Finished { .. }));
        let limits = recorder.3.borrow();
        assert_eq!(limits.len(), 5);
        assert_eq!(fleet.workflow_activity("compared", Some(&owner)).total, 3);
        assert_eq!(fleet.workflow_activity("routine", Some(&owner)).total, 2);
        assert!(limits[..3].iter().all(|x| (x.unwrap() - 1.0).abs() < 1e-10));
        assert!(limits[3..].iter().all(|x| (x.unwrap() - 1.2).abs() < 1e-10));
        let after = standard.budget().unwrap();
        assert!((after.spent_usd - 0.5).abs() < 1e-10);
        assert!((after.reserved_usd - 0.5).abs() < 1e-10);
        drop(second);
        drop(standard);
        harness.cleanup();
    }).await;
}
