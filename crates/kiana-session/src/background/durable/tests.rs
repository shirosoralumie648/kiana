use super::*;
use crate::background::journal::{BackgroundTaskStatus, BackgroundTaskTerminal, TaskUsage};
use crate::durable_store::{OWNER_FILE, read_owner_record, try_lock_directory};

fn record(task_id: &str, session_id: &str) -> BackgroundTaskRecord {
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
        output_path: "/tmp/out".to_string(),
        output_bytes: 0,
        output_truncated: false,
        notified: false,
        attempts: 1,
        created_at_ms: now_millis(),
        updated_at_ms: now_millis(),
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
async fn load_after_a_restart_scan_reuses_the_records_parent_session() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = DurableTaskJournal::new(temp.path());
    first
        .save(record("task_scan", "session-scan"))
        .await
        .expect("save");

    // 新实例的 task_owner 为空：第一次 load 走 all_sessions 扫描并把目录名写进
    // 索引；第二次 load 必须仍能命中真实记录，而不是按目录名重新打开空存储。
    let second = DurableTaskJournal::new(temp.path());
    let loaded = second
        .load("task_scan")
        .await
        .expect("first load")
        .expect("record after scan");
    assert_eq!(loaded.parent_session_id, "session-scan");
    let again = second
        .load("task_scan")
        .await
        .expect("second load")
        .expect("record after cached owner");
    assert_eq!(again.parent_session_id, "session-scan");
}

#[tokio::test]
async fn records_survive_a_new_journal_instance_and_finish_is_a_cas() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = DurableTaskJournal::new(temp.path());
    first
        .save(record("task_1", "session-a"))
        .await
        .expect("save");

    // 新的实例（模拟进程重启）仍能读回运行中的记录。
    let second = DurableTaskJournal::new(temp.path());
    let loaded = second.load("task_1").await.expect("load").expect("record");
    assert_eq!(loaded.status, BackgroundTaskStatus::Running);
    let recoverable = second.list_recoverable().await.expect("list");
    assert_eq!(recoverable.len(), 1);

    let terminal = BackgroundTaskTerminal {
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        finished_at_ms: now_millis(),
    };
    let won = second
        .finish("task_1", terminal.clone(), 3, false)
        .await
        .expect("finish")
        .expect("first finish wins");
    assert_eq!(won.terminal_seq, 1);
    let lost = second
        .finish("task_1", terminal, 3, false)
        .await
        .expect("second finish");
    assert!(lost.is_none(), "terminal transition is compare-and-set");

    let third = DurableTaskJournal::new(temp.path());
    let loaded = third.load("task_1").await.expect("load").expect("record");
    assert!(loaded.is_terminal());
    assert_eq!(loaded.terminal_seq, 1);
    // 终态但尚未通知的记录仍会出现在 recoverable 里（重启后 sweep 负责补通知）。
    let pending = third.list_recoverable().await.expect("list");
    assert_eq!(pending.len(), 1);
    assert!(pending[0].is_terminal());
    assert!(!pending[0].notified);
    third
        .mark_notified("task_1", 1)
        .await
        .expect("mark notified");
    assert!(
        DurableTaskJournal::new(temp.path())
            .list_recoverable()
            .await
            .expect("list")
            .is_empty()
    );
}

fn notification_fixture(task_id: &str, parent: &str) -> BackgroundTaskNotification {
    BackgroundTaskNotification {
        task_id: task_id.to_string(),
        terminal_seq: 1,
        parent_session_id: parent.to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "bash".to_string(),
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        output_path: "/tmp/out".to_string(),
        output_bytes: 0,
        output_truncated: false,
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    }
}

#[test]
fn take_notifications_for_drains_only_the_requested_parent_session() {
    let temp = tempfile::tempdir().expect("tempdir");
    let journal = DurableTaskJournal::new(temp.path());
    journal.enqueue_notification(notification_fixture("task_a", "session-a"));
    journal.enqueue_notification(notification_fixture("task_b", "session-b"));

    let taken = journal.take_notifications_for("session-a");
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].task_id, "task_a");
    assert_eq!(journal.pending_notifications(), 1);

    let taken = journal.take_notifications_for("session-b");
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].task_id, "task_b");
    assert_eq!(journal.pending_notifications(), 0);
}

