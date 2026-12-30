use kiana_ai::http::ModelDispatch;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture,
};
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use serde_json::json;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::{
    ChargeReceipt, ChargeReceiptBook, ChargeSource, CloseoutChoice, CloseoutPolicy, CloseoutScope,
    PermissionWindow, SessionCloseout, classify_command, closeout_blocks_launch, now_millis,
};
use crate::background::journal::{
    BackgroundTaskError, BackgroundTaskRecord, BackgroundTaskStatus, MemoryTaskJournal,
    RecordingNotifier, TaskOutcome, TaskUsage,
};
use crate::background::tool::wrap_bash_background;
use crate::background::{BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskSpec};

fn test_manager(temp: &tempfile::TempDir) -> (Arc<BackgroundTaskManager>, Arc<RecordingNotifier>) {
    let notifier = Arc::new(RecordingNotifier::new());
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        temp.path(),
        Arc::new(MemoryTaskJournal::new()),
        notifier.clone(),
    ));
    (manager, notifier)
}

async fn wait_for_terminal(
    manager: &Arc<BackgroundTaskManager>,
    task_id: &str,
) -> BackgroundTaskRecord {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let record = manager
                .task(task_id)
                .await
                .expect("load task")
                .expect("task record");
            if record.is_terminal() {
                return record;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("task reached terminal state")
}

async fn wait_for_notifications(notifier: &RecordingNotifier, count: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while notifier.len() < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("terminal notifications arrived");
}

fn sample_receipt(
    call_id: &str,
    source: ChargeSource,
    status: BackgroundTaskStatus,
    started_at_ms: u64,
    finished_at_ms: Option<u64>,
    estimated_cost_usd: Option<f64>,
) -> ChargeReceipt {
    ChargeReceipt {
        call_id: call_id.to_string(),
        task_id: call_id.to_string(),
        parent_session_id: "session-1".to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "bash".to_string(),
        charge_source: source,
        status,
        started_at_ms,
        finished_at_ms,
        usage: TaskUsage {
            input_tokens: 10,
            output_tokens: 5,
            total_tokens: 15,
        },
        estimated_cost_usd,
        output_path: "/tmp/background.output".to_string(),
    }
}

#[tokio::test]
async fn old_task_grant_stays_closed_when_next_turn_starts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (manager, _) = test_manager(&temp);
    assert!(
        manager
            .apply_closeout(
                "session",
                CloseoutChoice::new(CloseoutPolicy::Continue).with_remaining_budget_usd(5.0)
            )
            .await
            .is_err()
    );
    let old = manager
        .register_grant(
            "old",
            "session",
            "turn-1",
            ChargeSource::WorkBudget,
            CancellationToken::new(),
        )
        .unwrap();
    assert!(old.submit(&mut || {}).is_ok());
    manager
        .begin_closeout(CloseoutScope::Session {
            parent_session_id: "session".into(),
        })
        .await
        .unwrap();
    assert!(
        old.submit(&mut || panic!("denied attempt submitted"))
            .is_err()
    );
    manager
        .apply_closeout(
            "session",
            CloseoutChoice::new(CloseoutPolicy::FinishStarted),
        )
        .await
        .unwrap();
    manager.clear_closeout("session");
    let new = manager
        .register_grant(
            "new",
            "session",
            "turn-2",
            ChargeSource::WorkBudget,
            CancellationToken::new(),
        )
        .unwrap();
    assert!(
        old.submit(&mut || panic!("denied attempt submitted"))
            .is_err()
    );
    assert!(new.submit(&mut || {}).is_ok());
    manager
        .begin_closeout(CloseoutScope::Session {
            parent_session_id: "session".into(),
        })
        .await
        .unwrap();
    manager
        .apply_closeout(
            "session",
            CloseoutChoice::new(CloseoutPolicy::Continue)
                .with_expires_at_ms(now_millis().saturating_add(60_000)),
        )
        .await
        .unwrap();
    assert!(
        old.submit(&mut || panic!("denied attempt submitted"))
            .is_err()
    );
    assert!(new.submit(&mut || {}).is_ok());
    assert!(
        manager
            .continue_task("other-session", "old", now_millis() + 60_000)
            .is_err()
    );
    manager
        .continue_task("session", "old", now_millis() + 60_000)
        .unwrap();
    assert!(old.submit(&mut || {}).is_ok());
}

