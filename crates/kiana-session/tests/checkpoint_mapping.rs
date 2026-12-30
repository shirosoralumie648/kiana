use crate::common;

use common::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason};
use kiana_session::agent_session::checkpoint_mapping::CHECKPOINT_CUSTOM_TYPE;
use kiana_session::continuity::ContinuityOptions;
use kiana_session_core::session_manager::{SessionEntry, SessionManager};

#[tokio::test]
async fn checkpoint_mapping_is_durable_before_the_tool_and_reuses_unchanged_snapshot() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap();
        let manager = SessionManager::create(cwd, data.path().to_str(), None).unwrap();
        let (mut tool, notify) = WaitTool::make("done");
        tool.name = "write".to_owned();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            session_manager: Some(manager),
            continuity: Some(ContinuityOptions::checkpoints_only(data.path().join("state"))),
            tools: Some(vec![tool]),
            ..Default::default()
        })
        .await;
        let mut call = faux_tool_call("write", Default::default());
        call.id = "write-one".into();
        harness.set_responses(vec![
            faux_tool_response(call.clone(), StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        let session = harness.session.clone();
        let prompt = tokio::task::spawn_local(async move {
            session.prompt("First user turn".to_owned(), Default::default()).await
        });
        wait_for_event(&harness.events, "tool_execution_start").await;
        let session = &harness.session;
        let checkpoint = session.checkpoint_manager().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while checkpoint.latest_checkpoint(harness.temp_dir.path()).unwrap().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("checkpoint created before the blocked tool runs");
        let file = session.session_file().unwrap();
        assert!(session.is_streaming());
        let early_mappings = session.checkpoint_mappings();
        assert_eq!(early_mappings.len(), 1);
        let while_tool_runs = SessionManager::open(&file, None, None).unwrap();
        assert!(matches!(
            while_tool_runs.get_leaf_entry(),
            Some(SessionEntry::Custom(custom)) if custom.custom_type == CHECKPOINT_CUSTOM_TYPE
        ));
        notify.notify_one();
        prompt.await.unwrap().unwrap();

        let mappings = session.checkpoint_mappings();
        assert_eq!(mappings, early_mappings);
        let [mapping] = mappings.as_slice() else { panic!("{mappings:?}") };
        let branch = session.session_manager().get_branch(None);
        let user = branch.iter().find(|entry| {
            matches!(entry, SessionEntry::Message(entry) if entry.message.role() == "user")
        }).unwrap();
        assert_eq!(mapping.turn_entry_id, user.id());
        assert_eq!(mapping.tool_call_id, call.id);
        assert_eq!(mapping.tool_name, "write");
        let latest = session.checkpoint_manager().unwrap()
            .latest_checkpoint(harness.temp_dir.path()).unwrap().unwrap();
        assert_eq!(mapping.commit_sha, latest.commit);
        assert_eq!(mapping.created_at_ms, latest.last_touch_ms);
        let bytes = std::fs::read_to_string(&file).unwrap();
        let row = bytes.lines().find(|line| line.contains(CHECKPOINT_CUSTOM_TYPE)).unwrap();
        let expected = format!(
            r#"{{"type":"custom","customType":"kiana.checkpoint","data":{{"schemaVersion":1,"commitSha":"{}","turnEntryId":"{}","toolCallId":"write-one","toolName":"write","createdAtMs":{}}},"id":"#,
            mapping.commit_sha, mapping.turn_entry_id, mapping.created_at_ms,
        );
        assert!(row.starts_with(&expected), "{row}");
        let reloaded = SessionManager::open(&file, None, None).unwrap();
        assert!(matches!(
            reloaded.get_leaf_entry(),
            Some(SessionEntry::Message(message)) if message.message.role() == "assistant"
        ));
        let restored = reloaded.get_branch(None);
        let messages = restored.iter()
            .filter_map(SessionEntry::message)
            .collect::<Vec<_>>();
        assert_eq!(
            messages.iter().map(|message| message.role()).collect::<Vec<_>>(),
            ["system", "user", "assistant", "toolResult", "assistant"]
        );
        assert!(matches!(messages[0], AgentMessage::Standard(Message::System(system))
            if system.sections.as_ref().is_some_and(|sections| !sections.is_empty())));
        assert_eq!(Some(messages[0]), branch.iter().find_map(SessionEntry::message));
        let turn = restored.iter()
            .find(|entry| entry.id() == mapping.turn_entry_id)
            .expect("restored checkpoint turn");
        assert_eq!(turn.message(), Some(messages[1]));

        call.id = "write-two".into();
        harness.set_responses(vec![
            faux_tool_response(call, StopReason::ToolUse),
            faux_text_response("unchanged"),
        ]);
        notify.notify_one();
        session.prompt("No workspace changes".to_owned(), Default::default()).await.unwrap();
        let latest_mappings = session.checkpoint_mappings();
        assert_eq!(latest_mappings.len(), 2);
        assert_eq!(latest_mappings[0], mappings[0]);
        assert_eq!(latest_mappings[1].commit_sha, mappings[0].commit_sha);
        assert_ne!(latest_mappings[1].turn_entry_id, mappings[0].turn_entry_id);
        assert_eq!(latest_mappings[1].tool_call_id, "write-two");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failure_to_save_checkpoint_blocks_the_tool_before_it_can_run() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let state = data.path().join("state");
        // The manager cannot create a project repository under a regular file.
        let checkpoints = state.join("checkpoints");
        std::fs::create_dir_all(&checkpoints).unwrap();
        std::fs::write(checkpoints.join("projects"), "unavailable").unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(ContinuityOptions::checkpoints_only(state)),
            ..Default::default()
        })
        .await;
        harness
            .session
            .add_permission_rules([kiana_policy::PermissionRule::tool(
                "write",
                kiana_policy::RuleDecision::Allow,
            )]);
        let args = [
            ("path".to_owned(), "must-not-exist.txt".into()),
            ("content".to_owned(), "unexpected".into()),
        ]
        .into_iter()
        .collect();
        harness.set_responses(vec![
            faux_tool_response(faux_tool_call("write", args), StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("Write one file".to_owned(), Default::default())
            .await
            .unwrap();
        let result = get_tool_result(&harness, "write");
        assert!(result.is_error);
        assert!(
            get_message_text(&AgentMessage::Standard(Message::ToolResult(result)))
                .contains("无法保存回退快照")
        );
        assert!(!harness.temp_dir.path().join("must-not-exist.txt").exists());
        assert!(harness.session.checkpoint_mappings().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn checkpoint_mapping_ignores_legacy_custom_entries() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness.session.with_session_manager_mut(|manager| {
            manager
                .append_custom_entry("unrelated", Some(serde_json::json!({"x": 1})))
                .unwrap();
            manager
                .append_custom_entry(
                    CHECKPOINT_CUSTOM_TYPE,
                    Some(serde_json::json!({"commit": "previous-format"})),
                )
                .unwrap();
            manager
                .append_custom_entry(
                    CHECKPOINT_CUSTOM_TYPE,
                    Some(serde_json::json!({"schemaVersion": 2})),
                )
                .unwrap();
        });
        assert!(harness.session.checkpoint_mappings().is_empty());
        assert_eq!(
            harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .filter(|entry| matches!(entry, SessionEntry::Custom(_)))
                .count(),
            3
        );
        harness.cleanup();
    })
    .await;
}
