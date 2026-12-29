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
