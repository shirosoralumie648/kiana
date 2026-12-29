//! 旁路提问（#293）：一个独立的 in-memory `AgentSession`，不碰主会话。

use crate::common;

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_policy::PermissionMode;
use kiana_session::agent_session::side::{
    SIDE_CONCLUSION_TYPE, SIDE_READONLY_TOOL_NAMES, SideSession, SideSessionError,
};
use kiana_session_core::session_manager::SessionManager;

fn list_files(dir: &std::path::Path) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    files
}

fn has_conclusion(messages: &[AgentMessage]) -> bool {
    messages.iter().any(|message| {
        matches!(message, AgentMessage::Custom(object)
            if object.get("customType").and_then(|value| value.as_str()) == Some(SIDE_CONCLUSION_TYPE))
    })
}

#[tokio::test]
async fn side_session_is_in_memory_and_keeps_main_session_untouched() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap();
        let manager = SessionManager::create(cwd, data.path().to_str(), None).unwrap();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        // The harness's agent context must be refreshed as messages are persisted;
        // SideSession snapshots the live main context, not the raw session file.
        harness.append_session_message(user_msg("Parent question"));
        harness.append_session_message(assistant_msg("Parent answer"));

        let parent_file = harness.session.session_file().unwrap();
        let original = std::fs::read(&parent_file).unwrap();
        let before_files = list_files(data.path());
        let main_before = harness.session.messages();

        let side = SideSession::open(&harness.session).await.unwrap();
        assert_ne!(side.session_id(), harness.session.session_id());
        assert!(side.agent_session().session_file().is_none());
        assert_eq!(side.messages(), main_before);
        assert!(
            main_before
                .iter()
                .any(|message| get_message_text(message) == "Parent question")
        );
        assert!(
            main_before
                .iter()
                .any(|message| get_message_text(message) == "Parent answer")
        );

        harness.set_responses(vec![faux_text_response("Side answer")]);
        side.prompt("Side question".to_string()).await.unwrap();
        assert_eq!(side.visible_answer().as_deref(), Some("Side answer"));

        assert_eq!(harness.session.messages(), main_before);
        assert!(
            !harness
                .session
                .messages()
                .iter()
                .any(|message| get_message_text(message) == "Side answer")
        );
        assert_eq!(std::fs::read(&parent_file).unwrap(), original);
        assert_eq!(list_files(data.path()), before_files);

        side.close().await;
        assert_eq!(list_files(data.path()), before_files);
        assert_eq!(std::fs::read(&parent_file).unwrap(), original);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_loader_retains_main_resources_after_sessions_close() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let main_loader = harness.session.resource_loader();
        let main_weak = std::sync::Arc::downgrade(&main_loader);
        let expected_prompt = main_loader.get_system_prompt();
        let side = SideSession::open(&harness.session).await.unwrap();
        let side_loader = side.agent_session().resource_loader();
        drop(main_loader);
        harness.cleanup();
        drop(harness);
        assert!(main_weak.upgrade().is_some());
        assert_eq!(side_loader.get_system_prompt(), expected_prompt);
        assert!(side_loader.get_extensions().extensions.is_empty());
        side.close().await;
        drop(side);
        assert!(main_weak.upgrade().is_some());
        assert_eq!(side_loader.get_system_prompt(), expected_prompt);
        assert!(side_loader.get_extensions().extensions.is_empty());
        drop(side_loader);
        assert!(main_weak.upgrade().is_none());
    })
    .await;
}

