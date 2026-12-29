//! 第 11 周后半接线：恢复分类/修复、continuity（checkpoint/ledger/验收）的会话级测试。

use crate::common;

use std::sync::Arc;

use common::*;
use kiana_agent_core::types::AgentToolExecute;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, Message, StopReason, TextContent,
    TextKind, ToolCall, ToolCallKind, Usage, UsageCost, UserContent, UserContentBlock, UserMessage,
    UserRole,
};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventKind, ExtensionEventResult, MessageEndEventResult,
};
use kiana_ext_api::types::ExtensionApi;
use kiana_policy::PermissionMode;
use kiana_session::continuity::ContinuityOptions;
use kiana_session_core::recovery::{RecoveryClass, RecoveryContinuation};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

fn usage() -> Usage {
    Usage {
        input: 1,
        output: 1,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens: 2,
        cost: UsageCost::default(),
        web_search_requests: 0,
    }
}

fn user_message(text: &str, timestamp: i64) -> kiana_agent_core::AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp,
    }))
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ToolCall {
    ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: id.to_string(),
        name: name.to_string(),
        arguments: arguments
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    }
}

fn assistant_with_call(id: &str, name: &str, timestamp: i64) -> kiana_agent_core::AgentMessage {
    let arguments = json!({"path": "file.txt", "content": "hello"});
    kiana_agent_core::AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: vec![AssistantContentBlock::ToolCall(tool_call(
            id, name, arguments,
        ))],
        api: "anthropic-messages".to_string(),
        provider: "anthropic".to_string(),
        model: "test".to_string(),
        usage: usage(),
        stop_reason: StopReason::ToolUse,
        timestamp,
        ..Default::default()
    }))
}

fn manager_with(messages: Vec<kiana_agent_core::AgentMessage>) -> SessionManager {
    let mut manager = SessionManager::in_memory("/tmp/kiana-continuity-wiring", None, None)
        .expect("in-memory session");
    for message in messages {
        manager.append_message(message).expect("append");
    }
    manager
}

/// InterruptedTurn：会话构造时分类、在内存请求视图配对，冷打开不写 canonical。
#[tokio::test]
async fn interrupted_turn_is_repaired_before_agent_history() {
    run(async {
        let manager = manager_with(vec![
            user_message("write the file", 1),
            assistant_with_call("call-1", "write", 2),
        ]);
        let before_entries = manager.get_branch(None).len();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;

        assert_eq!(
            harness.session.recovery_classification(),
            Some(RecoveryClass::InterruptedTurn)
        );
        let tool_results: Vec<_> = harness
            .session
            .messages()
            .into_iter()
            .filter(|message| message.role() == "toolResult")
            .collect();
        assert_eq!(tool_results.len(), 1, "one synthetic result");
        let branch = harness.session.session_manager().get_branch(None);
        let canonical_results: Vec<_> = branch
            .iter()
            .filter_map(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Message(message) => {
                    (message.message.role() == "toolResult").then_some(message)
                }
                _ => None,
            })
            .collect();
        assert!(
            canonical_results.is_empty(),
            "cold open leaves canonical repair unwritten"
        );
        assert_eq!(branch.len(), before_entries, "cold open appends no entries");
        let continuation = harness
            .session
            .take_recovery_continuation()
            .expect("continuation");
        assert!(matches!(
            continuation,
            RecoveryContinuation::SyntheticToolResults { .. }
        ));
        assert!(
            harness.session.take_recovery_continuation().is_none(),
            "continuation is delivered once"
        );
        harness.cleanup();
    })
    .await;
}

/// InterruptedPrompt：尾部 user 的 entry id 稳定、canonical 不新增 user entry。
#[tokio::test]
async fn interrupted_prompt_exposes_a_single_replay_and_keeps_canonical() {
    run(async {
        let manager = manager_with(vec![user_message("finish the task", 1)]);
        let before = manager.get_branch(None).len();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.recovery_classification(),
            Some(RecoveryClass::InterruptedPrompt)
        );
        match harness.session.take_recovery_continuation() {
            Some(RecoveryContinuation::ReplayUser { entry_id, message }) => {
                assert!(!entry_id.is_empty());
                assert_eq!(message.role(), "user");
            }
            other => panic!("expected ReplayUser, got {other:?}"),
        }
        assert_eq!(
            harness.session.session_manager().get_branch(None).len(),
            before,
            "no new canonical user entry"
        );
        harness.cleanup();
    })
    .await;
}

/// continuity：mutating tool 前 checkpoint、成功后 ledger + acceptance 记录。
#[tokio::test]
async fn continuity_checkpoints_and_records_accepted_writes() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let workspace = tempfile::tempdir().expect("workspace");
        let settings_manager = SettingsManager::create(
            &workspace.path().to_string_lossy(),
            &state_dir.path().join("agent").to_string_lossy(),
        );
        let options = ContinuityOptions {
            state_dir: state_dir.path().to_path_buf(),
            execution: false, // 执行所有权有独立单测；这里聚焦 checkpoint/ledger/acceptance
            checkpoints: true,
            background: false,
            acceptance: true,
            ..ContinuityOptions::new(state_dir.path())
        };
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager),
            initial_active_tool_names: Some(vec!["write".to_string()]),
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::AcceptEdits);
        let cwd = harness.temp_dir.path().to_path_buf();
        let target = cwd.join("file.txt");
        harness.set_responses(vec![
            faux_tool_response(
                tool_call(
                    "call-1",
                    "write",
                    json!({"path": "file.txt", "content": "hello"}),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("write it".to_string(), Default::default())
            .await
            .expect("prompt");

        assert_eq!(std::fs::read_to_string(&target).expect("file"), "hello");
        let cwd = cwd.as_path();
        let manager = harness
            .session
            .checkpoint_manager()
            .expect("checkpoint manager");
        let metadata = manager
            .latest_checkpoint(cwd)
            .expect("read metadata")
            .expect("checkpoint created before mutating tool");
        assert!(!metadata.commit.is_empty());
        let ledger = manager.ledger(cwd).expect("ledger");
        assert!(
            ledger.entries().contains_key("file.txt"),
            "agent write recorded: {:?}",
            ledger.entries().keys().collect::<Vec<_>>()
        );

        let records = harness.session.acceptance_records();
        assert!(
            records.iter().any(|record| record.tool == "write"
                && record.receipt.tool_call_id == "call-1"
                && record.verify()),
            "runtime-stamped execution record: {records:?}"
        );
        let report = harness.session.evaluate_acceptance(&[
            "file:file.txt exists".to_string(),
            "file:file.txt non-empty".to_string(),
        ]);
        assert!(report.all_hold(), "{report:?}");
        assert!(
            harness.session.continuity_diagnostics().is_empty()
                || harness
                    .session
                    .continuity_diagnostics()
                    .iter()
                    .all(|line| !line.contains("checkpoint failed")),
            "{:?}",
            harness.session.continuity_diagnostics()
        );
        // 用户手改后 restore 必须跳过并报告。
        std::fs::write(cwd.join("file.txt"), "user edit").expect("user edit");
        let restore = harness
            .session
            .restore_checkpoint()
            .expect("restore")
            .expect("report");
        assert!(
            restore
                .skipped_user_edits
                .iter()
                .any(|path| path.contains("file.txt")),
            "{restore:?}"
        );
        harness.cleanup();
    })
    .await;
}

/// 连续开关关闭时所有入口都是 no-op，不创建状态目录。
#[tokio::test]
async fn continuity_is_off_by_default() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert!(!harness.session.continuity_enabled());
        assert!(harness.session.acceptance_records().is_empty());
        assert!(harness.session.checkpoint_manager().is_none());
        let report = harness
            .session
            .evaluate_acceptance(&["file:anything exists".to_string()]);
        assert!(!report.all_hold(), "offline acceptance is unverified");
        harness.cleanup();
    })
    .await;
}

