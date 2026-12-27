use crate::common;

use common::*;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::StopReason;
use kiana_ext_api::types::ExtensionMode;
use kiana_session::agent_session::ExtensionBindings;
use kiana_session::agent_session::side::{
    SIDE_BOUNDARY_TYPE, SIDE_INTERACTIVE_ONLY, SIDE_TOOLS_DENIED, SideSessionError,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::{execute_headless, is_panel_command_text};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;
use std::path::Path;

async fn fixture(data: &Path, mode: ExtensionMode) -> (Harness, String) {
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().to_str().unwrap();
    let mut manager = SessionManager::create(cwd, data.to_str(), None).unwrap();
    manager.append_message(user_msg("Parent question")).unwrap();
    let leaf = manager
        .append_message(assistant_msg("Parent answer"))
        .unwrap();
    let (tool, _) = WaitTool::make("unexpected execution");
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(workspace),
        session_manager: Some(manager),
        tools: Some(vec![tool]),
        continuity: Some(ContinuityOptions::checkpoints_only(data.join("continuity"))),
        ..Default::default()
    })
    .await;
    harness
        .session
        .bind_extensions(ExtensionBindings {
            mode: Some(mode),
            ..Default::default()
        })
        .await;
    (harness, leaf)
}

#[tokio::test]
async fn side_session_discards_transcript_and_restores_parent_tools() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, leaf) = fixture(data.path(), ExtensionMode::Tui).await;
        let session = &harness.session;
        let parent = session.session_id();
        let parent_file = session.session_file().unwrap();
        let original = std::fs::read(&parent_file).unwrap();
        let parent_mtime = std::fs::metadata(&parent_file).unwrap().modified().unwrap();
        let tools = session.get_active_tool_names();
        // 可信项目默认打开记忆（#289），所以还有 memory。
        assert_eq!(tools, ["wait", "memory"]);

        let started = session.start_side().unwrap();
        let side_file = session.session_file().unwrap();
        assert!(started.active && started.messages.is_empty());
        assert_eq!(started.parent_session_id, parent);
        assert_eq!(started.parent_leaf_id.as_deref(), Some(leaf.as_str()));
        assert_ne!(started.side_session_id, parent);
        assert_eq!(
            session.session_manager().get_session_id(),
            started.side_session_id
        );
        assert!(matches!(
            session.start_side(),
            Err(SideSessionError::AlreadyActive)
        ));
        assert!(
            session
                .messages()
                .iter()
                .any(|message| get_message_text(message).contains("Side conversation boundary."))
        );
        let side_bytes = std::fs::read_to_string(&side_file).unwrap();
        let boundary: serde_json::Value =
            serde_json::from_str(side_bytes.lines().nth(1).unwrap()).unwrap();
        assert_eq!(boundary["type"], "custom");
        assert_eq!(boundary["customType"], SIDE_BOUNDARY_TYPE);
        assert_eq!(
            boundary["data"],
            json!({"parentSessionId": parent, "title": "Side conversation boundary."})
        );

        session.set_active_tools_by_name(tools.clone());
        assert!(session.get_active_tool_names().is_empty());
        assert!(session.get_callable_tool_names().is_empty());
        assert!(session.agent().tools().is_empty());
        assert!(session.checkpoint_manager().is_none());
        let permission = session
            .execute_tool_for_host("wait", json!({}), None)
            .await
            .unwrap_err();
        assert_eq!(permission.to_string(), SIDE_TOOLS_DENIED);

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("wait", Default::default()),
                StopReason::ToolUse,
            ),
            faux_text_response("Side answer"),
        ]);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            session
                .prompt("Side question".into(), Default::default())
                .await
        })
        .await
        .unwrap()
        .unwrap();
        assert!(get_tool_result(&harness, "wait").is_error);
        let turns = session.side_session_state().unwrap().messages;
        assert!(
            turns
                .iter()
                .any(|message| get_message_text(message) == "Side answer")
        );

        let exit = session.exit_side(false).unwrap();
        assert!(exit.summary.is_none() && exit.saved_session_file.is_none());
        assert!(!Path::new(&side_file).exists());
        assert_eq!(session.session_id(), parent);
        assert_eq!(session.session_manager().get_leaf_id(), Some(leaf.as_str()));
        assert_eq!(session.get_active_tool_names(), tools);
        assert_eq!(std::fs::read(&parent_file).unwrap(), original);
        assert_eq!(
            std::fs::metadata(&parent_file).unwrap().modified().unwrap(),
            parent_mtime
        );
        assert!(
            !session
                .messages()
                .iter()
                .any(|message| get_message_text(message) == "Side answer")
        );
        assert!(session.side_session_state().is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_save_keeps_side_notes_out_of_parent_and_can_reopen() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _) = fixture(data.path(), ExtensionMode::Tui).await;
        let session = &harness.session;
        let parent_file = session.session_file().unwrap();
        let original = std::fs::read(&parent_file).unwrap();
        let first = session.start_side().unwrap();
        harness.set_responses(vec![faux_text_response("A short answer")]);
        session
            .prompt("Question".into(), Default::default())
            .await
            .unwrap();
        let result = session.exit_side(true).unwrap();
        assert_eq!(
            result.summary.as_deref(),
            Some("Side conversation: A short answer")
        );
        let saved = result.saved_session_file.unwrap();
        let saved_bytes = std::fs::read_to_string(saved).unwrap();
        assert!(saved_bytes.contains("kiana.side.summary"));
        assert!(saved_bytes.contains("Side conversation: A short answer"));
        assert_eq!(std::fs::read(parent_file).unwrap(), original);
        let second = session.start_side().unwrap();
        assert_ne!(first.side_session_id, second.side_session_id);
        session.exit_side(false).unwrap();
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_rejects_headless_entry_points() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _) = fixture(data.path(), ExtensionMode::Print).await;
        let session = &harness.session;
        assert!(matches!(
            session.start_side(),
            Err(SideSessionError::InteractiveOnly)
        ));
        assert!(matches!(
            session.exit_side(false),
            Err(SideSessionError::NotActive)
        ));
        assert!(is_panel_command_text("/side exit"));
        assert_eq!(
            execute_headless(session, "/side").await,
            Some(Err(SIDE_INTERACTIVE_ONLY.to_owned()))
        );
        assert!(session.side_session_state().is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_reports_missing_parent_file() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _) = fixture(data.path(), ExtensionMode::Tui).await;
        let session = &harness.session;
        let parent = session.session_file().unwrap();
        session.start_side().unwrap();
        let side = session.session_file().unwrap();
        std::fs::remove_file(&parent).unwrap();
        assert!(matches!(
            session.exit_side(false),
            Err(SideSessionError::ParentMissing(path)) if path == parent
        ));
        assert!(Path::new(&side).is_file());
        assert!(session.side_session_state().is_some());
        harness.cleanup();
    })
    .await;
}
