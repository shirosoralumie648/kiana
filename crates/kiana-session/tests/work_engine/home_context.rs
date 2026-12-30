//! Confirm the provider sees a bounded management request, independent of
//! the shared tools and project resources needed by the worker.
use super::*;
use common::{HarnessOptions, create_harness};
use kiana_ext_api::system_prompt::ContextFile;
use kiana_session::workspace_home::{WorkspaceHome, root};

#[tokio::test]
async fn preferences_and_management_context_are_scoped_on_the_provider_wire() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let temp_dir = tempfile::tempdir().unwrap();
        let cwd = temp_dir.path().to_string_lossy().into_owned();
        let home = WorkspaceHome::prepare(&root(state.path(), None), temp_dir.path()).unwrap();
        let manager = home.open(&cwd).unwrap();
        let wire = Arc::new(Mutex::new(Vec::new()));
        let seen = wire.clone();
        let stream = kiana_session::agent_session::stream_simple_stream_fn();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp_dir),
            session_manager: Some(manager),
            agents_files: Some(vec![ContextFile {
                path: format!("{cwd}/AGENTS.md"),
                content: "PRIVATE_PROJECT_INSTRUCTIONS".into(),
            }]),
            stream_fn: Some(Arc::new(move |model, context, options| {
                seen.lock()
                    .unwrap()
                    .push(common::json_text(&context.0.messages).unwrap());
                stream(model, context, options)
            })),
            continuity: Some(ContinuityOptions::new(state.path())),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let engine = session.work_engine();
        assert!(session.personal_pm_identity().unwrap().is_none());
        assert!(execute_work(session, "profile report brief").await.is_err());
        pm::ask(&harness, "AGENT_ONLY_TURN_72389", vec![]).await;
        let work = engine.create("queue-one", vec![]).await.unwrap();
        engine.create("queue-two", vec![]).await.unwrap();
        engine.open_pm_home().unwrap();
        assert_eq!(session.work_pm_label(), "Project PM");
        let id = session.personal_pm_identity().unwrap().unwrap().profile_id;
        execute_work(session, "profile report brief").await.unwrap();
        execute_work(session, "profile inbox 1").await.unwrap();
        pm::ask(&harness, "what is pending", vec![]).await;
        execute_work(session, "profile reset").await.unwrap();
        pm::ask(&harness, "what else", vec![]).await;
        engine.focus(work.work_id).await.unwrap();
        assert_eq!(session.work_pm_label(), "Project PM");
        pm::ask(&harness, "FOCUSED_ONLY_TURN_19172", vec![]).await;
        engine.open_pm_home().unwrap();
        pm::ask(&harness, "back", vec![]).await;
        {
            let requests = wire.lock().unwrap();
            assert_eq!(requests.len(), 5);
            assert!(requests[0].contains("PRIVATE_PROJECT_INSTRUCTIONS"));
            assert!(requests[0].contains("AGENT_ONLY_TURN_72389"));
            assert!(requests[3].contains("FOCUSED_ONLY_TURN_19172"));
            assert!(requests[3].contains("PRIVATE_PROJECT_INSTRUCTIONS"));
            assert!(requests[3].contains(&cwd));
            assert!(!requests[3].contains("report-style="));
            assert!(!requests.iter().any(|request| request.contains(&id)));
            for i in [1, 2, 4] {
                let request = &requests[i];
                assert!(request.contains("Project PM Home"));
                assert!(request.contains("the Project PM for this workspace"));
                assert!(!request.contains("Personal PM Home"));
                assert!(!request.contains("PRIVATE_PROJECT_INSTRUCTIONS"));
                assert!(!request.contains(&cwd));
                assert!(!request.contains("AGENT_ONLY_TURN_72389"));
                assert!(!request.contains("FOCUSED_ONLY_TURN_19172"));
            }
            let brief = requests[1].replace('\\', "");
            assert!(brief.contains("report-style=\"brief\""));
            assert!(brief.contains("omitted=\"1\""));
            assert!(brief.contains("queue-two"));
            assert!(!brief.contains("queue-one"));
            let reset = requests[2].replace('\\', "");
            assert!(reset.contains("report-style=\"balanced\""));
            assert!(!reset.contains("report-style=\"brief\""));
            assert!(reset.contains("queue-two") && reset.contains("queue-one"));
        }
        assert!(
            !common::json_text(&session.messages())
                .unwrap()
                .contains("report-style=")
        );
        harness.cleanup();
    })
    .await;
}