/// 执行 claim 的生命周期是 per-run：一次 prompt 结束（成功）后 claim 释放，
/// Terminal 事件恰好发布一次；下一次 prompt 重新 acquire。
#[tokio::test]
async fn execution_claim_is_released_and_terminal_is_published_once_per_run() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = ContinuityOptions {
            state_dir: state_dir.path().to_path_buf(),
            execution: true,
            checkpoints: false,
            background: false,
            acceptance: false,
            ..ContinuityOptions::new(state_dir.path())
        };
        let harness = create_harness(HarnessOptions {
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("first done")]);
        harness
            .session
            .prompt("hello".to_string(), Default::default())
            .await
            .expect("first prompt");

        let executions = state_dir.path().join("executions");
        let state_file = std::fs::read_dir(&executions)
            .expect("executions dir")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
            .expect("state file");
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_file).expect("state")).expect("json");
        assert!(
            value.get("claim").is_none_or(serde_json::Value::is_null),
            "claim must be released at run terminal: {value}"
        );
        assert_eq!(value["terminalSeq"].as_u64(), Some(1), "{value}");
        let terminal_events = value["events"]
            .as_array()
            .expect("events")
            .iter()
            .filter(|event| event["kind"] == "terminal")
            .count();
        assert_eq!(
            terminal_events, 1,
            "terminal event is published exactly once"
        );

        // 第二次 run 重新取得 claim 并在结束时再次释放。
        harness.set_responses(vec![faux_text_response("second done")]);
        harness
            .session
            .prompt("again".to_string(), Default::default())
            .await
            .expect("second prompt");
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_file).expect("state")).expect("json");
        assert!(
            value.get("claim").is_none_or(serde_json::Value::is_null),
            "{value}"
        );
        assert_eq!(value["terminalSeq"].as_u64(), Some(2), "{value}");
        harness.cleanup();
    })
    .await;
}

/// `bash background=true`：父 turn 立即拿到 task id；任务在 turn 结束后继续；终态通知
/// 在下一轮 run 作为自定义消息进入请求。
#[tokio::test]
async fn bash_background_returns_task_id_and_delivers_terminal_notification() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = ContinuityOptions {
            state_dir: state_dir.path().to_path_buf(),
            execution: false,
            checkpoints: false,
            background: true,
            acceptance: false,
            ..ContinuityOptions::new(state_dir.path())
        };
        let harness = create_harness(HarnessOptions {
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_tool_response(
                tool_call(
                    "call-bg",
                    "bash",
                    json!({
                        "command": "sleep 0.2; echo background-done",
                        "background": true
                    }),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("started"),
        ]);
        harness
            .session
            .prompt("start it".to_string(), Default::default())
            .await
            .expect("prompt");

        // 父 turn 已结束，但任务还在运行/刚结束；解析工具结果里的 task id。
        let messages = common::json_text(&harness.session.messages()).expect("messages");
        let marker = "Background task started: ";
        let start = messages.find(marker).expect("background task id in tool result") + marker.len();
        let task_id: String = messages[start..]
            .chars()
            .take_while(|character| character.is_ascii_alphanumeric() || *character == '_' || *character == '-')
            .collect();
        assert!(task_id.starts_with("task_"), "{task_id}");

        let manager = harness
            .session
            .background_task_manager()
            .expect("background manager")
            .clone();
        let mut record = None;
        let mut last_seen = None;
        for _ in 0..100 {
            match manager.task(&task_id).await {
                Ok(Some(found)) => {
                    last_seen = Some(format!("{:?}", found.status));
                    if found.is_terminal() && found.notified {
                        record = Some(found);
                        break;
                    }
                }
                Ok(None) => last_seen = Some("missing".to_string()),
                Err(error) => last_seen = Some(format!("error: {error}")),
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let record = record.unwrap_or_else(|| {
            panic!(
                "background task completes after the parent turn (last={last_seen:?}, messages={})",
                common::json_text(&harness.session.messages()).expect("messages")
            )
        });
        assert_eq!(record.status.as_str(), "completed", "{record:?}");
        // 后台完成时也执行验收：即使没有 criterion，也必须留下显式报告（不会静默通过）。
        let terminal = record.terminal.as_ref().expect("terminal");
        let acceptance = terminal
            .acceptance
            .as_ref()
            .expect("background completion carries an acceptance report");
        assert_eq!(acceptance.status, kiana_session::acceptance::AcceptanceStatus::Unverified);
        let output = std::fs::read_to_string(&record.output_path).expect("output file");
        assert!(output.contains("background-done"), "{output:?}");
        assert!(
            harness.session.pending_background_notifications() >= 1,
            "terminal notification is queued for the parent session (notified={}, last_error={:?}, terminal={:?})",
            record.notified,
            manager.last_error(),
            record.terminal
        );

        // 下一轮 run 开始时通知作为自定义消息注入并持久化。
        harness.set_responses(vec![faux_text_response("noted")]);
        harness
            .session
            .prompt("continue".to_string(), Default::default())
            .await
            .expect("second prompt");
        let messages = common::json_text(&harness.session.messages()).expect("messages");
        assert!(messages.contains("kiana.background-task"), "{messages}");
        assert!(messages.contains(&task_id), "{messages}");
        // custom-role 投影只接受字符串/数组内容；object 会变成空 user turn。
        let value: serde_json::Value =
            serde_json::from_str(&messages).expect("messages JSON");
        let custom = value
            .as_array()
            .expect("messages")
            .iter()
            .find(|message| message["customType"] == "kiana.background-task")
            .expect("background notification message");
        assert!(
            custom["content"].is_string(),
            "notification content must be a string: {custom}"
        );
        assert_eq!(custom["details"]["taskId"].as_str(), Some(task_id.as_str()));
        assert_eq!(custom["details"]["terminalSeq"].as_u64(), Some(1));
        assert_eq!(
            harness.session.pending_background_notifications(),
            0,
            "notification is consumed exactly once"
        );
        harness.cleanup();
    })
    .await;
}

/// DegradedHistory：会话打开后任何 `refreshContext()`（树导航/压缩路径）都必须重新应用
/// 请求视图修复，孤儿 tool_result 不能重新进入 agent 历史。
#[tokio::test]
async fn degraded_history_repairs_survive_later_context_refreshes() {
    run(async {
        let mut manager = SessionManager::in_memory("/tmp/kiana-degraded-refresh", None, None)
            .expect("in-memory session");
        manager
            .append_message(user_message("hello", 1))
            .expect("user");
        manager
            .append_message(tool_result_message("orphan-call", 2))
            .expect("orphan result");
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.recovery_classification(),
            Some(RecoveryClass::DegradedHistory)
        );
        assert!(
            !harness
                .session
                .messages()
                .iter()
                .any(|message| message.role() == "toolResult"),
            "orphan tool result is removed from the request view on open"
        );
        // 模拟树导航/压缩后的刷新。
        harness.session.refresh_context();
        assert!(
            !harness
                .session
                .messages()
                .iter()
                .any(|message| message.role() == "toolResult"),
            "refresh must re-apply request view repairs"
        );
        harness.cleanup();
    })
    .await;
}

