//! durable journal 的崩溃恢复集成：新进程（新 journal 实例）能读到运行中记录并
//! terminalize + 恰好一次通知。

use std::sync::Arc;

use kiana_session::background::journal::{
    BackgroundTaskJournal, BackgroundTaskRecord, BackgroundTaskStatus,
};
use kiana_session::background::{BackgroundTaskManager, BackgroundTaskOptions, DurableTaskJournal};

fn running_record(task_id: &str, session_id: &str, output_path: &str) -> BackgroundTaskRecord {
    BackgroundTaskRecord {
        version: 1,
        task_id: task_id.to_string(),
        parent_session_id: session_id.to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "bash".to_string(),
        description: None,
        status: BackgroundTaskStatus::Running,
        terminal_seq: 0,
        terminal: None,
        output_path: output_path.to_string(),
        output_bytes: 0,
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
    }
}

#[tokio::test]
async fn crash_leaves_a_running_record_that_the_next_process_terminalizes_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let journal_dir = temp.path().join("journal");
    let output_dir = temp.path().join("outputs");
    std::fs::create_dir_all(&output_dir).expect("outputs");
    let output_path = output_dir.join("task_crash.output");
    std::fs::write(&output_path, "partial").expect("output");

    // 进程 A：写入运行中记录后“崩溃”（drop journal/manager，不 finish）。
    {
        let journal = Arc::new(DurableTaskJournal::new(&journal_dir));
        journal
            .save(running_record(
                "task_crash",
                "session-a",
                &output_path.to_string_lossy(),
            ))
            .await
            .expect("save");
        drop(journal);
    }

    // 进程 B：新的 journal 实例从 durable 存储读到记录，sweep 将其 terminalize 并投递
    // 一次通知。
    let journal = Arc::new(DurableTaskJournal::new(&journal_dir));
    let recoverable = journal.list_recoverable().await.expect("list");
    assert_eq!(recoverable.len(), 1, "{recoverable:?}");
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        &output_dir,
        Arc::clone(&journal) as Arc<dyn BackgroundTaskJournal>,
        Arc::clone(&journal) as Arc<dyn kiana_session::background::BackgroundTaskNotifier>,
    ));
    let report = manager.sweep().await.expect("sweep");
    assert_eq!(report.terminalized, vec!["task_crash".to_string()]);
    let notifications = journal.take_notifications();
    assert_eq!(notifications.len(), 1, "one terminal notification");
    assert_eq!(notifications[0].task_id, "task_crash");
    assert_eq!(notifications[0].status, BackgroundTaskStatus::Interrupted);
    // 生产路径（continuity）取走通知后会确认消费；否则下一次 sweep 会按
    // at-least-once 语义重放这份投递。
    journal
        .mark_deliveries_consumed(&notifications)
        .await
        .expect("mark consumed");

    // 第二次 sweep 不会再通知同一 key。
    let report = manager.sweep().await.expect("second sweep");
    assert!(report.terminalized.is_empty(), "{report:?}");
    assert!(journal.take_notifications().is_empty());

    // durable 记录保留终态。
    let record = journal
        .load("task_crash")
        .await
        .expect("load")
        .expect("record");
    assert!(record.is_terminal());
    assert_eq!(record.terminal_seq, 1);
    assert!(record.notified);
}

#[tokio::test]
async fn restart_preserves_originating_home_or_work_and_reads_pre_scope_records() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("journal");
    let outputs = temp.path().join("outputs");
    std::fs::create_dir_all(&outputs).unwrap();
    let scopes = [
        ("task_home", None, Some("pm-home:session-a")),
        ("task_project", Some(1), Some("uid1")),
        ("task_legacy", None, None),
    ];
    {
        let journal = DurableTaskJournal::new(&directory);
        for (id, number, uid) in scopes {
            let path = outputs.join(format!("{id}.output"));
            std::fs::write(&path, "partial").unwrap();
            let mut record = running_record(id, "session-a", &path.to_string_lossy());
            record.scope_work_id = number;
            record.scope_work_uid = uid.map(str::to_owned);
            if uid.is_none() {
                let json = serde_json::to_value(&record).unwrap();
                assert!(json.get("scopeWorkId").is_none() && json.get("scopeWorkUid").is_none());
                record = serde_json::from_value(json).unwrap();
            }
            journal.save(record).await.unwrap();
        }
    }
    let journal = Arc::new(DurableTaskJournal::new(&directory));
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        &outputs,
        journal.clone(),
        journal.clone(),
    ));
    manager.sweep().await.unwrap();
    let messages = journal.take_notifications();
    assert_eq!(messages.len(), scopes.len());
    for (id, number, uid) in scopes {
        let message = messages.iter().find(|m| m.task_id == id).unwrap();
        assert_eq!(message.scope_work_id, number);
        assert_eq!(message.scope_work_uid.as_deref(), uid);
        assert_eq!(message.verification, None);
    }
    journal.mark_deliveries_consumed(&messages).await.unwrap();
    manager.sweep().await.unwrap();
    assert!(journal.take_notifications().is_empty());
}