#[tokio::test]
async fn receipt_tracks_one_started_attempt_across_closeout_and_finish() {
    for source in [ChargeSource::WorkBudget, ChargeSource::MeteredChannel] {
        let temp = tempfile::tempdir().expect("tempdir");
        let (manager, _) = test_manager(&temp);
        let prepared = manager
            .prepare(
                BackgroundTaskSpec::new("session", "turn-1", "agent")
                    .with_work_backed(source == ChargeSource::WorkBudget),
                None,
                false,
                BackgroundTaskStatus::Running,
            )
            .await
            .unwrap();
        let scope = CloseoutScope::Session {
            parent_session_id: "session".into(),
        };
        let receipt = prepared.grant.submit(&mut || {}).unwrap();
        let closing = manager.begin_closeout(scope.clone()).await.unwrap();
        assert!(closing.notice.contains("尚在等待响应"));
        assert_eq!(closing.notice.matches("受管请求 ").count(), 1);
        assert!(
            prepared
                .grant
                .submit(&mut || panic!("denied dispatch"))
                .is_err()
        );
        drop(receipt);
        let ended = manager.closeout_summary(scope).await.unwrap();
        assert!(!ended.notice.contains("尚在等待响应"));
        assert_eq!(ended.notice.matches("受管请求 ").count(), 1);
        assert!(ended.notice.contains("费用未知（仍可能产生费用）"));
        assert!(
            ended
                .notice
                .contains(&format!("任务扣费来源类别 {}", source.label()))
        );
    }
}

#[tokio::test]
async fn queued_task_does_not_start_after_closeout() {
    for cancelled in [false, true] {
        let temp = tempfile::tempdir().expect("tempdir");
        let (manager, _) = test_manager(&temp);
        let permits = Arc::new(tokio::sync::Semaphore::new(1));
        let held = permits.clone().acquire_owned().await.unwrap();
        let prepared = manager
            .prepare(
                BackgroundTaskSpec::new("queued-session", "turn-1", "agent")
                    .with_charge_source(ChargeSource::WorkBudget),
                None,
                true,
                BackgroundTaskStatus::Queued,
            )
            .await
            .unwrap();
        let crate::background::PreparedTask {
            task_id,
            context,
            live_guard,
            grant_guard,
            grant,
            ..
        } = prepared;
        let cancel = context.cancel.clone();
        let executions = Arc::new(AtomicUsize::new(0));
        let count = executions.clone();
        let worker = manager.clone();
        let worker_id = task_id.clone();
        let worker_permits = permits.clone();
        let join = tokio::spawn(async move {
            let _guards = (live_guard, grant_guard);
            worker
                .run_task(
                    &worker_id,
                    context,
                    move |_| async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        TaskOutcome::completed("unexpected")
                    },
                    None,
                    worker_permits,
                    crate::background::TaskLaunch {
                        grant,
                        kind: crate::background::LaunchKind::Ordinary,
                    },
                )
                .await;
        });
        manager
            .begin_closeout(CloseoutScope::Session {
                parent_session_id: "queued-session".into(),
            })
            .await
            .unwrap();
        if cancelled {
            cancel.cancel();
        }
        drop(held);
        join.await.unwrap();
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        let record = manager.task(&task_id).await.unwrap().unwrap();
        assert_eq!(
            record.status,
            if cancelled {
                BackgroundTaskStatus::Cancelled
            } else {
                BackgroundTaskStatus::Failed
            }
        );
    }
}

fn assert_mixed_queue(running: BackgroundTaskRecord) {
    assert_eq!(running.status, BackgroundTaskStatus::Running);
    let mut queued = running.clone();
    queued.task_id = "queued".to_owned();
    queued.status = BackgroundTaskStatus::Queued;
    let summary = super::build_closeout_summary(
        &CloseoutScope::Session {
            parent_session_id: running.parent_session_id.clone(),
        },
        &[running.clone(), queued.clone()],
        &[
            (queued.task_id.clone(), ChargeSource::LocalOnly),
            (running.task_id.clone(), ChargeSource::MeteredChannel),
        ]
        .into(),
        None,
        &Default::default(),
        now_millis(),
    );
    assert!(
        summary
            .notice
            .contains("仍在运行：1 个任务，其中 0 个已确认只在本地运行。排队中：1 个任务。")
    );
    assert_eq!(summary.stop_entry.task_ids.len(), 2);
    assert!(summary.stop_entry.task_ids.contains(&running.task_id));
    assert!(summary.stop_entry.task_ids.contains(&queued.task_id));
}

