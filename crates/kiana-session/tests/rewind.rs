use crate::common;

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent, ThinkingContent,
};
use kiana_ext_api::events::{ExtensionEventKind, ExtensionEventResult, SessionBeforeTreeResult};
use kiana_ext_api::types::ExtensionFactory;
use kiana_session::agent_session::AgentSessionError;
use kiana_session::agent_session::checkpoint_mapping::CHECKPOINT_CUSTOM_TYPE;
use kiana_session::agent_session::rewind::{REWIND_NO_MAPPING_WARNING, RewindError, RewindMode};
use kiana_session::checkpoint::{CheckpointError, CheckpointOutcome};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::{RESTORE_COMMAND_USAGE, execute_restore};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::json;
use std::path::Path;

async fn fixture(data: &Path) -> (Harness, String, String, std::sync::Arc<tokio::sync::Notify>) {
    fixture_with_extensions(data, Vec::new()).await
}

async fn fixture_with_extensions(
    data: &Path,
    extension_factories: Vec<ExtensionFactory>,
) -> (Harness, String, String, std::sync::Arc<tokio::sync::Notify>) {
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().to_str().unwrap();
    let mut manager = SessionManager::create(cwd, data.to_str(), None).unwrap();
    manager
        .append_message(user_msg("Earlier question"))
        .unwrap();
    let parent = manager
        .append_message(assistant_msg("Earlier answer"))
        .unwrap();
    let turn = manager
        .append_message(user_msg("Rewind to this question"))
        .unwrap();
    manager
        .append_message(assistant_msg("Current answer"))
        .unwrap();
    let (wait_tool, notify) = WaitTool::make("unused");
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(workspace),
        session_manager: Some(manager),
        continuity: Some(ContinuityOptions::checkpoints_only(data.join("continuity"))),
        extension_factories,
        tools: Some(vec![wait_tool]),
        ..Default::default()
    })
    .await;
    (harness, parent, turn, notify)
}

#[tokio::test]
async fn combined_rewind_emits_cancellable_hooks_around_the_restore() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

    run(async {
        let data = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let after_calls = Arc::new(AtomicUsize::new(0));
        let extension = {
            let cancel = Arc::clone(&cancel);
            let after_calls = Arc::clone(&after_calls);
            factory(move |kiana| {
                let _ = kiana.on(
                    ExtensionEventKind::SessionBeforeTree,
                    standard(move |_, _| {
                        let cancel = cancel.load(SeqCst);
                        Box::pin(async move {
                            Ok(Some(ExtensionEventResult::SessionBeforeTree(
                                SessionBeforeTreeResult {
                                    cancel: Some(cancel),
                                    ..Default::default()
                                },
                            )))
                        })
                    }),
                );
                let _ = kiana.on(
                    ExtensionEventKind::SessionTree,
                    standard(move |_, _| {
                        after_calls.fetch_add(1, SeqCst);
                        Box::pin(async { Ok(None) })
                    }),
                );
            })
        };
        let (harness, parent, turn, _) =
            fixture_with_extensions(data.path(), vec![extension]).await;
        let file = harness.temp_dir.path().join("tracked");
        std::fs::write(&file, "before").unwrap();
        let sha = checkpoint(&harness, "before edit");
        record_mapping(&harness, &turn, &sha);
        std::fs::write(&file, "after").unwrap();
        record_agent_writes(&harness, &["tracked"]);
        let rewind = || {
            harness
                .session
                .rewind(&turn, RewindMode::CodeAndConversation)
        };

        assert!(rewind().await.unwrap().conversation.unwrap().cancelled);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
        assert_eq!(after_calls.load(SeqCst), 0);

        cancel.store(false, SeqCst);
        assert!(!rewind().await.unwrap().conversation.unwrap().cancelled);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
        assert_eq!(
            harness.session.session_manager().get_leaf_id(),
            Some(parent.as_str())
        );
        assert_eq!(after_calls.load(SeqCst), 1);
        harness.cleanup();
    })
    .await;
}

fn record_mapping(harness: &Harness, turn: &str, sha: &str) {
    harness.session.with_session_manager_mut(|manager| {
        manager
            .append_custom_entry(
                CHECKPOINT_CUSTOM_TYPE,
                Some(json!({
                    "schemaVersion": 1,
                    "commitSha": sha,
                    "turnEntryId": turn,
                    "toolCallId": "write-test",
                    "toolName": "write",
                    "createdAtMs": 1
                })),
            )
            .unwrap();
    });
}