#[test]
fn ready_versions_are_tracked_per_parent_session() {
    let temp = tempfile::tempdir().expect("tempdir");
    let journal = DurableTaskJournal::new(temp.path());
    let session_a = journal.ready_version_for("session-a");
    let session_b = journal.ready_version_for("session-b");
    journal.enqueue_notification(notification_fixture("task_b", "session-b"));
    assert_eq!(session_a.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(session_b.load(std::sync::atomic::Ordering::SeqCst), 1);
    journal.enqueue_notification(notification_fixture("task_a", "session-a"));
    assert_eq!(session_a.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(session_b.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unconsumed_deliveries_are_replayed_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let terminal = BackgroundTaskTerminal {
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        finished_at_ms: now_millis(),
    };
    let notification = BackgroundTaskNotification {
        task_id: "task_3".to_string(),
        terminal_seq: 1,
        parent_session_id: "session-c".to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "bash".to_string(),
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        output_path: "/tmp/out".to_string(),
        output_bytes: 0,
        output_truncated: false,
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    };
    {
        let first = DurableTaskJournal::new(temp.path());
        first
            .save(record("task_3", "session-c"))
            .await
            .expect("save");
        first
            .finish("task_3", terminal, 0, false)
            .await
            .expect("finish");
        first.notify(&notification).await.expect("notify");
        first
            .mark_notified("task_3", 1)
            .await
            .expect("mark notified");
        // 进程在父会话取走通知之前退出：进程内队列随进程消失。
        let _ = first.take_notifications();
    }

    let second = DurableTaskJournal::new(temp.path());
    second
        .replay_unconsumed_deliveries(Some("session-c"))
        .await
        .expect("replay");
    let replayed = second.take_notifications();
    assert_eq!(replayed.len(), 1, "delivery survives a process restart");
    assert_eq!(replayed[0].task_id, "task_3");
    second
        .mark_deliveries_consumed(&replayed)
        .await
        .expect("mark consumed");

    let third = DurableTaskJournal::new(temp.path());
    third
        .replay_unconsumed_deliveries(Some("session-c"))
        .await
        .expect("replay");
    assert!(
        third.take_notifications().is_empty(),
        "consumed deliveries must not be replayed"
    );
}

#[tokio::test]
async fn replay_is_scoped_to_the_requested_parent_session() {
    let temp = tempfile::tempdir().expect("tempdir");
    let terminal = BackgroundTaskTerminal {
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        finished_at_ms: now_millis(),
    };
    let journal = DurableTaskJournal::new(temp.path());
    for (task_id, session_id) in [("task_a", "session-a"), ("task_b", "session-b")] {
        journal
            .save(record(task_id, session_id))
            .await
            .expect("save");
        journal
            .finish(task_id, terminal.clone(), 0, false)
            .await
            .expect("finish");
        let notification = BackgroundTaskNotification {
            task_id: task_id.to_string(),
            terminal_seq: 1,
            parent_session_id: session_id.to_string(),
            parent_turn_id: "turn-1".to_string(),
            tool: "bash".to_string(),
            status: BackgroundTaskStatus::Completed,
            reason: None,
            exit_code: Some(0),
            output_path: "/tmp/out".to_string(),
            output_bytes: 0,
            output_truncated: false,
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
            work_id: None,
            run_id: None,
            scope_work_id: None,
            scope_work_uid: None,
        };
        journal.notify(&notification).await.expect("notify");
        journal
            .mark_notified(task_id, 1)
            .await
            .expect("mark notified");
        let _ = journal.take_notifications();
    }

    let second = DurableTaskJournal::new(temp.path());
    second
        .replay_unconsumed_deliveries(Some("session-b"))
        .await
        .expect("replay");
    let replayed = second.take_notifications();
    assert_eq!(replayed.len(), 1, "only the requested session's delivery");
    assert_eq!(replayed[0].task_id, "task_b");
}

#[tokio::test]
async fn notification_delivery_is_idempotent_by_task_and_terminal_seq() {
    let temp = tempfile::tempdir().expect("tempdir");
    let journal = DurableTaskJournal::new(temp.path());
    journal
        .save(record("task_2", "session-b"))
        .await
        .expect("save");
    let terminal = BackgroundTaskTerminal {
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        finished_at_ms: now_millis(),
    };
    journal
        .finish("task_2", terminal, 0, false)
        .await
        .expect("finish");
    let notification = BackgroundTaskNotification {
        task_id: "task_2".to_string(),
        terminal_seq: 1,
        parent_session_id: "session-b".to_string(),
        parent_turn_id: "turn-1".to_string(),
        tool: "bash".to_string(),
        status: BackgroundTaskStatus::Completed,
        reason: None,
        exit_code: Some(0),
        output_path: "/tmp/out".to_string(),
        output_bytes: 0,
        output_truncated: false,
        usage: TaskUsage::default(),
        verification: None,
        acceptance: None,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    };
    journal.notify(&notification).await.expect("notify");
    journal.notify(&notification).await.expect("notify again");
    let delivered = journal.take_notifications();
    assert_eq!(delivered.len(), 1, "in-process queue dedups the key");
    assert!(journal.take_notifications().is_empty());
}

#[tokio::test]
async fn all_sessions_skips_a_store_held_by_another_lock_holder() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("root");
    let directory = root.join("foreign-session");
    std::fs::create_dir_all(&directory).expect("directory");
    let lock = try_lock_directory(&directory)
        .expect("lock open")
        .expect("lock");
    let journal = DurableTaskJournal::new(&root);
    let sessions = journal.all_sessions().await.expect("sessions");
    assert!(
        sessions.is_empty(),
        "another live process's store must not be opened: {}",
        sessions.len()
    );
    drop(lock);
}

#[tokio::test]
async fn all_sessions_claims_unowned_directories_for_this_process() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("root");
    let directory = root.join("own-session");
    std::fs::create_dir_all(&directory).expect("directory");

    let journal = DurableTaskJournal::new(&root);
    let sessions = journal.all_sessions().await.expect("sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        read_owner_record(&directory.join(OWNER_FILE)).map(|owner| owner.pid),
        Some(std::process::id())
    );
}

#[test]
fn take_notifications_for_scope_isolates_works_and_unfocused_mode() {
    let temp = tempfile::tempdir().expect("tempdir");
    let journal = DurableTaskJournal::new(temp.path());

    let mut work_a = notification_fixture("task_a", "session-1");
    work_a.scope_work_id = Some(1);
    work_a.scope_work_uid = Some("uid-1".to_string());

    let mut work_b = notification_fixture("task_b", "session-1");
    work_b.scope_work_id = Some(2);
    work_b.scope_work_uid = Some("uid-2".to_string());

    let unscoped = notification_fixture("task_agents", "session-1");

    journal.enqueue_notification(work_a);
    journal.enqueue_notification(work_b);
    journal.enqueue_notification(unscoped);

    assert_eq!(
        journal.pending_agent_commands("session-1"),
        vec![("task_agents".to_string(), 1)]
    );
    assert!(journal.pending_agent_commands("other").is_empty());
    assert_eq!(
        journal.pending_notifications(),
        3,
        "viewing a receipt cannot drain it"
    );

    // Focused on Work B: drains only task_b; task_a and task_agents stay queued.
    let taken_b = journal.take_notifications_for_scope("session-1", Some(2), Some("uid-2"));
    assert_eq!(taken_b.len(), 1);
    assert_eq!(taken_b[0].task_id, "task_b");
    assert_eq!(journal.pending_notifications(), 2);

    // Unfocused (Agents mode): drains only task_agents; task_a stays queued.
    let taken_agents = journal.take_notifications_for_scope("session-1", None, None);
    assert_eq!(taken_agents.len(), 1);
    assert_eq!(taken_agents[0].task_id, "task_agents");
    assert!(journal.pending_agent_commands("session-1").is_empty());
    assert_eq!(journal.pending_notifications(), 1);

    // Focused on Work A: drains task_a.
    let taken_a = journal.take_notifications_for_scope("session-1", Some(1), Some("uid-1"));
    assert_eq!(taken_a.len(), 1);
    assert_eq!(taken_a[0].task_id, "task_a");
    assert_eq!(journal.pending_notifications(), 0);
}