#[tokio::test]
async fn finish_started_blocks_second_batch_and_keeps_first_batch_result() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (manager, notifier) = test_manager(&temp);
    let (release_first, first_gate) = oneshot::channel::<()>();
    let (started_first, first_started) = oneshot::channel();
    let first = manager
        .start(
            BackgroundTaskSpec::new("session-1", "turn-main", "bash")
                .with_description("fake-model batch one")
                .with_charge_source(ChargeSource::MeteredChannel),
            move |_context| async move {
                started_first.send(()).expect("signal first start");
                let _ = first_gate.await;
                TaskOutcome::completed("batch one output\n").with_usage(TaskUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    total_tokens: 15,
                })
            },
        )
        .await
        .expect("first batch starts before closeout");
    first_started.await.expect("first actually started");
    let first_id = first.task_id.clone();
    assert_mixed_queue(manager.task(&first_id).await.unwrap().unwrap());

    // 主轮结束前：第一批已在运行，计入「已开始的调用在收尾」。
    let before = manager
        .closeout_summary(CloseoutScope::Session {
            parent_session_id: "session-1".to_string(),
        })
        .await
        .expect("summary before closeout");
    assert!(before.still_running.is_empty());
    assert_eq!(before.wrapping_up.len(), 1);
    assert_eq!(before.wrapping_up[0].task_id, first_id);
    assert!(before.can_start_new_paid_calls);

    // 主轮结束：先列清楚并等待选择，不取消已有任务。
    let awaiting = manager
        .begin_closeout(CloseoutScope::Turn {
            parent_session_id: "session-1".to_string(),
            parent_turn_id: "turn-main".to_string(),
        })
        .await
        .expect("begin closeout");
    assert_eq!(awaiting.policy, None);
    assert_eq!(awaiting.permission, PermissionWindow::AwaitingChoice);
    assert!(!awaiting.can_start_new_paid_calls);
    assert_eq!(awaiting.wrapping_up.len(), 1);
    assert_eq!(awaiting.stop_entry.task_ids, vec![first_id.clone()]);
    assert!(
        awaiting
            .notice
            .contains("仍在运行：1 个任务，其中 0 个已确认只在本地运行")
    );
    assert!(awaiting.notice.contains("已开始的调用在收尾"));
    assert!(
        awaiting
            .notice
            .contains("当前会话新任务允许启动受管付费调用：否")
    );
    assert!(awaiting.notice.contains("剩余额度：未知"));
    assert!(awaiting.notice.contains("停止入口"));
    assert!(
        manager
            .admit_launch("session-1", ChargeSource::WorkBudget, now_millis())
            .is_err()
    );

    // 用户选「做完已开始的，别再开新请求」。
    let chosen = manager
        .apply_closeout(
            "session-1",
            CloseoutChoice::new(CloseoutPolicy::FinishStarted),
        )
        .await
        .expect("apply finish started");
    assert_eq!(chosen.policy, Some(CloseoutPolicy::FinishStarted));
    assert_eq!(chosen.permission, PermissionWindow::UntilStartedCallsFinish);
    assert!(!chosen.can_start_new_paid_calls);
    assert_eq!(chosen.wrapping_up.len(), 1);

    // 第二批在主轮结束后才启动：受管入口拦住，不创建记录。
    let blocked = manager
        .start(
            BackgroundTaskSpec::new("session-1", "turn-later", "bash")
                .with_description("fake-model batch two")
                .with_charge_source(ChargeSource::MeteredChannel),
            |_| async { TaskOutcome::completed("batch two must not run") },
        )
        .await;
    match blocked {
        Err(BackgroundTaskError::CloseoutBlocked { reason }) => {
            assert!(reason.contains("做完已开始的"));
            assert!(reason.contains("不允许启动新的付费调用"));
        }
        Err(other) => panic!("expected closeout block, got {other}"),
        Ok(_) => panic!("second batch must be blocked"),
    }
    assert_eq!(manager.list("session-1").await.expect("list").len(), 1);

    // 放行第一批：它的结果与记录保留，并产生一次终态通知。
    release_first.send(()).expect("release first batch");
    let first_record = wait_for_terminal(&manager, &first_id).await;
    assert_eq!(first_record.status, BackgroundTaskStatus::Completed);
    wait_for_notifications(&notifier, 1).await;
    let output = std::fs::read_to_string(&first.output_path).expect("read output");
    assert!(output.contains("batch one output"), "{output:?}");

    let after = manager
        .closeout_summary(CloseoutScope::Session {
            parent_session_id: "session-1".to_string(),
        })
        .await
        .expect("summary after first batch");
    assert!(after.wrapping_up.is_empty());
    assert_eq!(after.receipts.len(), 1);
    let receipt = &after.receipts[0];
    assert_eq!(receipt.call_id, first_id);
    assert_eq!(receipt.charge_source, ChargeSource::MeteredChannel);
    assert_eq!(receipt.status, BackgroundTaskStatus::Completed);
    assert_eq!(receipt.usage.total_tokens, 15);
    assert_eq!(
        receipt.finished_at_ms,
        first_record.terminal.map(|t| t.finished_at_ms)
    );
    assert!(receipt.describe().contains("启动时间"));
    assert!(receipt.describe().contains("结束时间"));
    assert!(
        receipt
            .describe()
            .contains("扣费来源 受管可计量通道（metered_channel）")
    );
    assert_eq!(after.receipt_book().total_calls(), 1);

    // 新一轮对话清除收尾策略后恢复付费调用。
    manager.clear_closeout("session-1");
    assert!(
        manager
            .admit_launch("session-1", ChargeSource::WorkBudget, now_millis())
            .is_ok()
    );
}