fn checkpoint(harness: &Harness, reason: &str) -> String {
    let outcome = harness
        .session
        .checkpoint_manager()
        .unwrap()
        .ensure_checkpoint(harness.temp_dir.path(), reason)
        .unwrap();
    match outcome {
        CheckpointOutcome::Created(metadata) => metadata.commit,
        outcome => panic!("expected a new checkpoint, got {outcome:?}"),
    }
}

fn record_agent_writes(harness: &Harness, paths: &[&str]) {
    let cwd = harness.temp_dir.path();
    let mut ledger = harness
        .session
        .checkpoint_manager()
        .unwrap()
        .ledger(cwd)
        .unwrap();
    for path in paths {
        ledger.record_agent_write_file(cwd.join(path)).unwrap();
    }
    ledger.save().unwrap();
}

#[tokio::test]
async fn rewind_code_only_uses_mapping_and_preserves_user_and_untracked_files() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _, turn, _) = fixture(data.path()).await;
        let cwd = harness.temp_dir.path();
        for path in ["tracked", "user-edited"] {
            std::fs::write(cwd.join(path), "before").unwrap();
        }
        let earliest = checkpoint(&harness, "mapped");
        record_mapping(&harness, &turn, &earliest);
        for path in ["tracked", "user-edited"] {
            std::fs::write(cwd.join(path), "after").unwrap();
        }
        record_agent_writes(&harness, &["tracked", "user-edited"]);
        checkpoint(&harness, "later");
        std::fs::write(cwd.join("user-edited"), "user edit").unwrap();
        std::fs::write(cwd.join("untracked"), "user file").unwrap();
        let session = &harness.session;
        let leaf = session.session_manager().get_leaf_id().unwrap().to_owned();
        let file = session.session_file().unwrap();
        let bytes = std::fs::read(&file).unwrap();

        let preview = session.preview_rewind(&turn).unwrap();
        assert_eq!(preview.affected_files, ["tracked"]);
        assert_eq!(preview.skipped_user_edits, ["user-edited"]);
        assert_eq!(preview.skipped_no_ledger, ["untracked"]);
        assert_eq!(
            std::fs::read_to_string(cwd.join("tracked")).unwrap(),
            "after"
        );
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let report = session.rewind(&turn, RewindMode::CodeOnly).await.unwrap();
        assert_eq!(report.warning, None);
        assert!(report.conversation.is_none());
        let code = report.code.unwrap();
        assert_eq!(code.checkpoint.commit, earliest);
        assert_eq!(code.restored, ["tracked"]);
        assert_eq!(code.skipped_user_edits, ["user-edited"]);
        assert_eq!(code.skipped_no_ledger, ["untracked"]);
        assert_eq!(
            std::fs::read_to_string(cwd.join("tracked")).unwrap(),
            "before"
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("user-edited")).unwrap(),
            "user edit"
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("untracked")).unwrap(),
            "user file"
        );
        assert_eq!(session.session_manager().get_leaf_id(), Some(leaf.as_str()));
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rewind_legacy_session_without_mapping_restores_latest_with_warning() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _, turn, _) = fixture(data.path()).await;
        let file = harness.temp_dir.path().join("tracked");
        std::fs::write(&file, "before").unwrap();
        checkpoint(&harness, "legacy");
        std::fs::write(&file, "after").unwrap();
        record_agent_writes(&harness, &["tracked"]);
        let report = harness
            .session
            .rewind(&turn, RewindMode::CodeOnly)
            .await
            .unwrap();
        assert_eq!(report.warning, Some(REWIND_NO_MAPPING_WARNING));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "before");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rewind_conversation_restores_editor_and_keeps_prior_branch() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, parent, turn, _) = fixture(data.path()).await;
        let session = &harness.session;
        let file = harness.temp_dir.path().join("unchanged");
        std::fs::write(&file, "content").unwrap();
        let previous = session.session_manager().get_leaf_id().unwrap().to_owned();
        let report = session
            .rewind(&turn, RewindMode::ConversationOnly)
            .await
            .unwrap();
        assert_eq!(
            report.conversation.unwrap().editor_text.as_deref(),
            Some("Rewind to this question")
        );
        assert!(report.code.is_none());
        assert_eq!(
            session.session_manager().get_leaf_id(),
            Some(parent.as_str())
        );
        assert!(session.session_manager().get_entry(&previous).is_some());
        for invalid in [&previous, &turn, "missing"] {
            assert!(matches!(
                session.rewind(invalid, RewindMode::ConversationOnly).await,
                Err(RewindError::InvalidTurn(_))
            ));
        }
        assert_eq!(std::fs::read_to_string(file).unwrap(), "content");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rewind_both_commits_conversation_only_after_code_succeeds() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, parent, turn, _) = fixture(data.path()).await;
        let session = &harness.session;
        let file = harness.temp_dir.path().join("tracked");
        std::fs::write(&file, "before").unwrap();
        let sha = checkpoint(&harness, "target");
        std::fs::write(&file, "after").unwrap();
        record_agent_writes(&harness, &["tracked"]);
        let transcript = session.session_file().unwrap();

        assert!(matches!(
            session.preview_rewind(&turn),
            Err(RewindError::MissingMapping(_))
        ));
        assert!(matches!(
            session.rewind(&turn, RewindMode::CodeAndConversation).await,
            Err(RewindError::MissingMapping(_))
        ));
        record_mapping(&harness, &turn, &sha);
        let leaf = session.session_manager().get_leaf_id().unwrap().to_owned();
        let bytes = std::fs::read(&transcript).unwrap();
        let nested = harness.temp_dir.path().join("nested");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        std::fs::write(nested.join("file"), "nested").unwrap();
        assert!(matches!(
            session.rewind(&turn, RewindMode::CodeAndConversation).await,
            Err(RewindError::Checkpoint(
                CheckpointError::NestedRepository { .. }
            ))
        ));
        assert_eq!(session.session_manager().get_leaf_id(), Some(leaf.as_str()));
        assert_eq!(std::fs::read(&transcript).unwrap(), bytes);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
        std::fs::remove_dir_all(nested).unwrap();

        let report = session
            .rewind(&turn, RewindMode::CodeAndConversation)
            .await
            .unwrap();
        assert_eq!(report.code.unwrap().restored, ["tracked"]);
        assert_eq!(
            report.conversation.unwrap().editor_text.as_deref(),
            Some("Rewind to this question")
        );
        assert_eq!(
            session.session_manager().get_leaf_id(),
            Some(parent.as_str())
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rewind_rejects_while_streaming() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _, _, notify) = fixture(data.path()).await;
        // Pause the provider call, with a canonical user turn already available.
        harness.set_responses(vec![
            faux_tool_response(faux_tool_call("wait", Default::default()), StopReason::ToolUse),
            faux_text_response("done"),
        ]);
        let session = harness.session.clone();
        let prompt = tokio::task::spawn_local(async move {
            session.prompt("Pending".into(), Default::default()).await
        });
        wait_for_event(&harness.events, "tool_execution_start").await;
        let session = &harness.session;
        let file = session.session_file().unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let branch = session.session_manager().get_branch(None);
        let user = branch.iter().rev().find(|entry| matches!(entry, SessionEntry::Message(entry) if entry.message.role() == "user")).unwrap();
        for mode in [RewindMode::CodeOnly, RewindMode::ConversationOnly, RewindMode::CodeAndConversation] {
            assert!(matches!(
                session.rewind(user.id(), mode).await,
                Err(RewindError::Session(AgentSessionError::TreeWhileStreaming))
            ));
        }
        assert_eq!(std::fs::read(file).unwrap(), bytes);
        notify.notify_one();
        session.abort().await;
        let _ = prompt.await.unwrap();
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn restore_list_previews_and_confirms_historical_prefix() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _, _, _) = fixture(data.path()).await;
        let session = &harness.session;
        let target = harness.temp_dir.path().join("tracked");
        assert!(
            execute_restore(session, "list")
                .unwrap()
                .contains("No checkpoint")
        );
        std::fs::write(&target, "first").unwrap();
        let first = checkpoint(&harness, "first");
        std::fs::write(&target, "second").unwrap();
        let second = checkpoint(&harness, "second");
        record_agent_writes(&harness, &["tracked"]);
        let entries = session.list_checkpoints().unwrap();
        let list = execute_restore(session, "list").unwrap();
        assert!(
            list.lines()
                .next()
                .unwrap()
                .starts_with(&entries[0].short_sha)
        );
        assert!(list.contains(&entries[1].short_sha));
        assert!(execute_restore(session, "").unwrap().contains(&second));
        let prefix = &entries[1].short_sha;
        assert!(execute_restore(session, prefix).unwrap().contains(&first));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "second");
        for invalid in ["bogus", "list confirm", "confirm extra"] {
            assert_eq!(
                execute_restore(session, invalid).unwrap_err(),
                RESTORE_COMMAND_USAGE
            );
        }
        assert!(
            execute_restore(session, &format!("{prefix} confirm"))
                .unwrap()
                .contains(&first)
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "first");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn restore_rejects_ambiguous_prefix_even_when_display_is_truncated() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let (harness, _, _, _) = fixture(data.path()).await;
        let cwd = harness.temp_dir.path();
        let mut seen = std::collections::HashMap::new();
        for index in 0..17 {
            std::fs::write(cwd.join("tracked"), index.to_string()).unwrap();
            let sha = checkpoint(&harness, &index.to_string());
            let prefix = sha[..1].to_owned();
            if let Some(other) = seen.insert(prefix.clone(), sha.clone()) {
                let session = &harness.session;
                let manager = session.checkpoint_manager().unwrap();
                assert_eq!(manager.list_checkpoints(cwd, Some(1)).unwrap().len(), 1);
                let error = execute_restore(session, &format!("{prefix} confirm")).unwrap_err();
                assert!(
                    error.contains("ambiguous") && error.contains(&sha) && error.contains(&other),
                    "{error}"
                );
                assert_eq!(
                    std::fs::read_to_string(cwd.join("tracked")).unwrap(),
                    index.to_string()
                );
                harness.cleanup();
                return;
            }
        }
        panic!("17 hexadecimal prefixes must contain a collision");
    })
    .await;
}