/// InterruptedPrompt：启动路径消费 continuation，恰好重放一次，canonical 不新增 user entry。
#[tokio::test]
async fn interrupted_prompt_replays_once_without_a_new_user_entry() {
    run(async {
        let manager = manager_with(vec![user_message("finish the task", 1)]);
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        let users_before = harness
            .session
            .session_manager()
            .get_branch(None)
            .iter()
            .filter(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Message(message) => {
                    message.message.role() == "user"
                }
                _ => false,
            })
            .count();
        harness.set_responses(vec![faux_text_response("finished")]);
        assert!(
            harness
                .session
                .resume_recovery_continuation()
                .await
                .expect("replay"),
            "first call replays"
        );
        assert!(
            !harness
                .session
                .resume_recovery_continuation()
                .await
                .expect("second call"),
            "continuation is delivered once"
        );
        let users_after = harness
            .session
            .session_manager()
            .get_branch(None)
            .iter()
            .filter(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Message(message) => {
                    message.message.role() == "user"
                }
                _ => false,
            })
            .count();
        assert_eq!(
            users_after, users_before,
            "replay must not append a new canonical user entry"
        );
        assert!(
            harness
                .session
                .messages()
                .iter()
                .any(|message| message.role() == "assistant"),
            "the replayed prompt was answered"
        );
        harness.cleanup();
    })
    .await;
}

/// round-20 #8：扩展在 `message_end` 改写重放用的 user 消息后，seed 仍必须被消费，
/// 不能追加第二条 canonical user entry。
#[tokio::test]
async fn interrupted_prompt_replay_survives_a_message_end_user_replacement() {
    run(async {
        let manager = manager_with(vec![user_message("finish the task", 1)]);
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            extension_factories: vec![factory(|kiana: Arc<dyn ExtensionApi>| {
                let _ =
                    kiana.on(
                        ExtensionEventKind::MessageEnd,
                        standard(move |event, _ctx| {
                            Box::pin(async move {
                                if let ExtensionEvent::MessageEnd(message_end) = event
                                    && let kiana_agent_core::AgentMessage::Standard(Message::User(
                                        user,
                                    )) = &message_end.message
                                {
                                    let mut replacement = user.clone();
                                    replacement.content =
                                        UserContent::Text("rewritten replay prompt".to_string());
                                    return Ok(Some(ExtensionEventResult::MessageEnd(
                                        MessageEndEventResult {
                                            message: Some(
                                                kiana_agent_core::AgentMessage::Standard(
                                                    Message::User(replacement),
                                                ),
                                            ),
                                        },
                                    )));
                                }
                                Ok(None)
                            })
                        }),
                    );
            })],
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("finished")]);
        assert!(
            harness
                .session
                .resume_recovery_continuation()
                .await
                .expect("replay"),
            "first call replays"
        );
        let users = harness
            .session
            .session_manager()
            .get_branch(None)
            .iter()
            .filter(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Message(message) => {
                    message.message.role() == "user"
                }
                _ => false,
            })
            .count();
        assert_eq!(
            users, 1,
            "replacement must not append a duplicate user entry"
        );
        // round-21 #10：替换值必须落进会话投影（context_edit），刷新/恢复后不能回到原文。
        let context = harness
            .session
            .with_session_manager_mut(|manager| manager.build_session_context());
        let user_text = context
            .messages
            .iter()
            .find_map(|message| match message {
                kiana_agent_core::AgentMessage::Standard(Message::User(user)) => Some(
                    kiana_ai::utils::text::content_text_user_content(&user.content, "\n"),
                ),
                _ => None,
            })
            .expect("replayed user message");
        assert_eq!(user_text, "rewritten replay prompt");
        harness.cleanup();
    })
    .await;
}

fn tool_result_message(tool_call_id: &str, timestamp: i64) -> kiana_agent_core::AgentMessage {
    use kiana_ai::types::{ToolResultMessage, ToolResultRole};
    kiana_agent_core::AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: tool_call_id.to_string(),
        tool_name: "write".to_string(),
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: "orphan".to_string(),
            text_signature: None,
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp,
        duration_ms: None,
    }))
}

/// checkpoint prune 在生产路径：`ContinuityRuntime::begin_session` 会话启动时按
/// RetentionPolicy 清理可证明已删除的项目，活跃项目保留。
#[tokio::test]
async fn session_startup_prunes_orphaned_checkpoints_but_keeps_active_ones() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let manager = kiana_session::checkpoint::CheckpointManager::new(
            state_dir.path().join("checkpoints"),
            kiana_session::checkpoint::CheckpointOptions::default(),
        );
        let root = state_dir.path().join("projects-root");
        std::fs::create_dir_all(&root).expect("root");
        let deleted = root.join("deleted");
        std::fs::create_dir_all(&deleted).expect("deleted project");
        std::fs::write(deleted.join("a.txt"), "a\n").expect("file");
        manager
            .ensure_checkpoint(&deleted, "turn-1")
            .expect("checkpoint");
        let active = root.join("active");
        std::fs::create_dir_all(&active).expect("active project");
        std::fs::write(active.join("a.txt"), "a\n").expect("file");
        manager
            .ensure_checkpoint(&active, "turn-1")
            .expect("checkpoint");

        // 删除项目并留下非空父目录（证明“目录被删除”而不是“卷未挂载”）。
        std::fs::remove_dir_all(&deleted).expect("delete project");
        std::fs::write(root.join("sibling.txt"), "sibling").expect("sibling");

        // 把被删除项目的 lastTouchMs 改成 0，确保 retention 过期。
        let checkpoints = state_dir.path().join("checkpoints");
        for project in std::fs::read_dir(checkpoints.join("projects")).expect("projects") {
            let project = project.expect("entry").path();
            let Some(meta_dir) = project.join("meta").is_dir().then(|| project.join("meta")) else {
                continue;
            };
            for meta in std::fs::read_dir(&meta_dir).expect("meta") {
                let path = meta.expect("meta entry").path();
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let mut value: serde_json::Value = serde_json::from_str(&text).expect("meta json");
                if value["workdir"]
                    .as_str()
                    .is_some_and(|workdir| workdir.contains("deleted"))
                {
                    value["lastTouchMs"] = serde_json::json!(0);
                    std::fs::write(&path, serde_json::to_vec(&value).expect("json"))
                        .expect("write");
                }
            }
        }

        let runtime = kiana_session::continuity::ContinuityRuntime::new(ContinuityOptions {
            execution: false,
            checkpoints: true,
            background: false,
            acceptance: false,
            ..ContinuityOptions::new(state_dir.path())
        });
        runtime.begin_session("prune-session").expect("begin");
        assert!(
            runtime
                .diagnostics()
                .iter()
                .any(|line| line.contains("checkpoint prune")),
            "{:?}",
            runtime.diagnostics()
        );
        let remaining: Vec<_> = std::fs::read_dir(checkpoints.join("projects"))
            .expect("projects")
            .flatten()
            .map(|entry| entry.path())
            .collect();
        // 活跃项目保留；被删除项目被移除（只可能剩下 active 的目录）。
        assert_eq!(remaining.len(), 1, "{remaining:?}");
        assert!(active.exists(), "active workdir untouched");
    })
    .await;
}