struct FakeModelCommand {
    runs: Arc<AtomicUsize>,
}

impl AgentToolExecute for FakeModelCommand {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "fake model reply\n".to_string(),
                    text_signature: None,
                })],
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn fake_bash_tool(runs: Arc<AtomicUsize>) -> AgentTool {
    AgentTool {
        name: "bash".to_string(),
        label: "Bash".to_string(),
        description: "fake bash for closeout tests".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {"command": {"type": "string"}}
        }),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(FakeModelCommand { runs }),
    }
}

#[tokio::test]
async fn bash_tool_shows_external_caveat_and_blocks_second_batch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (manager, notifier) = test_manager(&temp);
    let runs = Arc::new(AtomicUsize::new(0));
    let tool = wrap_bash_background(
        fake_bash_tool(Arc::clone(&runs)),
        Some(manager.clone()),
        "session-tool".to_string(),
    );

    let first = tool
        .execute
        .execute(
            "call-1",
            json!({"command": "claude -p batch-one", "background": true}),
            None,
            None,
        )
        .await
        .expect("first batch starts");
    let first_text = match first.content.first() {
        Some(UserContentBlock::Text(text)) => text.text.clone(),
        other => panic!("expected text content, got {other:?}"),
    };
    assert!(first_text.contains("启动前限制"));
    assert!(first_text.contains("仍可能产生费用"));
    assert!(!first_text.contains("已停止计费"));
    assert_eq!(first.details["chargeSource"], "external_credentials");
    assert_eq!(first.details["mayIncurCharges"], true);
    assert_eq!(first.details["observable"], false);
    assert_eq!(first.details["constrainable"], false);
    let first_id = first.details["taskId"]
        .as_str()
        .expect("task id in details")
        .to_string();
    wait_for_terminal(&manager, &first_id).await;
    wait_for_notifications(&notifier, 1).await;

    manager
        .begin_closeout(CloseoutScope::Session {
            parent_session_id: "session-tool".to_string(),
        })
        .await
        .expect("begin closeout");
    manager
        .apply_closeout(
            "session-tool",
            CloseoutChoice::new(CloseoutPolicy::FinishStarted),
        )
        .await
        .expect("apply finish started");

    let blocked = tool
        .execute
        .execute(
            "call-2",
            json!({"command": "claude -p batch-two", "background": true}),
            None,
            None,
        )
        .await
        .expect_err("second batch must be blocked by managed entry");
    assert!(blocked.message.contains("收尾策略"));
    assert!(blocked.message.contains("不允许启动新的付费调用"));
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "second batch must not execute"
    );
    assert_eq!(manager.list("session-tool").await.expect("list").len(), 1);

    let summary = manager
        .closeout_summary(CloseoutScope::Session {
            parent_session_id: "session-tool".to_string(),
        })
        .await
        .expect("summary");
    assert!(summary.external_caveats.iter().any(|caveat| {
        caveat.contains("外部自带凭据") && caveat.contains("仍可能产生费用")
    }));
    assert!(!summary.notice.contains("已停止计费"));
    assert!(!summary.notice.contains("0 元"));
}

