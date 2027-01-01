use super::*;

#[tokio::test]
async fn desk_guide_registration_and_focus_preserve_existing_approval() {
    use crate::continuity::ContinuityOptions;
    use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
    use crate::workspace_home::{WorkspaceHome, root};

    tokio::task::LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let base = root(state.path(), None);
            let path = crate::personal_home::prepare_desk(&base).unwrap();
            let cwd = path.to_str().unwrap();
            let manager = WorkspaceHome::prepare(&base, &path)
                .unwrap()
                .open(cwd)
                .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.into()),
                agent_dir: Some(state.path().to_str().unwrap().into()),
                session_manager: Some(manager),
                continuity: Some(ContinuityOptions::new(state.path())),
                skip_default_model_discovery: true,
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            session.set_permission_mode(kiana_policy::PermissionMode::Workspace);
            let engine = session.work_engine();
            engine.open_pm_home().unwrap();
            let core = &session.core;
            let guide = pm_tools::GUIDE;
            assert!(core.pm_allows(guide));
            assert!(lock(&core.tool_registry).contains_key(guide));

            let mut legacy = binding(Some(EffectiveThinking::Low));
            legacy.tools = tool_catalog(core);
            legacy.tools.remove(guide);
            assert!(legacy.tools.contains_key("dispatch_project"));
            let mut board = Board::default();
            let id = approved(&mut board, Entry::Flow, &legacy);
            let check = |home| {
                assert!(core.trusted_pm_tool(guide));
                assert_eq!(core.pm_allows(guide), home);
                let mut current = legacy.clone();
                current.tools = tool_catalog(core);
                current
            };
            let home = check(true);
            let work = engine.create("private notes", vec![]).await.unwrap();
            engine.focus(work.work_id).await.unwrap();
            let focused = check(false);
            engine.open_pm_home().unwrap();
            for current in [home, focused, check(true)] {
                assert_eq!(current.tools, legacy.tools);
                assert!(!board.prepare(&current));
                assert_eq!(board.get(id).unwrap().status, Status::Approved);
            }
            lock(&core.custom_tool_names).insert(guide.to_owned());
            assert!(!core.pm_allows(guide));
            session.dispose();
        })
        .await;
}