/// 启动 sweep（生产入口 `AgentSession::sweep_background_tasks`）：上个进程崩溃留下的
/// Running durable 记录必须 terminalize 并投递一次终态通知。
#[tokio::test]
async fn startup_sweep_terminalizes_durable_records_from_a_crashed_process() {
    use kiana_session::background::DurableTaskJournal;
    use kiana_session::background::journal::{
        BackgroundTaskJournal, BackgroundTaskRecord, BackgroundTaskStatus,
    };

    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let output_path = state_dir.path().join("crashed.output");
        std::fs::write(&output_path, "partial").expect("output");
        // 模拟进程 A 保存 Running 记录后崩溃（不调用 finish）。
        let journal = DurableTaskJournal::new(state_dir.path().join("background"));
        journal
            .save(BackgroundTaskRecord {
                version: 1,
                task_id: "task_crashed".to_string(),
                parent_session_id: "crashed-session".to_string(),
                parent_turn_id: "turn-1".to_string(),
                tool: "bash".to_string(),
                description: None,
                status: BackgroundTaskStatus::Running,
                terminal_seq: 0,
                terminal: None,
                output_path: output_path.to_string_lossy().into_owned(),
                output_bytes: 7,
                output_truncated: false,
                notified: false,
                attempts: 1,
                created_at_ms: 1,
                updated_at_ms: 1,
                pid: Some(std::process::id()),
                process_start_token: None,
                work_backed: false,
                work_id: None,
                run_id: None,
                scope_work_id: None,
                scope_work_uid: None,
            })
            .await
            .expect("save");

        // 进程 B：新会话使用同一个 state dir，启动 sweep 接管 durable 记录。
        let harness = create_harness(HarnessOptions {
            continuity: Some(ContinuityOptions {
                state_dir: state_dir.path().to_path_buf(),
                execution: false,
                checkpoints: false,
                background: true,
                acceptance: false,
                ..ContinuityOptions::new(state_dir.path())
            }),
            ..Default::default()
        })
        .await;
        let report = harness
            .session
            .sweep_background_tasks()
            .await
            .expect("sweep")
            .expect("background enabled");
        assert_eq!(report.terminalized, vec!["task_crashed".to_string()]);
        let manager = harness
            .session
            .background_task_manager()
            .expect("background manager")
            .clone();
        let record = manager
            .task("task_crashed")
            .await
            .expect("load")
            .expect("record");
        assert!(record.is_terminal());
        assert_eq!(record.status, BackgroundTaskStatus::Interrupted);
        assert!(record.notified);
        assert!(harness.session.pending_background_notifications() >= 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn explicit_settings_disable_keeps_continuity_off() {
    run(async {
        // `continuity: false` 由 sdk 解析成 `continuity_disabled`：即使没有显式
        // ContinuityOptions，也不能再走环境变量回退。
        let harness = create_harness(HarnessOptions {
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        assert!(!harness.session.continuity_enabled());
        harness.cleanup();
    })
    .await;
}

// ---------------------------------------------------------------------------
// #257：冷打开严格零写入、四态凭据折叠、重复护栏、.partial 与自动继续预算
// ---------------------------------------------------------------------------

use kiana_agent_core::AgentMessage;
use kiana_policy::{PermissionRule, RuleDecision};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    ExternalPermissionFuture, ExternalPermissionHandler, InterruptedState,
};
use kiana_session::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind,
    ApprovalDecisionRecord, ApprovalRecord, decision_data, now_ms, request_data,
};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const AUTO_CONTINUE_TYPE: &str = "kiana.interruption-auto";
const DISPATCH_TYPE: &str = "kiana.tool-dispatch";
const WAIT_TYPE: &str = "kiana.approval-wait";

fn disk_session(cwd: &Path) -> (SessionManager, PathBuf) {
    let dir = cwd.join("sessions");
    fs::create_dir_all(&dir).expect("sessions dir");
    let manager =
        SessionManager::create(&cwd.to_string_lossy(), Some(&dir.to_string_lossy()), None)
            .expect("create session");
    let file = PathBuf::from(manager.get_session_file().expect("session file"));
    (manager, file)
}

fn open_disk(file: &Path) -> SessionManager {
    SessionManager::open(&file.to_string_lossy(), None, None).expect("open session")
}

fn user_now(text: &str) -> AgentMessage {
    user_message(text, now_ms() as i64)
}

fn assistant_calls(calls: Vec<ToolCall>) -> AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: calls
            .into_iter()
            .map(AssistantContentBlock::ToolCall)
            .collect(),
        api: "anthropic-messages".to_string(),
        provider: "anthropic".to_string(),
        model: "test".to_string(),
        usage: usage(),
        stop_reason: StopReason::ToolUse,
        timestamp: now_ms() as i64,
        ..Default::default()
    }))
}

fn tool_result_text(id: &str, name: &str, text: &str, is_error: bool) -> AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::ToolResult(
        kiana_ai::types::ToolResultMessage {
            role: kiana_ai::types::ToolResultRole::ToolResult,
            tool_call_id: id.to_string(),
            tool_name: name.to_string(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: text.to_string(),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error,
            timestamp: now_ms() as i64,
            duration_ms: None,
        },
    ))
}

fn push_custom(manager: &mut SessionManager, kind: &str, data: Value) {
    manager
        .append_custom_entry(kind, Some(data))
        .expect("custom entry");
}

fn push_request(manager: &mut SessionManager, approval_id: &str, call_id: &str, expires: u64) {
    let record = ApprovalRecord {
        approval_id: approval_id.into(),
        work_uid: None,
        work_id: 0,
        run_id: "run-1".into(),
        tool_call_id: call_id.into(),
        tool: "bash".into(),
        prompt: "run".into(),
        reason: "test".into(),
        args_digest: "d".into(),
        resource_scope: json!({}),
        created_at_ms: 1_000,
        expires_at_ms: expires,
        policy_version: 1,
        profile_hash: None,
        permission_mode: "default".into(),
    };
    let mut data = request_data(&record);
    data["expiresAtMs"] = json!(expires.min(9_007_199_254_740_991));
    push_custom(manager, APPROVAL_REQUEST_CUSTOM_TYPE, data);
}

fn push_decision(manager: &mut SessionManager, approval_id: &str, kind: ApprovalDecisionKind) {
    let record = ApprovalDecisionRecord {
        approval_id: approval_id.into(),
        decision: kind,
        decided_by: "user".into(),
        decided_at_ms: 2_000,
        reason: None,
    };
    push_custom(
        manager,
        APPROVAL_DECISION_CUSTOM_TYPE,
        decision_data(&record),
    );
}

fn thinking_entries(entries: &[SessionEntry]) -> usize {
    entries
        .iter()
        .filter(|e| matches!(e, SessionEntry::ThinkingLevelChange(_)))
        .count()
}