// Both histories carry a readable v1 snapshot. One still has its original
// prefix. The other has only a bound summary and a tool declaration left.
async fn reopen_old_home(compacted: bool) {
    use kiana_ai::types::{Message, SystemContent, SystemMessage, SystemRole, Tool};
    use kiana_session::work_context::{
        ACTIVE_WORK_CUSTOM_TYPE, WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE, WorkContextCheckpoint,
        bind_work_checkpoint, checkpoint_v3_data,
    };

    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let cwd = project.path().to_string_lossy().into_owned();
    let home = WorkspaceHome::prepare(&root(state.path(), None), project.path()).unwrap();
    let mut manager = home.open(&cwd).unwrap();
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(json!({
                "engineFocus": true, "workId": null, "isolatedChat": true, "pmHome": true
            })),
        )
        .unwrap();
    let sections = [
        ("mode_contract", "original-home-contract"),
        ("rules", "original-home-rules"),
        ("output_language", "original-home-language"),
        ("cwd", "OLD_PROJECT_CWD"),
        ("environment", "OLD_PROJECT_PATH"),
        ("project_environment", "OLD_PROJECT_RUNTIME"),
        ("project_context", "OLD_PROJECT_RULES"),
        ("git_status", "OLD_PROJECT_BRANCH"),
        ("skills", "OLD_PROJECT_SKILLS"),
        ("memory", "OLD_PROJECT_MEMORY"),
    ];
    let snapshot: Vec<_> = sections
        .iter()
        .map(|(name, content)| {
            json!({
                "name": name, "content": content
            })
        })
        .collect();
    manager
        .append_custom_entry(
            "kiana.prompt.snapshot",
            Some(json!({
                "schemaVersion": 1, "revision": 3, "sections": snapshot
            })),
        )
        .unwrap();
    let mut system = SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(String::new()),
        sections: Some(
            sections
                .into_iter()
                .map(|(name, content)| (name.to_owned(), Some(content.to_owned())))
                .collect(),
        ),
        tools_added: None,
        tools_removed: None,
        timestamp: 100,
    };
    let old = manager
        .append_message(AgentMessage::Standard(Message::System(system.clone())))
        .unwrap();
    if compacted {
        let checkpoint = WorkContextCheckpoint {
            work_uid: Some(format!("pm-home:{}", manager.get_session_id())),
            work_id: "0".into(),
            summary: "restored-home-summary".into(),
            covered_entry_ids: vec![old.clone()],
            created_at_ms: 200,
            policy_version: 3,
        };
        let bound = bind_work_checkpoint(&checkpoint, None, &manager.get_branch(None)).unwrap();
        manager
            .append_custom_entry(
                WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
                Some(checkpoint_v3_data(&bound)),
            )
            .unwrap();
        system.sections = None;
        system.tools_added = Some(vec![Tool {
            name: "bash".into(),
            description: "OLD_PROJECT_TOOL".into(),
            parameters: json!({"type":"object"}),
            constrained_sampling: None,
        }]);
        manager
            .append_message(AgentMessage::Standard(Message::System(system)))
            .unwrap();
    }
    drop(manager);
    let manager = home.open(&cwd).unwrap();
    let wire = Arc::new(Mutex::new(Vec::new()));
    let seen = wire.clone();
    let stream = kiana_session::agent_session::stream_simple_stream_fn();
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(project),
        session_manager: Some(manager),
        stream_fn: Some(Arc::new(move |model, context, options| {
            seen.lock().unwrap().push(context.0.messages.clone());
            stream(model, context, options)
        })),
        continuity: Some(ContinuityOptions::new(state.path())),
        ..Default::default()
    })
    .await;
    let session = &harness.session;
    assert!(session.on_pm_home());
    // A router that has just compacted re-enters prepareRequest directly,
    // without a new user prompt or a prepareNextTurn call in between.
    let agent = &harness.agent;
    let prepare = agent.prepare_request().expect("installed request hook");
    let request = kiana_agent_core::types::PrepareRequestContext {
        context: Default::default(),
        model: agent.model(),
        thinking_level: agent.thinking_level(),
    };
    let prepared = prepare(request, None).await.unwrap().context.unwrap();
    let replay = convert_to_llm(&prepared.messages);
    let Some(Message::System(head)) = replay.first() else {
        panic!("re-prepared request must start with its system prefix");
    };
    let layers = head.sections.as_ref().unwrap();
    for key in ["mode_contract", "rules", "output_language"] {
        assert!(layers[key].is_some());
    }
    let prefix_count = replay
        .iter()
        .filter(|message| {
            let Message::System(system) = message else {
                return false;
            };
            system
                .sections
                .as_ref()
                .is_some_and(|layers| layers.contains_key("mode_contract"))
        })
        .count();
    assert_eq!(prefix_count, 1);
    let prepared_text = common::json_text(&replay).unwrap();
    assert_eq!(prepared_text.contains("restored-home-summary"), compacted);
    assert!(!prepared_text.contains("OLD_PROJECT_"));
    assert!(wire.lock().unwrap().is_empty());
    pm::ask(&harness, "resume-home", vec![]).await;
    let engine = session.work_engine();
    engine.switch_to_agents().unwrap();
    pm::ask(&harness, "PRIVATE_AGENT_TURN", vec![]).await;
    let work = engine.create("work", vec![]).await.unwrap();
    engine.focus(work.work_id).await.unwrap();
    pm::ask(&harness, "PRIVATE_WORK_TURN", vec![]).await;
    engine.open_pm_home().unwrap();
    pm::ask(&harness, "return-home", vec![]).await;
    {
        let requests = wire.lock().unwrap();
        assert_eq!(requests.len(), 4);
        let mut prefixes = Vec::new();
        for (index, request) in requests.iter().enumerate() {
            let Some(Message::System(head)) = request.first() else {
                panic!("missing prompt head on request {index}");
            };
            let sections = head.sections.as_ref().unwrap();
            for key in ["mode_contract", "rules", "output_language"] {
                assert!(sections[key].as_ref().is_some_and(|text| !text.is_empty()));
            }
            let text = common::json_text(request).unwrap();
            assert!(!text.contains("OLD_PROJECT_"));
            if index == 1 || index == 2 {
                assert!(sections["environment"].is_some());
                assert!(!text.contains("resume-home"));
                assert!(!text.contains("restored-home-summary"));
                if index == 2 {
                    assert!(!text.contains("PRIVATE_AGENT_TURN"));
                }
                continue;
            }
            assert!(!sections.contains_key("environment"));
            assert!(!text.contains("PRIVATE_AGENT_TURN"));
            assert!(!text.contains("PRIVATE_WORK_TURN"));
            assert_eq!(text.contains("restored-home-summary"), compacted);
            assert_eq!(text.contains("original-home-contract"), !compacted);
            prefixes.push(common::json_text(sections).unwrap());
        }
        assert_eq!(prefixes[0], prefixes[1]);
    }
    let entries = harness.session_entries();
    let original = entries.iter().find(|entry| entry.id() == old).unwrap();
    assert!(
        common::json_text(original.message().unwrap())
            .unwrap()
            .contains("OLD_PROJECT_PATH")
    );
    harness.cleanup();
}

#[tokio::test]
async fn reopened_home_filters_project_sections_without_rewriting_the_prefix() {
    common::run(reopen_old_home(false)).await;
}

#[tokio::test]
async fn reopened_home_after_checkpoint_rebuilds_prefix_before_tool_only_history() {
    common::run(reopen_old_home(true)).await;
}