#[tokio::test]
async fn stop_policy_keeps_local_preview_service_running() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (manager, _notifier) = test_manager(&temp);
    let (local_started_tx, local_started_rx) = oneshot::channel();
    let (external_started_tx, external_started_rx) = oneshot::channel();
    let local = manager
        .start(
            BackgroundTaskSpec::new("session-local", "turn-1", "bash")
                .with_description("npm run dev")
                .with_charge_source(classify_command("npm run dev")),
            move |context| async move {
                local_started_tx.send(()).expect("preview started");
                context.cancel.cancelled().await;
                TaskOutcome::cancelled()
            },
        )
        .await
        .expect("local preview starts");
    let external = manager
        .start(
            BackgroundTaskSpec::new("session-local", "turn-1", "bash")
                .with_description("claude -p analyze")
                .with_charge_source(classify_command("claude -p analyze")),
            move |context| async move {
                external_started_tx.send(()).expect("external started");
                context.cancel.cancelled().await;
                TaskOutcome::cancelled()
            },
        )
        .await
        .expect("external paid command starts");
    local_started_rx.await.expect("preview running");
    external_started_rx.await.expect("external running");
    let local_id = local.task_id.clone();
    let external_id = external.task_id.clone();

    let awaiting = manager
        .begin_closeout(CloseoutScope::Session {
            parent_session_id: "session-local".to_string(),
        })
        .await
        .expect("begin closeout");
    assert!(awaiting.still_running.is_empty());
    assert_eq!(awaiting.wrapping_up.len(), 2);
    assert!(
        awaiting
            .wrapping_up
            .iter()
            .any(|task| task.task_id == local_id && task.charge_source == ChargeSource::Unknown)
    );
    assert!(
        awaiting
            .wrapping_up
            .iter()
            .any(|task| task.task_id == external_id
                && task.charge_source == ChargeSource::ExternalCredentials)
    );
    assert_eq!(awaiting.stop_entry.task_ids.len(), 2);
    assert!(awaiting.external_caveats.iter().any(|caveat| {
        caveat.contains(&external_id) && caveat.contains("仍可能产生费用")
    }));

    manager
        .apply_closeout(
            "session-local",
            CloseoutChoice::new(CloseoutPolicy::FinishStarted),
        )
        .await
        .expect("apply finish started");
    assert!(
        !manager
            .task(&local_id)
            .await
            .expect("load")
            .expect("local")
            .is_terminal()
    );
    assert!(
        !manager
            .task(&external_id)
            .await
            .expect("load")
            .expect("external")
            .is_terminal()
    );

    let stopped = manager
        .apply_closeout("session-local", CloseoutChoice::new(CloseoutPolicy::Stop))
        .await
        .expect("apply stop");
    let external_record = wait_for_terminal(&manager, &external_id).await;
    assert_eq!(external_record.status, BackgroundTaskStatus::Cancelled);
    let local_record = manager.task(&local_id).await.expect("load").expect("local");
    assert!(
        !local_record.is_terminal(),
        "local preview service must not be killed by closeout stop"
    );
    assert!(stopped.still_running.is_empty());
    assert_eq!(stopped.wrapping_up.len(), 1);
    assert_eq!(stopped.wrapping_up[0].task_id, local_id);
    assert_eq!(stopped.stop_entry.task_ids, vec![local_id.clone()]);

    assert!(manager.cancel(&local_id).await.expect("explicit cancel"));
    let local_record = wait_for_terminal(&manager, &local_id).await;
    assert_eq!(local_record.status, BackgroundTaskStatus::Cancelled);
}