async fn open_sdk_on_disk(
    fixture: &crate::session_support::SdkFixture,
    file: &Path,
    continuity_disabled: bool,
) -> kiana_session::agent_session::AgentSession {
    let loader = crate::session_support::empty_loader(
        &fixture.cwd,
        &fixture.agent_dir,
        &fixture.settings_manager,
    )
    .await;
    let state_dir = fixture.temp_dir.path().join("continuity-state");
    let mut opts = ContinuityOptions::new(&state_dir);
    opts.execution = false;
    opts.background = false;
    opts.checkpoints = false;
    let opened =
        kiana_session::sdk::create_agent_session(kiana_session::sdk::CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: fixture.model(Some("faux-1")),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            resource_loader: Some(loader),
            session_manager: Some(open_disk(file)),
            continuity: (!continuity_disabled).then_some(opts),
            ..Default::default()
        })
        .await
        .expect("sdk open");
    opened.session
}

#[tokio::test]
async fn cold_open_never_writes_canonical_jsonl_for_interrupted_states() {
    crate::session_support::run(async {
        let root = tempfile::tempdir().unwrap();
        for variant in ["user", "tool_call", "degraded"] {
            let cwd = root.path().join(variant);
            fs::create_dir_all(&cwd).unwrap();
            let (mut manager, file) = disk_session(&cwd);
            manager.append_message(user_now("保留这条原问题")).unwrap();
            if variant != "user" {
                manager
                    .append_message(assistant_with_call("dangling-1", "write", 2))
                    .unwrap();
            }
            if variant == "degraded" {
                manager
                    .append_message(tool_result_message("dangling-1", 3))
                    .unwrap();
                manager
                    .append_message(tool_result_message("orphan-1", 4))
                    .unwrap();
            }
            drop(manager);
            let before = fs::read(&file).unwrap();
            let fixture = crate::session_support::sdk_fixture(None).await;
            for continuity_disabled in [true, false] {
                let session = open_sdk_on_disk(&fixture, &file, continuity_disabled).await;
                assert_eq!(fixture.faux.state().call_count(), 0);
                assert!(session.interrupted_task().is_some(), "{variant} task");
                assert_eq!(fs::read(&file).unwrap(), before);
                assert_eq!(
                    thinking_entries(&session.session_manager().get_branch(None)),
                    0
                );
                if variant == "user" {
                    assert!(
                        session.take_recovery_continuation().is_some(),
                        "explicit continuation material preserved"
                    );
                    assert_eq!(fs::read(&file).unwrap(), before);
                }
                if variant == "tool_call" {
                    assert_eq!(
                        session
                            .messages()
                            .iter()
                            .filter(|m| m.role() == "toolResult")
                            .count(),
                        1,
                        "dangling call answered in memory"
                    );
                }
                if variant == "degraded" {
                    assert_eq!(
                        session.recovery_classification(),
                        Some(RecoveryClass::DegradedHistory)
                    );
                    assert_eq!(
                        session
                            .messages()
                            .iter()
                            .filter(|m| m.role() == "toolResult")
                            .count(),
                        1,
                        "orphan removed and duplicate collapsed in memory view"
                    );
                }
                session.refresh_context();
                let deadline = tokio::time::Instant::now() + Duration::from_millis(100);
                while tokio::time::Instant::now() < deadline {
                    tokio::task::yield_now().await;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert_eq!(
                    fs::read(&file).unwrap(),
                    before,
                    "{variant} .jsonl unchanged after startup window"
                );
                assert_eq!(fixture.faux.state().call_count(), 0);
                session.dispose();
                drop(session);
            }
        }
    })
    .await;
}

#[tokio::test]
async fn thinking_level_backfill_happens_on_first_real_run_only() {
    crate::session_support::run(async {
        let dir = tempfile::tempdir().unwrap();
        let (mut manager, file) = disk_session(dir.path());
        manager
            .append_message(user_now("旧会话缺 thinking 元数据"))
            .unwrap();
        drop(manager);
        let before = fs::read(&file).unwrap();

        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        assert_eq!(
            thinking_entries(&harness.session.session_manager().get_branch(None)),
            0
        );
        assert_eq!(fs::read(&file).unwrap(), before);

        harness.set_responses(vec![faux_text_response("第一次回复")]);
        tokio::time::timeout(
            Duration::from_secs(20),
            harness.session.prompt("hi".into(), Default::default()),
        )
        .await
        .expect("first real run finishes")
        .expect("first real run");
        assert_eq!(
            thinking_entries(&harness.session.session_manager().get_branch(None)),
            1,
            "first real run backfills one ThinkingLevelChange"
        );
        harness.cleanup();
        drop(harness);

        let harness2 = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        assert_eq!(
            thinking_entries(&harness2.session.session_manager().get_branch(None)),
            1
        );
        let after_reopen = fs::read(&file).unwrap();
        harness2.cleanup();
        drop(harness2);
        assert_eq!(fs::read(&file).unwrap(), after_reopen);
    })
    .await;
}

#[tokio::test]
async fn four_state_step_fold_ignores_wall_clock_ttl_and_uses_durable_markers() {
    crate::session_support::run(async {
        let dir = tempfile::tempdir().unwrap();
        let (mut manager, file) = disk_session(dir.path());
        manager.append_message(user_now("检查所有步骤")).unwrap();
        let calls = vec![
            tool_call("c_ok", "bash", json!({"command": "echo\n  ok"})),
            tool_call("c_err", "bash", json!({"command": "false"})),
            tool_call("c_wait", "bash", json!({"command": "touch wait.txt"})),
            tool_call("c_deny", "bash", json!({"command": "touch deny.txt"})),
            tool_call("c_exp", "bash", json!({"command": "touch exp.txt"})),
            tool_call("c_app_no_exec", "bash", json!({"command": "touch app.txt"})),
            tool_call("c_unk", "bash", json!({"command": "touch unk.txt"})),
            tool_call("c_legacy", "bash", json!({"command": "touch legacy.txt"})),
        ];
        manager.append_message(assistant_calls(calls)).unwrap();
        push_custom(&mut manager, DISPATCH_TYPE, json!({"toolCallId": "c_ok"}));
        push_custom(&mut manager, DISPATCH_TYPE, json!({"toolCallId": "c_err"}));
        for (id, phase) in [("c_wait", "begin"), ("c_wait", "end")] {
            push_custom(
                &mut manager,
                WAIT_TYPE,
                json!({"toolCallId": id, "phase": phase}),
            );
        }
        push_request(&mut manager, "a_deny", "c_deny", 9_999_999_999_999);
        push_decision(&mut manager, "a_deny", ApprovalDecisionKind::Denied);
        push_request(&mut manager, "a_exp", "c_exp", 1_000);
        push_request(&mut manager, "a_app", "c_app_no_exec", 9_999_999_999_999);
        push_decision(&mut manager, "a_app", ApprovalDecisionKind::Approved);
        push_custom(&mut manager, DISPATCH_TYPE, json!({"toolCallId": "c_unk"}));
        manager
            .append_message(tool_result_text("c_ok", "bash", "ok\nsecond line", false))
            .unwrap();
        manager
            .append_message(tool_result_text("c_err", "bash", "exit 1", true))
            .unwrap();
        drop(manager);

        let before = fs::read(&file).unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().expect("task");
        let states: Vec<&str> = task.steps.iter().map(|s| s.state.as_str()).collect();
        assert_eq!(
            states,
            vec![
                "completed",
                "failed",
                "not_executed",
                "not_executed",
                "not_executed",
                "not_executed",
                "unknown",
                "unknown",
            ]
        );
        assert_eq!(task.steps[0].summary, "ok second line");
        assert!(task.steps[2].summary.contains("touch wait.txt"));
        assert!(!task.steps[2].summary.contains('\n'));
        assert!(task.steps.iter().all(|s| !s.summary.contains('\n')));
        assert_eq!(fs::read(&file).unwrap(), before);
        harness.cleanup();
    })
    .await;
}

struct DenySpy {
    calls: AtomicUsize,
}

impl ExternalPermissionHandler for DenySpy {
    fn decide(
        &self,
        _request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(PermissionPromptOutcome::Deny {
                message: "spy denied".into(),
                interrupt: false,
                tool_use_id: None,
            })
        })
    }
}

