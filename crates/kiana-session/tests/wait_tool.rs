//! `wait` 工具：不轮询地等外部结果（超时、用户消息、后台任务变化或取消）。

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use kiana_agent_core::types::AgentToolExecute;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message, faux_tool_call};
use kiana_ai::types::{StopReason, UserContentBlock};
use kiana_session::agent_session::{PromptOptions, QueuedInputDisposition};
use kiana_session::continuity::ContinuityOptions;
use serde_json::json;
use tokio_util::sync::CancellationToken;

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

fn tool_result_text(result: &kiana_ai::types::ToolResultMessage) -> String {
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

/// 后台 bash 卡在门闩文件上：测试写文件之后它才继续。用它控制任务何时结束。
fn gated_command(gate: &std::path::Path, then: &str) -> String {
    format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; {then}",
        gate.display()
    )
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

/// 模型调用 wait：等超时直接返回，等待期间不增加模型请求。
#[tokio::test]
async fn wait_timeout_returns_without_a_model_request() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "wait",
                    serde_json::from_value(json!({"timeout_ms": 30})).unwrap(),
                ),
                StopReason::ToolUse,
            ),
            common::faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("start".to_string(), PromptOptions::default())
            .await
            .unwrap();
        let result = common::get_tool_result(&harness, "wait");
        let details = result.details.as_ref().expect("wait details");
        assert_eq!(details["reason"], json!("timeout"));
        assert!(details["elapsed_ms"].as_u64().unwrap() >= 30);
        assert!(details["elapsed_ms"].as_u64().unwrap() < 5000);
        // 两次模型请求：发出 wait 调用的一次 + 拿到结果后的一次。等待期间没有请求。
        assert_eq!(harness.faux.state().call_count(), 2);
        assert_eq!(harness.get_pending_response_count(), 0);
        harness.cleanup();
    })
    .await;
}

/// 带 task_id 的等待：任务在等待中到达终态，唤醒并返回任务状态和输出尾部。
#[tokio::test]
async fn wait_with_task_id_returns_when_the_task_finishes() {
    common::run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let gate = state_dir.path().join("gate");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(background_test_options(state_dir.path())),
            ..Default::default()
        })
        .await;
        let task_id =
            start_background_bash(&harness, &gated_command(&gate, "echo wait-done")).await;
        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "wait",
                    serde_json::from_value(json!({"task_id": task_id, "timeout_ms": 30_000}))
                        .unwrap(),
                ),
                StopReason::ToolUse,
            ),
            common::faux_text_response("done"),
        ]);
        let session = harness.session.clone();
        let handle = tokio::task::spawn_local(async move {
            session
                .prompt("start".to_string(), PromptOptions::default())
                .await
        });
        common::wait_for_event(&harness.events, "tool_execution_start").await;
        std::fs::write(&gate, b"go").expect("open gate");
        handle.await.unwrap().unwrap();
        let result = common::get_tool_result(&harness, "wait");
        let details = result.details.as_ref().expect("wait details");
        assert_eq!(details["reason"], json!("background_task"));
        assert_eq!(details["terminal"], json!(true));
        assert!(tool_result_text(&result).contains("wait-done"));
        assert!(details["elapsed_ms"].as_u64().unwrap() < 10_000);
        assert_eq!(harness.faux.state().call_count(), 2);
        harness.cleanup();
    })
    .await;
}

/// 不带 task_id 的等待被后台任务变化唤醒（版本号确认等待期间有新通知）。
#[tokio::test]
async fn wait_without_task_id_wakes_on_background_change() {
    common::run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let gate = state_dir.path().join("gate");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(background_test_options(state_dir.path())),
            ..Default::default()
        })
        .await;
        let _task_id =
            start_background_bash(&harness, &gated_command(&gate, "echo background-change")).await;
        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "wait",
                    serde_json::from_value(json!({"timeout_ms": 30_000})).unwrap(),
                ),
                StopReason::ToolUse,
            ),
            common::faux_text_response("done"),
        ]);
        let session = harness.session.clone();
        let handle = tokio::task::spawn_local(async move {
            session
                .prompt("start".to_string(), PromptOptions::default())
                .await
        });
        common::wait_for_event(&harness.events, "tool_execution_start").await;
        std::fs::write(&gate, b"go").expect("open gate");
        handle.await.unwrap().unwrap();
        let result = common::get_tool_result(&harness, "wait");
        let details = result.details.as_ref().expect("wait details");
        assert_eq!(details["reason"], json!("background_task"));
        assert!(details["elapsed_ms"].as_u64().unwrap() < 10_000);
        assert_eq!(harness.faux.state().call_count(), 2);
        harness.cleanup();
    })
    .await;
}

/// 进入等待前本会话已有待投递的后台通知：立刻按后台变化返回，不等到超时。
#[tokio::test]
async fn wait_returns_immediately_when_a_background_notification_is_already_pending() {
    common::run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(background_test_options(state_dir.path())),
            ..Default::default()
        })
        .await;
        let _task_id = start_background_bash(&harness, "echo quick").await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while harness.session.pending_background_notifications() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background notification enqueued");
        let result = harness
            .session
            .execute_tool_for_host("wait", json!({"timeout_ms": 5000}), None)
            .await
            .unwrap();
        assert_eq!(result.details["reason"], json!("background_task"));
        assert!(result.details["elapsed_ms"].as_u64().unwrap() < 1000);
        harness.cleanup();
    })
    .await;
}

