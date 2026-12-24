use crate::common;

use common::*;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::StopReason;
use kiana_session::agent_session::checkpoint_mapping::CHECKPOINT_CUSTOM_TYPE;
use kiana_session::continuity::ContinuityOptions;
use kiana_session_core::session_manager::{SessionEntry, SessionManager};

#[tokio::test]
async fn checkpoint_mapping_is_written_once_after_streaming_and_has_stable_payload() {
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
        assert!(session.checkpoint_mappings().is_empty());
        assert!(!std::fs::read_to_string(&file).unwrap().contains(CHECKPOINT_CUSTOM_TYPE));
        notify.notify_one();
        prompt.await.unwrap().unwrap();

        let mappings = session.checkpoint_mappings();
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
            Some(SessionEntry::Custom(custom)) if custom.custom_type == CHECKPOINT_CUSTOM_TYPE
        ));

        call.id = "write-two".into();
        harness.set_responses(vec![
            faux_tool_response(call, StopReason::ToolUse),
            faux_text_response("unchanged"),
        ]);
        notify.notify_one();
        session.prompt("No workspace changes".to_owned(), Default::default()).await.unwrap();
        assert_eq!(session.checkpoint_mappings(), mappings);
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