#[tokio::test]
async fn repeat_guard_blocks_completed_and_unknown_once_with_normal_permission_second_time() {
    crate::session_support::run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let (mut manager, file) = disk_session(&cwd);
        manager.append_message(user_now("跑命令")).unwrap();
        manager
            .append_message(assistant_calls(vec![
                tool_call("s_done", "bash", json!({"command": "echo already"})),
                tool_call("s_unk", "bash", json!({"command": "touch out.txt"})),
                tool_call("s_ro", "read", json!({"path": "README.md"})),
            ]))
            .unwrap();
        push_custom(&mut manager, DISPATCH_TYPE, json!({"toolCallId": "s_unk"}));
        push_custom(&mut manager, DISPATCH_TYPE, json!({"toolCallId": "s_done"}));
        manager
            .append_message(tool_result_text("s_done", "bash", "already", false))
            .unwrap();
        manager
            .append_message(tool_result_text("s_ro", "read", "hi", false))
            .unwrap();
        drop(manager);
        fs::write(cwd.join("README.md"), "hi").unwrap();

        let harness = create_harness(HarnessOptions {
            temp_dir: Some(dir),
            session_manager: Some(open_disk(&file)),
            initial_active_tool_names: Some(vec!["read".into(), "bash".into()]),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Default);
        session.add_permission_rules([
            PermissionRule::tool("bash", RuleDecision::Ask),
            PermissionRule::tool("read", RuleDecision::Allow),
        ]);
        let spy = Arc::new(DenySpy {
            calls: AtomicUsize::new(0),
        });
        session.set_external_permission_handler(Some(spy.clone()));
        let task = session.interrupted_task().unwrap();
        assert_eq!(task.steps[0].state, InterruptedState::Completed);
        assert_eq!(task.steps[1].state, InterruptedState::Unknown);
        session.prepare_interrupted_task(&task).unwrap();

        let call = |id: &str, cmd: &str, extra: Value| {
            let mut args = json!({"command": cmd});
            if let Some(obj) = extra.as_object() {
                for (k, v) in obj {
                    args[k] = v.clone();
                }
            }
            faux_tool_response(
                ToolCall {
                    kind_tool_call: ToolCallKind::ToolCall,
                    id: id.to_string(),
                    name: "bash".to_string(),
                    arguments: args.as_object().unwrap().clone().into_iter().collect(),
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                },
                StopReason::ToolUse,
            )
        };
        harness.set_responses(vec![
            call("b1", "touch out.txt", json!({})),
            call("b2", "echo already", json!({})),
            call("b3", "touch out.txt", json!({"timeout": 99})),
            faux_text_response("done"),
        ]);
        tokio::time::timeout(
            Duration::from_secs(20),
            session.prompt("继续".into(), Default::default()),
        )
        .await
        .expect("run finishes")
        .expect("prompt ok");

        assert_eq!(
            spy.calls.load(Ordering::SeqCst),
            1,
            "only Unknown attempt 2 reaches permission Ask"
        );
        assert!(
            !cwd.join("out.txt").exists(),
            "permission denied second attempt does not execute"
        );
        let results: Vec<String> = session
            .messages()
            .iter()
            .filter(|m| m.role() == "toolResult")
            .map(common::get_message_text)
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|t| t.contains("Verify the current result"))
                .count(),
            2,
            "Completed and first Unknown blocked with hint: {results:?}"
        );

        // 未 prepare 的普通 run 不触发护栏（Completed 命令也可进权限层）。
        harness.set_responses(vec![
            call("b5", "echo already", json!({})),
            faux_text_response("after"),
        ]);
        tokio::time::timeout(
            Duration::from_secs(20),
            session.prompt("再来".into(), Default::default()),
        )
        .await
        .expect("second run finishes")
        .expect("second prompt ok");
        assert_eq!(spy.calls.load(Ordering::SeqCst), 2);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn partial_sidecar_lifecycle_and_anchor_binding() {
    crate::session_support::run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let (mut manager, file) = disk_session(&cwd);
        manager.append_message(user_now("讲半截故事")).unwrap();
        drop(manager);
        let partial_path = PathBuf::from(format!("{}.partial", file.to_string_lossy()));

        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            stream_fn: Some(Arc::new(move |_m, _c, _o| {
                let s = kiana_ai::event_stream::AssistantMessageEventStream::new();
                let partial = AssistantMessage {
                    role: AssistantRole::Assistant,
                    content: vec![AssistantContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: "半截故事开头".into(),
                        text_signature: None,
                    })],
                    api: "anthropic-messages".into(),
                    provider: "anthropic".into(),
                    model: "test".into(),
                    usage: usage(),
                    stop_reason: StopReason::Pending,
                    ..Default::default()
                };
                s.push(kiana_ai::types::AssistantMessageEvent::Start {
                    partial: Box::new(AssistantMessage {
                        content: Vec::new(),
                        ..partial.clone()
                    }),
                })
                .unwrap();
                s.push(kiana_ai::types::AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: "半截故事开头".into(),
                    partial: Box::new(partial.clone()),
                })
                .unwrap();
                let error_msg = AssistantMessage {
                    stop_reason: StopReason::Error,
                    error_message: Some("stream cut".into()),
                    ..partial
                };
                s.push(kiana_ai::types::AssistantMessageEvent::Error {
                    reason: kiana_ai::types::ErrorReason::Error,
                    error: Box::new(error_msg),
                })
                .unwrap();
                Box::pin(async move { Ok(s) })
            })),
            ..Default::default()
        })
        .await;
        let _ = tokio::time::timeout(
            Duration::from_secs(20),
            harness.session.prompt("继续讲".into(), Default::default()),
        )
        .await
        .expect("prompt finishes");
        assert!(partial_path.exists(), ".partial written on stream error");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&partial_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let after_prompt = fs::read(&file).unwrap();
        harness.cleanup();
        drop(harness);

        let reopened = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = reopened
            .session
            .interrupted_task()
            .expect("task after reopen");
        let shown = reopened
            .session
            .interrupted_partial(&task)
            .expect("partial visible");
        assert!(shown.contains("半截故事开头"), "got {shown}");
        assert!(
            !reopened
                .session
                .messages()
                .iter()
                .any(|m| common::get_message_text(m).contains("半截故事开头"))
        );
        assert_eq!(fs::read(&file).unwrap(), after_prompt);

        // anchor 指向 user 之前的非法位置时不展示。
        let raw: Value =
            kiana_json::parse_native(&fs::read_to_string(&partial_path).unwrap()).unwrap();
        let mut bad = raw.clone();
        bad["anchor"] = json!("nonexistent-entry");
        fs::write(&partial_path, kiana_json::stringify(&bad)).unwrap();
        assert!(reopened.session.interrupted_partial(&task).is_none());
        fs::write(&partial_path, kiana_json::stringify(&raw)).unwrap();

        reopened
            .session
            .dismiss_interrupted_task(&task)
            .expect("dismiss");
        assert!(!partial_path.exists(), "dismiss removes .partial");
        assert!(reopened.session.interrupted_partial(&task).is_none());
        reopened.cleanup();
        drop(reopened);

        // 正常完成回复也清理残留 .partial。
        let h2 = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        fs::write(&partial_path, br#"{"v":1}"#).unwrap();
        h2.set_responses(vec![faux_text_response("正常回复")]);
        tokio::time::timeout(
            Duration::from_secs(20),
            h2.session.prompt("新问题".into(), Default::default()),
        )
        .await
        .expect("normal run finishes")
        .unwrap();
        assert!(!partial_path.exists(), "normal completion removes .partial");
        h2.cleanup();
    })
    .await;
}

