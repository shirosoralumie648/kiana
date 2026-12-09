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