/// steering 消息唤醒等待，且这条消息进入下一轮模型输入。
#[tokio::test]
async fn wait_wakes_on_steering_and_the_message_reaches_the_next_model_input() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "wait",
                    serde_json::from_value(json!({"timeout_ms": 5000})).unwrap(),
                ),
                StopReason::ToolUse,
            ),
            FauxResponseStep::message_factory(move |input| {
                let sink = Arc::clone(&sink);
                let texts = common::user_texts_in_context(input.context.as_context());
                async move {
                    *sink.lock().unwrap() = texts;
                    faux_assistant_message("handled", Default::default())
                }
            }),
        ]);
        let session = harness.session.clone();
        let handle = tokio::task::spawn_local(async move {
            session
                .prompt("start".to_string(), PromptOptions::default())
                .await
        });
        common::wait_for_event(&harness.events, "tool_execution_start").await;
        // 还在等待：模型只被请求过一次（发起 wait 调用那次）。
        assert_eq!(harness.faux.state().call_count(), 1);
        let disposition = harness
            .session
            .steer("steer the wait".to_string(), None, None)
            .await
            .unwrap();
        assert_eq!(disposition, QueuedInputDisposition::Queued);
        handle.await.unwrap().unwrap();
        let result = common::get_tool_result(&harness, "wait");
        let details = result.details.as_ref().expect("wait details");
        assert_eq!(details["reason"], json!("user_message"));
        assert!(details["elapsed_ms"].as_u64().unwrap() < 2000);
        assert_eq!(harness.faux.state().call_count(), 2);
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["start".to_string(), "steer the wait".to_string()]
        );
        assert_eq!(
            common::get_user_texts(&harness),
            vec!["start".to_string(), "steer the wait".to_string()]
        );
        harness.cleanup();
    })
    .await;
}

/// 取消后立即返回 `cancelled`，不用等到超时。
#[tokio::test]
async fn wait_returns_immediately_when_cancelled() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let session = harness.session.clone();
        let handle = tokio::task::spawn_local(async move {
            session
                .execute_tool_for_host("wait", json!({"timeout_ms": 30_000}), Some(signal))
                .await
        });
        tokio::task::yield_now().await;
        let started = std::time::Instant::now();
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("wait must return promptly after cancel")
            .unwrap()
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(result.details["reason"], json!("cancelled"));
        assert!(result.details["elapsed_ms"].as_u64().unwrap() < 2000);
        harness.cleanup();
    })
    .await;
}

/// 超时不取消后台任务，任务还在跑。
#[tokio::test]
async fn wait_timeout_leaves_the_background_task_running() {
    common::run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let gate = state_dir.path().join("gate");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(background_test_options(state_dir.path())),
            ..Default::default()
        })
        .await;
        let task_id = start_background_bash(&harness, &gated_command(&gate, "echo late")).await;
        let result = harness
            .session
            .execute_tool_for_host("wait", json!({"task_id": task_id, "timeout_ms": 50}), None)
            .await
            .unwrap();
        assert_eq!(result.details["reason"], json!("timeout"));
        assert_eq!(result.details["terminal"], json!(false));
        assert!(result.details["elapsed_ms"].as_u64().unwrap() >= 50);
        assert!(result.details["elapsed_ms"].as_u64().unwrap() < 5000);
        let manager = harness
            .session
            .background_task_manager()
            .expect("background manager")
            .clone();
        let record = manager
            .task(&task_id)
            .await
            .expect("read task")
            .expect("task record");
        assert!(!record.is_terminal(), "{record:?}");
        harness
            .session
            .execute_tool_for_host("cancel_background_task", json!({"task_id": task_id}), None)
            .await
            .unwrap();
        harness.cleanup();
    })
    .await;
}

/// 进入等待前队列里已有 steering：不等，立刻按 user_message 返回。
#[tokio::test]
async fn wait_returns_immediately_when_a_user_message_is_already_queued() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let disposition = harness
            .session
            .steer("already queued".to_string(), None, None)
            .await
            .unwrap();
        assert_eq!(disposition, QueuedInputDisposition::Queued);
        let result = harness
            .session
            .execute_tool_for_host("wait", json!({"timeout_ms": 5000}), None)
            .await
            .unwrap();
        assert_eq!(result.details["reason"], json!("user_message"));
        assert!(result.details["elapsed_ms"].as_u64().unwrap() < 1000);
        harness.cleanup();
    })
    .await;
}

/// 不存在的 task_id 报同一条 not found 错误，不区分“不属于本会话”还是不存在。
#[tokio::test]
async fn wait_with_unknown_task_id_reports_not_found_without_leaking_ownership() {
    common::run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(background_test_options(state_dir.path())),
            ..Default::default()
        })
        .await;
        let error = match harness
            .session
            .execute_tool_for_host(
                "wait",
                json!({"task_id": "task_missing", "timeout_ms": 5000}),
                None,
            )
            .await
        {
            Ok(_) => panic!("expected not found"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), "Background task not found: task_missing");
        harness.cleanup();
    })
    .await;
}