#[test]
fn receipts_deduplicate_by_call_and_keep_start_finish_and_source_separate() {
    let mut book = ChargeReceiptBook::new();
    let running = sample_receipt(
        "call-1",
        ChargeSource::Unknown,
        BackgroundTaskStatus::Running,
        200,
        None,
        None,
    );
    assert!(book.record(running));

    let mut first_terminal = sample_receipt(
        "call-1",
        ChargeSource::MeteredChannel,
        BackgroundTaskStatus::Completed,
        150,
        Some(300),
        Some(0.12),
    );
    first_terminal.usage = TaskUsage {
        input_tokens: 100,
        output_tokens: 20,
        total_tokens: 120,
    };
    assert!(!book.record(first_terminal));

    // 同一调用的迟到重复回执：不重复计调用，也不累加费用。
    let duplicate = sample_receipt(
        "call-1",
        ChargeSource::WorkBudget,
        BackgroundTaskStatus::Completed,
        150,
        Some(350),
        Some(0.99),
    );
    assert!(!book.record(duplicate));

    assert_eq!(book.total_calls(), 1);
    assert!((book.known_cost_usd() - 0.12).abs() < 1e-9);
    let receipt = book.receipts()[0];
    assert_eq!(receipt.started_at_ms, 150);
    assert_eq!(receipt.finished_at_ms, Some(350));
    assert_eq!(receipt.charge_source, ChargeSource::MeteredChannel);
    assert_eq!(receipt.usage.total_tokens, 120);
    assert!(receipt.describe().contains("启动时间 150 ms"));
    assert!(receipt.describe().contains("结束时间 350 ms"));
    assert!(
        receipt
            .describe()
            .contains("扣费来源 受管可计量通道（metered_channel）")
    );
    assert!(receipt.describe().contains("估算费用：0.1200 USD"));

    assert!(book.record(sample_receipt(
        "call-2",
        ChargeSource::MeteredChannel,
        BackgroundTaskStatus::Completed,
        400,
        Some(500),
        Some(0.05),
    )));
    assert_eq!(book.total_calls(), 2);
    assert!((book.known_cost_usd() - 0.17).abs() < 1e-9);
}

#[test]
fn unknown_cost_never_reads_as_zero_or_billing_stopped() {
    for source in [ChargeSource::ExternalCredentials, ChargeSource::Unknown] {
        let receipt = sample_receipt(
            "external-call",
            source,
            BackgroundTaskStatus::Completed,
            100,
            Some(200),
            Some(0.0),
        );
        let cost = receipt.cost_description();
        assert!(cost.contains("费用未知（仍可能产生费用）"), "{cost}");
        assert!(!cost.contains("0 元"));
        assert!(!cost.contains("已停止计费"));

        let startup = source.startup_notice().expect("startup notice");
        assert!(startup.contains("无法观测或约束"), "{startup}");
        assert!(startup.contains("仍可能产生费用"), "{startup}");
        assert!(!startup.contains("已停止计费"));
        assert!(!startup.contains("0 元"));

        let completion = source
            .completion_notice(BackgroundTaskStatus::Completed)
            .expect("completion notice");
        assert!(completion.contains("仍可能产生费用"), "{completion}");
        assert!(!completion.contains("已停止计费"));
        assert!(!completion.contains("0 元"));

        let mut book = ChargeReceiptBook::new();
        book.record(receipt);
        assert_eq!(book.unknown_cost_calls(), 1);
        let totals = book.describe_totals();
        assert!(
            totals.contains("另有 1 次调用费用未知（仍可能产生费用）"),
            "{totals}"
        );
        assert!(!totals.contains("已停止计费"));
        assert!(!totals.contains("0 元"));
    }
}

#[test]
fn command_classification_covers_preview_external_and_unknown() {
    assert_eq!(classify_command("npm run dev"), ChargeSource::Unknown);
    for local in [
        "npm run dev > dev.log 2>&1 &",
        "npm run dev & python3 -m http.server 8000",
    ] {
        assert_eq!(classify_command(local), ChargeSource::Unknown, "{local}");
    }
    for external in [
        "npm run dev & codex exec 'review this'",
        "python3 -m http.server 8000 & claude -p 'review this'",
    ] {
        assert_eq!(
            classify_command(external),
            ChargeSource::ExternalCredentials,
            "{external}"
        );
    }
    assert_eq!(
        classify_command("npm run dev && ./unknown-tool"),
        ChargeSource::Unknown
    );
    assert_eq!(
        classify_command("python3 -m http.server 8000"),
        ChargeSource::Unknown
    );
    assert_eq!(classify_command("vite --port 5173"), ChargeSource::Unknown);
    assert_eq!(
        classify_command("bundle exec rails server"),
        ChargeSource::Unknown
    );

    assert_eq!(
        classify_command("claude -p summarize"),
        ChargeSource::ExternalCredentials
    );
    assert_eq!(
        classify_command("OPENAI_API_KEY=example codex exec"),
        ChargeSource::ExternalCredentials
    );
    assert_eq!(
        classify_command("npx claude -p summarize"),
        ChargeSource::ExternalCredentials
    );

    assert_eq!(classify_command("echo hello"), ChargeSource::Unknown);
    assert_eq!(classify_command(""), ChargeSource::Unknown);
}

