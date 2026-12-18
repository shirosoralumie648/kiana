//! W-03：进程级后台并发上限与 FIFO 队列。
//!
//! 该测试二进制独占一个进程，因此在任何任务启动前把全局上限固定为 2；同文件内的
//! 其它用例共享同一上限（不 spawn 任务的 sweep 用例不受影响）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kiana_session::background::{
    BackgroundTaskJournal, BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskRecord,
    BackgroundTaskSpec, BackgroundTaskStatus, MemoryTaskJournal, RecordingNotifier, TaskOutcome,
    configure_background_concurrency,
};
use tokio::sync::oneshot;

static WORKER_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn manager(
    dir: &std::path::Path,
    journal: Arc<MemoryTaskJournal>,
    notifier: Arc<RecordingNotifier>,
) -> Arc<BackgroundTaskManager> {
    BackgroundTaskManager::new(BackgroundTaskOptions::new(
        dir.to_path_buf(),
        journal,
        notifier,
    ))
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

async fn record_status(
    manager: &BackgroundTaskManager,
    task_id: &str,
) -> Option<BackgroundTaskStatus> {
    manager
        .task(task_id)
        .await
        .expect("task record")
        .map(|record| record.status)
}

#[tokio::test(flavor = "current_thread")]
async fn three_workers_with_cap_two_queue_the_third_and_notify_once() {
    let _lock = WORKER_TEST_LOCK.lock().await;
    configure_background_concurrency(2);
    let temp = tempfile::tempdir().expect("temp");
    let journal = Arc::new(MemoryTaskJournal::new());
    let notifier = Arc::new(RecordingNotifier::new());
    let manager = manager(&temp.path().join("outputs"), journal, notifier.clone());

    let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let third_started = Arc::new(AtomicBool::new(false));
    let (release1, wait1) = oneshot::channel();
    let (release2, wait2) = oneshot::channel();
    let (release3, wait3) = oneshot::channel();

    let started1 = Arc::clone(&started);
    let first = manager
        .start(
            BackgroundTaskSpec::new("parent", "turn-1", "agent").with_description("first"),
            move |_context| async move {
                started1.fetch_add(1, Ordering::SeqCst);
                let _ = wait1.await;
                TaskOutcome::completed("first done")
            },
        )
        .await
        .expect("start first");

    let started2 = Arc::clone(&started);
    let second = manager
        .start(
            BackgroundTaskSpec::new("parent", "turn-1", "agent").with_description("second"),
            move |_context| async move {
                started2.fetch_add(1, Ordering::SeqCst);
                let _ = wait2.await;
                TaskOutcome::completed("second done")
            },
        )
        .await
        .expect("start second");

    let started3 = Arc::clone(&started);
    let third_flag = Arc::clone(&third_started);
    let third = manager
        .start(
            BackgroundTaskSpec::new("parent", "turn-1", "agent").with_description("third"),
            move |_context| async move {
                started3.fetch_add(1, Ordering::SeqCst);
                third_flag.store(true, Ordering::SeqCst);
                let _ = wait3.await;
                TaskOutcome::completed("third done")
            },
        )
        .await
        .expect("start third");

    // 前两个拿到许可，第三个进入 Queued 且尚未开始执行。
    wait_until("two running workers", || {
        started.load(Ordering::SeqCst) == 2
    })
    .await;
    assert_eq!(
        record_status(&manager, &first.task_id).await,
        Some(BackgroundTaskStatus::Running)
    );
    assert_eq!(
        record_status(&manager, &second.task_id).await,
        Some(BackgroundTaskStatus::Running)
    );
    assert_eq!(
        record_status(&manager, &third.task_id).await,
        Some(BackgroundTaskStatus::Queued),
        "the third worker must be queued, not running"
    );
    assert!(!third_started.load(Ordering::SeqCst));

    // 释放第一个许可：第三个必须从 Queued 前进到 Running，且只开始一次。
    release1.send(()).expect("release first");
    wait_until("third worker to start", || {
        third_started.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        record_status(&manager, &third.task_id).await,
        Some(BackgroundTaskStatus::Running)
    );

    release2.send(()).expect("release second");
    release3.send(()).expect("release third");
    wait_until("three notifications", || notifier.len() == 3).await;
    let notifications = notifier.notifications();
    assert_eq!(notifications.len(), 3, "{notifications:?}");
    for notification in &notifications {
        assert_eq!(notification.status, BackgroundTaskStatus::Completed);
        assert_eq!(notification.terminal_seq, 1);
    }
    // 每个 task 恰好一条通知。
    for handle in [&first, &second, &third] {
        assert_eq!(
            notifications
                .iter()
                .filter(|notification| notification.task_id == handle.task_id)
                .count(),
            1,
            "{notifications:?}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn background_cancels_queued_start_and_start_local_before_releasing_permits() {
    let _lock = WORKER_TEST_LOCK.lock().await;
    configure_background_concurrency(2);
    tokio::task::LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().expect("temp");
            let notifier = Arc::new(RecordingNotifier::new());
            let manager = manager(
                temp.path(),
                Arc::new(MemoryTaskJournal::new()),
                notifier.clone(),
            );
            let mut blockers = Vec::new();
            for _ in 0..2 {
                let (release, wait) = oneshot::channel::<()>();
                let blocker = manager
                    .start(
                        BackgroundTaskSpec::new("parent", "turn", "agent"),
                        move |_| async {
                            let _ = wait.await;
                            TaskOutcome::completed("released")
                        },
                    )
                    .await
                    .expect("start blocker");
                assert_eq!(
                    record_status(&manager, &blocker.task_id).await,
                    Some(BackgroundTaskStatus::Running)
                );
                blockers.push(release);
            }

            let ran = Arc::new(AtomicBool::new(false));
            let work = {
                let ran = ran.clone();
                move |_| async move {
                    ran.store(true, Ordering::SeqCst);
                    TaskOutcome::completed("unexpected work")
                }
            };
            let spec = || BackgroundTaskSpec::new("parent", "turn", "agent");
            let threaded = manager
                .start(spec(), work.clone())
                .await
                .expect("start queued task");
            let local = manager
                .start_local(spec(), work)
                .await
                .expect("start queued local task");
            for handle in [&threaded, &local] {
                assert_eq!(
                    record_status(&manager, &handle.task_id).await,
                    Some(BackgroundTaskStatus::Queued)
                );
                assert!(
                    tokio::time::timeout(
                        Duration::from_millis(400),
                        manager.cancel(&handle.task_id)
                    )
                    .await
                    .expect("cancellation should not wait for a permit or abort grace period")
                    .expect("cancel queued task")
                );
            }
            wait_until("two cancellation notifications", || notifier.len() == 2).await;
            for handle in [&threaded, &local] {
                assert_eq!(
                    record_status(&manager, &handle.task_id).await,
                    Some(BackgroundTaskStatus::Cancelled)
                );
            }
            for release in blockers {
                release.send(()).expect("release blocker");
            }
            wait_until("both blockers finished", || notifier.len() == 4).await;
            assert!(!ran.load(Ordering::SeqCst));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_queued_record_from_a_dead_process_is_terminalized_once() {
    configure_background_concurrency(2);
    let temp = tempfile::tempdir().expect("temp");
    let journal = Arc::new(MemoryTaskJournal::new());
    let notifier = Arc::new(RecordingNotifier::new());
    let manager = manager(
        &temp.path().join("outputs"),
        journal.clone(),
        notifier.clone(),
    );

    let record = BackgroundTaskRecord {
        version: 1,
        task_id: "task_crashed_queued".to_string(),
        parent_session_id: "parent".to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "agent".to_string(),
        description: Some("queued before crash".to_string()),
        status: BackgroundTaskStatus::Queued,
        terminal_seq: 0,
        terminal: None,
        output_path: temp
            .path()
            .join("outputs")
            .join("task_crashed_queued.output")
            .to_string_lossy()
            .into_owned(),
        output_bytes: 0,
        output_truncated: false,
        notified: false,
        attempts: 1,
        created_at_ms: 1,
        updated_at_ms: 1,
        pid: Some(u32::MAX - 1),
        process_start_token: None,
        work_backed: false,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    };
    journal.save(record).await.expect("save queued record");

    let report = manager
        .sweep_for_session(Some("parent"))
        .await
        .expect("sweep");
    assert_eq!(report.terminalized, vec!["task_crashed_queued".to_string()]);
    let loaded = manager
        .task("task_crashed_queued")
        .await
        .expect("load")
        .expect("record");
    assert_eq!(loaded.status, BackgroundTaskStatus::Interrupted);
    assert_eq!(
        loaded
            .terminal
            .as_ref()
            .and_then(|terminal| terminal.reason.as_deref()),
        Some("never_started"),
        "a queued record that never started must be distinguishable from process_lost"
    );
    assert!(loaded.notified);
    assert_eq!(notifier.len(), 1);

    // 第二次 sweep 不会重复终态或重复通知。
    manager
        .sweep_for_session(Some("parent"))
        .await
        .expect("sweep again");
    assert_eq!(notifier.len(), 1);
}