#[tokio::test]
async fn rewind_strips_thinking_blocks_and_replay_signatures() {
    run(async {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap();
        let mut manager = SessionManager::create(cwd, data.path().to_str(), None).unwrap();
        manager
            .append_message(user_msg("Earlier question"))
            .unwrap();
        let parent = manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                AssistantMessage {
                    content: vec![
                        AssistantContentBlock::Thinking(ThinkingContent {
                            thinking: "earlier private reasoning".into(),
                            thinking_signature: Some("earlier-signature".into()),
                            ..Default::default()
                        }),
                        AssistantContentBlock::Text(TextContent {
                            text: "Earlier answer".into(),
                            text_signature: Some("earlier-text-signature".into()),
                            ..Default::default()
                        }),
                    ],
                    api: "anthropic-messages".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    stop_reason: StopReason::Stop,
                    timestamp: 1,
                    ..Default::default()
                },
            )))
            .unwrap();
        let turn = manager
            .append_message(user_msg("Rewind to this question"))
            .unwrap();
        let (wait_tool, _) = WaitTool::make("unused");
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            session_manager: Some(manager),
            continuity: Some(ContinuityOptions::checkpoints_only(
                data.path().join("continuity"),
            )),
            tools: Some(vec![wait_tool]),
            ..Default::default()
        })
        .await;
        harness
            .session
            .rewind(&turn, RewindMode::ConversationOnly)
            .await
            .unwrap();
        assert_eq!(
            harness.session.session_manager().get_leaf_id(),
            Some(parent.as_str())
        );
        let messages = harness.session.messages();
        let assistant = messages
            .iter()
            .find_map(|message| match message {
                AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
                _ => None,
            })
            .expect("rewound prefix keeps the earlier assistant answer");
        assert!(
            assistant
                .content
                .iter()
                .all(|block| !matches!(block, AssistantContentBlock::Thinking(_))),
            "thinking blocks must be stripped after rewind"
        );
        let text = assistant
            .content
            .iter()
            .find_map(|block| match block {
                AssistantContentBlock::Text(text) => Some(text),
                _ => None,
            })
            .unwrap();
        assert_eq!(text.text_signature, None);
        harness.cleanup();
    })
    .await;
}