#[test]
fn permission_window_and_remaining_budget_gate_launch() {
    let continue_until = SessionCloseout::from_choice(
        CloseoutChoice::new(CloseoutPolicy::Continue).with_expires_at_ms(1_000),
        0,
    );
    assert!(continue_until.permission().allows_new_paid_calls(999));
    assert!(!continue_until.permission().allows_new_paid_calls(1_000));
    assert!(closeout_blocks_launch(Some(&continue_until), ChargeSource::WorkBudget, 999).is_none());
    let expired = closeout_blocks_launch(Some(&continue_until), ChargeSource::WorkBudget, 1_000)
        .expect("expired permission blocks paid launch");
    assert!(expired.contains("到期"));
    assert!(
        closeout_blocks_launch(Some(&continue_until), ChargeSource::LocalOnly, 1_000).is_none()
    );

    let mut no_budget = SessionCloseout::from_choice(
        CloseoutChoice::new(CloseoutPolicy::Continue).with_remaining_budget_usd(0.0),
        0,
    );
    let exhausted = closeout_blocks_launch(Some(&no_budget), ChargeSource::WorkBudget, 10)
        .expect("exhausted budget blocks paid launch");
    assert!(exhausted.contains("剩余额度已用尽"));
    assert!(closeout_blocks_launch(Some(&no_budget), ChargeSource::LocalOnly, 10).is_none());
    no_budget.remaining_budget_usd = Some(2.5);
    assert!(closeout_blocks_launch(Some(&no_budget), ChargeSource::WorkBudget, 10).is_none());

    let awaiting = SessionCloseout::awaiting_choice(0);
    assert!(closeout_blocks_launch(Some(&awaiting), ChargeSource::MeteredChannel, 10).is_some());
    assert!(closeout_blocks_launch(Some(&awaiting), ChargeSource::LocalOnly, 10).is_none());
    assert!(closeout_blocks_launch(None, ChargeSource::WorkBudget, 10).is_none());
}

#[tokio::test]
async fn cancelled_work_cleanup_keeps_the_revoked_dispatch_grant() {
    let temp = tempfile::tempdir().unwrap();
    let (manager, notifier) = test_manager(&temp);
    let host = CancellationToken::new();
    let prepared = manager
        .prepare(
            BackgroundTaskSpec::new("session", "turn", "agent").with_work_backed(true),
            Some(host.clone()),
            false,
            BackgroundTaskStatus::Queued,
        )
        .await
        .unwrap();
    let task_id = prepared.task_id;
    let (cleaned, observed) = oneshot::channel();
    manager
        .begin_closeout(CloseoutScope::Session {
            parent_session_id: "session".into(),
        })
        .await
        .unwrap();
    host.cancel();
    manager
        .run_task(
            &task_id,
            prepared.context,
            move |context| async move {
                assert!(context.is_cancelled());
                let grant = super::current_task_grant().expect("cleanup still has its grant");
                assert!(grant.admit().is_err());
                assert!(grant.submit(&mut || panic!("cancelled dispatch")).is_err());
                cleaned.send(()).unwrap();
                TaskOutcome::cancelled()
            },
            None,
            Arc::new(tokio::sync::Semaphore::new(0)),
            crate::background::TaskLaunch {
                grant: prepared.grant,
                kind: crate::background::LaunchKind::Work,
            },
        )
        .await;
    observed.await.expect("work cleanup");
    assert_eq!(notifier.len(), 1);
    assert_eq!(
        manager.task(&task_id).await.unwrap().unwrap().status,
        BackgroundTaskStatus::Cancelled
    );
}