#[tokio::test]
async fn side_session_transcript_starts_empty_and_records_the_side_turns() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness.append_session_message(user_msg("Parent question"));
        harness.append_session_message(assistant_msg("Parent answer"));
        let side = SideSession::open(&harness.session).await.unwrap();
        assert!(side.transcript().is_empty());

        harness.set_responses(vec![faux_text_response("Side answer")]);
        side.prompt("Side question".to_string()).await.unwrap();
        assert_eq!(
            side.transcript(),
            vec![
                ("user".to_string(), "Side question".to_string()),
                ("assistant".to_string(), "Side answer".to_string()),
            ]
        );
        side.close().await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_readonly_tools_are_off_by_default_and_limited() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let side = SideSession::open(&harness.session).await.unwrap();
        assert!(!side.readonly_tools_enabled());
        assert!(side.agent_session().get_active_tool_names().is_empty());
        assert_eq!(
            side.agent_session().permission_mode(),
            Some(PermissionMode::ReadOnly)
        );

        side.set_readonly_tools(true);
        assert!(side.readonly_tools_enabled());
        let mut names = side.agent_session().get_active_tool_names();
        names.sort();
        let mut expected: Vec<String> = SIDE_READONLY_TOOL_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        expected.sort();
        assert_eq!(names, expected);
        assert!(!names.iter().any(|name| matches!(
            name.as_str(),
            "write" | "edit" | "bash" | "powershell" | "notebook_edit"
        )));
        assert_eq!(
            side.agent_session().permission_mode(),
            Some(PermissionMode::ReadOnly)
        );

        side.set_readonly_tools(false);
        assert!(side.agent_session().get_active_tool_names().is_empty());
        side.close().await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_bring_back_appends_one_conclusion_message_to_main() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let side = SideSession::open(&harness.session).await.unwrap();
        harness.set_responses(vec![faux_text_response("Side answer")]);
        side.prompt("Side question".to_string()).await.unwrap();

        let before = harness.session.messages().len();
        let stats_before = harness.session.get_session_stats();
        side.bring_back("Side answer").await.unwrap();

        let messages = harness.session.messages();
        assert_eq!(messages.len(), before + 1);
        let AgentMessage::Custom(object) = messages.last().unwrap() else {
            panic!("expected a custom message");
        };
        assert_eq!(
            object.get("customType").and_then(|value| value.as_str()),
            Some(SIDE_CONCLUSION_TYPE)
        );
        assert_eq!(
            object.get("content").and_then(|value| value.as_str()),
            Some("Side answer")
        );
        assert_eq!(
            object.get("display").and_then(|value| value.as_bool()),
            Some(true)
        );
        assert_eq!(
            messages
                .iter()
                .filter(|message| matches!(message, AgentMessage::Custom(object)
                    if object.get("customType").and_then(|value| value.as_str())
                        == Some(SIDE_CONCLUSION_TYPE)))
                .count(),
            1
        );

        // 不触发新 turn：assistant 消息数不变。
        assert_eq!(
            harness.session.get_session_stats().assistant_messages,
            stats_before.assistant_messages
        );
        side.close().await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_bring_back_waits_for_the_active_main_run() {
    run(async {
        let (wait_tool, notify) = WaitTool::make("released");
        let harness = create_harness(HarnessOptions {
            tools: Some(vec![wait_tool]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_tool_response(
                kiana_ai::providers::faux::faux_tool_call("wait", Default::default()),
                kiana_ai::types::StopReason::ToolUse,
            ),
            faux_text_response("done"),
        ]);

        let session = harness.session.clone();
        let run_handle = tokio::task::spawn_local(async move {
            session
                .prompt("Main question".to_string(), Default::default())
                .await
        });
        wait_for_event(&harness.events, "tool_execution_start").await;

        let side = SideSession::open(&harness.session).await.unwrap();
        side.bring_back("Side conclusion").await.unwrap();

        // 主任务还在跑：bring_back 没有打断它，也没有立刻多出结论消息。
        assert!(harness.session.is_streaming());
        assert!(!has_conclusion(&harness.session.messages()));

        notify.notify_one();
        run_handle.await.unwrap().unwrap();

        assert!(has_conclusion(&harness.session.messages()));
        side.close().await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn side_session_model_switch_and_stats_stay_separate() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let main_stats = harness.session.get_session_stats();
        let side = SideSession::open(&harness.session).await.unwrap();

        let model = harness.get_model(None).unwrap();
        let chosen = side.set_model(&model.provider, &model.id).await.unwrap();
        assert_eq!(chosen.provider, model.provider);
        assert_eq!(chosen.id, model.id);
        assert_eq!(side.model().unwrap().id, model.id);
        assert!(matches!(
            side.set_model("no-such-provider", "no-such-model").await,
            Err(SideSessionError::UnknownModel(_))
        ));

        let stats = side.stats();
        assert_eq!(stats.session_id, side.session_id());
        assert_ne!(stats.session_id, harness.session.session_id());
        let main_after = harness.session.get_session_stats();
        assert_eq!(main_after.session_id, main_stats.session_id);
        assert_eq!(main_after.total_messages, main_stats.total_messages);
        side.close().await;
        harness.cleanup();
    })
    .await;
}