#[tokio::test]
async fn auto_continue_budget_and_freshness_cas() {
    crate::session_support::run(async {
        let dir = tempfile::tempdir().unwrap();
        let (mut manager, file) = disk_session(dir.path());
        manager.append_message(user_now("新鲜任务")).unwrap();
        drop(manager);

        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert!(harness.session.interruption_auto_budget_ok(&task));
        assert_eq!(harness.session.record_auto_continue(&task), Ok(true));
        assert_eq!(harness.session.record_auto_continue(&task), Ok(true));
        assert_eq!(harness.session.record_auto_continue(&task), Ok(false));
        assert!(!harness.session.interruption_auto_budget_ok(&task));
        let count = harness
            .session
            .session_manager()
            .get_branch(None)
            .iter()
            .filter(|e| matches!(e, SessionEntry::Custom(c) if c.custom_type == AUTO_CONTINUE_TYPE))
            .count();
        assert_eq!(count, 2, "CAS budget caps at 2 entries");
        harness.cleanup();

        // 超过 1 小时的任务：0 写入。
        let old_dir = tempfile::tempdir().unwrap();
        let (mut om, ofile) = disk_session(old_dir.path());
        let uid = om.append_message(user_now("过期任务")).unwrap();
        drop(om);
        let raw = fs::read_to_string(&ofile).unwrap();
        let mut lines = Vec::new();
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let mut v: Value = kiana_json::parse_native(line).unwrap();
            if v.get("id").and_then(Value::as_str) == Some(uid.as_str()) {
                let stamp = chrono::DateTime::from_timestamp_millis(now_ms() as i64 - 3_600_001)
                    .unwrap()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                v["timestamp"] = json!(stamp);
            }
            lines.push(kiana_json::stringify(&v));
        }
        fs::write(&ofile, lines.join("\n") + "\n").unwrap();
        let before = fs::read(&ofile).unwrap();
        let oh = create_harness(HarnessOptions {
            session_manager: Some(open_disk(&ofile)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let otask = oh.session.interrupted_task().unwrap();
        assert!(!oh.session.interruption_auto_budget_ok(&otask));
        assert_eq!(oh.session.record_auto_continue(&otask), Ok(false));
        assert_eq!(fs::read(&ofile).unwrap(), before);
        oh.cleanup();
    })
    .await;
}

fn background_test_options(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        state_dir: state_dir.to_path_buf(),
        execution: false,
        checkpoints: false,
        background: true,
        acceptance: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn parse_background_task_id(text: &str) -> String {
    let marker = "Background task started: ";
    let start = text
        .find(marker)
        .expect("background task id in tool result")
        + marker.len();
    text[start..]
        .chars()
        .take_while(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
        })
        .collect()
}

fn agent_result_text(
    result: &kiana_agent_core::types::AgentToolResult<serde_json::Value>,
) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn start_background_bash(harness: &Harness, command: &str) -> String {
    let bash = harness
        .session
        .state()
        .tools
        .into_iter()
        .find(|tool| tool.name == "bash")
        .expect("bash tool");
    let workdir = harness.temp_dir.path().to_string_lossy().into_owned();
    let result = bash
        .execute
        .execute(
            "start-background-bash",
            json!({
                "command": command,
                "background": true,
                "workdir": workdir,
            }),
            None,
            None,
        )
        .await
        .expect("start background bash");
    result.details["taskId"]
        .as_str()
        .expect("background task id in details")
        .to_string()
}

/// 前台 `bash` 到达超时后不杀进程，而是把同一个命令转成后台任务继续跑；命令只启动
/// 一次，终态通知注入时附带输出尾部，且 `content` 仍是字符串。
#[tokio::test]
async fn foreground_timeout_promotes_command_and_delivers_output_tail() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = background_test_options(state_dir.path());
        let harness = create_harness(HarnessOptions {
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_tool_response(
                tool_call(
                    "call-promote",
                    "bash",
                    json!({
                        "command": "echo start; echo x >> counter.txt; sleep 0.6; for i in $(seq 1 6000); do echo tick; done; echo finished",
                        "timeout": 0.1
                    }),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("promoted"),
        ]);
        harness
            .session
            .prompt("run the long command".to_string(), Default::default())
            .await
            .expect("prompt");

        let messages = common::json_text(&harness.session.messages()).expect("messages");
        assert!(
            messages.contains("Background task started: "),
            "promotion returns a task id: {messages}"
        );
        assert!(
            messages.contains("moved to the background"),
            "promotion explains that the command keeps running: {messages}"
        );
        let task_id = parse_background_task_id(&messages);
        assert!(task_id.starts_with("task_"), "{task_id}");

        let manager = harness
            .session
            .background_task_manager()
            .expect("background manager")
            .clone();
        let mut record = None;
        let mut last_seen = None;
        for _ in 0..200 {
            match manager.task(&task_id).await {
                Ok(Some(found)) => {
                    last_seen = Some(format!("{:?}", found.status));
                    if found.is_terminal() && found.notified {
                        record = Some(found);
                        break;
                    }
                }
                Ok(None) => last_seen = Some("missing".to_string()),
                Err(error) => last_seen = Some(format!("error: {error}")),
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let record = record.unwrap_or_else(|| {
            panic!(
                "promoted task reaches terminal (last={last_seen:?}, messages={})",
                common::json_text(&harness.session.messages()).expect("messages")
            )
        });
        assert_eq!(record.status.as_str(), "completed", "{record:?}");
        let output = std::fs::read_to_string(&record.output_path).expect("output file");
        let expected = format!("start\n{}finished\n", "tick\n".repeat(6000));
        assert_eq!((output, record.output_truncated), (expected, false));
        let counter = std::fs::read_to_string(harness.temp_dir.path().join("counter.txt"))
            .expect("counter file");
        assert_eq!(counter, "x\n", "command started exactly once");
        assert!(harness.session.pending_background_notifications() >= 1);

        harness.set_responses(vec![faux_text_response("noted")]);
        harness
            .session
            .prompt("continue".to_string(), Default::default())
            .await
            .expect("second prompt");
        let messages = common::json_text(&harness.session.messages()).expect("messages");
        let value: serde_json::Value = serde_json::from_str(&messages).expect("messages JSON");
        let custom = value
            .as_array()
            .expect("messages")
            .iter()
            .find(|message| message["customType"] == "kiana.background-task")
            .expect("background notification message");
        assert!(
            custom["content"].is_string(),
            "notification content must stay a string: {custom}"
        );
        let content = custom["content"].as_str().expect("content string");
        assert!(content.contains("Output tail:"), "{content}");
        assert!(content.contains("finished"), "{content}");
        assert!(
            custom["details"]["outputTail"]
                .as_str()
                .is_some_and(|tail| tail.contains("finished")),
            "{custom}"
        );
        harness.cleanup();
    })
    .await;
}

/// 前台窗口内完成的命令保持旧行为：不创建后台记录，也不发通知。
#[tokio::test]
async fn foreground_command_within_timeout_does_not_create_background_task() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = background_test_options(state_dir.path());
        let harness = create_harness(HarnessOptions {
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_tool_response(
                tool_call(
                    "call-short",
                    "bash",
                    json!({
                        "command": "printf quick-foreground",
                        "timeout": 5
                    }),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("short command".to_string(), Default::default())
            .await
            .expect("prompt");

        let messages = common::json_text(&harness.session.messages()).expect("messages");
        assert!(messages.contains("quick-foreground"), "{messages}");
        assert!(
            !messages.contains("Background task started: "),
            "{messages}"
        );
        assert!(
            harness
                .session
                .list_background_tasks()
                .await
                .expect("list background tasks")
                .is_empty()
        );
        assert_eq!(harness.session.pending_background_notifications(), 0);
        harness.cleanup();
    })
    .await;
}

/// 模型工具：归属校验、status/output/wait、wait 超时不取消、取消运行中任务。
#[tokio::test]
async fn background_task_tools_report_output_wait_timeout_and_cancel() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = background_test_options(state_dir.path());
        let harness = create_harness(HarnessOptions {
            continuity: Some(options.clone()),
            ..Default::default()
        })
        .await;

        let task_id = start_background_bash(
            &harness,
            "echo alpha; echo omega-tail; sleep 0.3; echo done-late",
        )
        .await;

        let status = harness
            .session
            .execute_tool_for_host("background_task", json!({"task_id": task_id}), None)
            .await
            .expect("status");
        let status_text = agent_result_text(&status);
        assert!(
            status_text.contains(&format!("Background task {task_id}:")),
            "{status_text}"
        );
        assert_eq!(status.details["action"].as_str(), Some("status"));
        assert_eq!(status.details["taskId"].as_str(), Some(task_id.as_str()));

        let waited = harness
            .session
            .execute_tool_for_host(
                "background_task",
                json!({"task_id": task_id, "action": "wait", "timeout_ms": 5000}),
                None,
            )
            .await
            .expect("wait");
        let waited_text = agent_result_text(&waited);
        assert!(waited_text.contains("done-late"), "{waited_text}");
        assert_eq!(waited.details["terminal"], json!(true));
        assert_eq!(waited.details["status"].as_str(), Some("completed"));
        assert!(
            waited.details["outputTail"]
                .as_str()
                .is_some_and(|tail| tail.contains("done-late")),
            "{:?}",
            waited.details
        );

        let output = harness
            .session
            .execute_tool_for_host(
                "background_task",
                json!({"task_id": task_id, "action": "output"}),
                None,
            )
            .await
            .expect("output");
        assert_eq!(output.details["action"].as_str(), Some("output"));
        let output_text = agent_result_text(&output);
        assert!(output_text.contains("omega-tail"), "{output_text}");
        assert!(
            output.details["outputTail"]
                .as_str()
                .is_some_and(|tail| tail.contains("omega-tail")),
            "{:?}",
            output.details
        );

        let finished_cancel = harness
            .session
            .execute_tool_for_host("cancel_background_task", json!({"task_id": task_id}), None)
            .await
            .expect("cancel finished");
        let finished_text = agent_result_text(&finished_cancel);
        assert!(
            finished_text.contains("already finished with status completed"),
            "{finished_text}"
        );
        assert_eq!(finished_cancel.details["cancelRequested"], json!(false));

        let long_id = start_background_bash(&harness, "sleep 1.2; echo still-running").await;
        let waited_timeout = harness
            .session
            .execute_tool_for_host(
                "background_task",
                json!({"task_id": long_id, "action": "wait", "timeout_ms": 100}),
                None,
            )
            .await
            .expect("wait timeout");
        let timeout_text = agent_result_text(&waited_timeout);
        assert!(
            timeout_text.contains("Timed out after 100 ms"),
            "{timeout_text}"
        );
        assert!(timeout_text.contains("keeps running"), "{timeout_text}");
        assert_eq!(waited_timeout.details["terminal"], json!(false));
        let manager = harness
            .session
            .background_task_manager()
            .expect("background manager")
            .clone();
        let still_running = manager
            .task(&long_id)
            .await
            .expect("read task")
            .expect("task record");
        assert!(!still_running.is_terminal(), "{still_running:?}");

        let cancelled = harness
            .session
            .execute_tool_for_host("cancel_background_task", json!({"task_id": long_id}), None)
            .await
            .expect("cancel running");
        let cancelled_text = agent_result_text(&cancelled);
        assert!(
            cancelled_text.contains("stopped: status=cancelled"),
            "{cancelled_text}"
        );
        assert_eq!(cancelled.details["cancelRequested"], json!(true));
        let after = manager
            .task(&long_id)
            .await
            .expect("read task")
            .expect("task record");
        assert_eq!(after.status.as_str(), "cancelled", "{after:?}");

        let missing = match harness
            .session
            .execute_tool_for_host("background_task", json!({"task_id": "task_missing"}), None)
            .await
        {
            Ok(result) => panic!("expected not found, got {}", agent_result_text(&result)),
            Err(error) => error,
        };
        assert!(
            missing
                .to_string()
                .contains("Background task not found: task_missing"),
            "{missing}"
        );

        let other = create_harness(HarnessOptions {
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        let cross = match other
            .session
            .execute_tool_for_host("background_task", json!({"task_id": task_id}), None)
            .await
        {
            Ok(result) => panic!("expected not found, got {}", agent_result_text(&result)),
            Err(error) => error,
        };
        assert!(
            cross
                .to_string()
                .contains(&format!("Background task not found: {task_id}")),
            "{cross}"
        );
        let cross_cancel = match other
            .session
            .execute_tool_for_host("cancel_background_task", json!({"task_id": task_id}), None)
            .await
        {
            Ok(result) => panic!("expected not found, got {}", agent_result_text(&result)),
            Err(error) => error,
        };
        assert!(
            cross_cancel
                .to_string()
                .contains(&format!("Background task not found: {task_id}")),
            "{cross_cancel}"
        );
        other.cleanup();
        harness.cleanup();
    })
    .await;
}
