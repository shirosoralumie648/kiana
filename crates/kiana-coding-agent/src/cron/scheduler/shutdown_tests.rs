//! 模拟写完未派发证据后、释放认领者前，以及下一位重新认领后再次退出的账本。

use super::tests::{RecordingDispatcher, at, fixed_scheduler, job};
use super::*;
use crate::cron::schedule::ScheduleSpec;
use crate::cron::store::MemoryCronStore;

fn interrupted() -> (CronJob, CronExecution) {
    let slot = at("2026-11-07T10:00:00Z");
    let mut pending = job("once", ScheduleSpec::at("2026-11-07T10:00:00Z"), slot);
    pending.grace_minutes = 0;
    pending.next_run_at = None;
    pending.pending_slot = Some(slot);
    let dead = ProcessFingerprint::for_pid(999_999_999);
    pending.pending_owner = Some(dead.clone());
    let mut returned =
        CronExecution::claimed(format!("once-{slot}-{slot}-0"), &pending, slot, dead, slot);
    returned.status = ExecutionStatus::Cancelled;
    returned.settlement = Some(ExecutionSettlement::undispatched(pending.version));
    returned.finished_at = Some(slot);
    (pending, returned)
}

#[tokio::test]
async fn interrupted_return_or_interrupted_reclaim_recovers_one_shot_once() {
    for reclaimed in [false, true] {
        let (mut pending, returned) = interrupted();
        if reclaimed {
            pending.pending_owner = Some(ProcessFingerprint::for_pid(999_999_998));
            pending.version += 1;
        }
        let store = Arc::new(MemoryCronStore::new());
        store.insert_legacy_job(&pending);
        store.save_execution(&returned).unwrap();
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), returned.slot);
        let report = scheduler.tick(returned.slot).await.unwrap();
        assert_eq!(report.recovered, ["once"]);
        assert_eq!(
            store.get_execution(&returned.id).unwrap(),
            Some(returned.clone())
        );
        let attempts = store.list_executions().unwrap();
        assert_eq!(attempts.len(), 2);
        assert!(
            attempts
                .iter()
                .any(|entry| entry.id != returned.id && entry.status == ExecutionStatus::Completed)
        );
        assert_eq!(report.dispatched, ["once"]);
        assert!(
            scheduler
                .tick(returned.slot)
                .await
                .unwrap()
                .dispatched
                .is_empty()
        );
        assert_eq!(dispatcher.seen.lock().unwrap().len(), 1);
        let done = store.get_job("once").unwrap().unwrap();
        assert!(!done.enabled);
        assert_eq!(done.run_count, 1);
        assert_eq!(done.pending_slot, None);
    }
}

#[tokio::test]
async fn returned_record_does_not_hide_concurrent_execution_or_completed_settlement() {
    let (mut pending, returned) = interrupted();
    let now = returned.slot;
    let owner = ProcessFingerprint::current();
    pending.pending_owner = Some(owner.clone());
    let mut real = CronExecution::claimed("a-real", &pending, now, owner, now);
    real.status = ExecutionStatus::Running;
    real.started_at = Some(now);
    real.attempts = 1;
    let store = Arc::new(MemoryCronStore::new());
    store.insert_legacy_job(&pending);
    store.save_execution(&returned).unwrap();
    store.save_execution(&real).unwrap();
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    assert!(scheduler.tick(now).await.unwrap().dispatched.is_empty());
    assert_eq!(store.get_job("once").unwrap().unwrap(), pending);
    real.status = ExecutionStatus::Completed;
    real.finished_at = Some(now);
    real.outcome = Some(ExecutionOutcome::ModelTurn);
    real.settlement = Some(ExecutionSettlement {
        version: Some(1),
        job_version: Some(pending.version),
        dispatched_at: Some(now),
        one_shot: Some(true),
        finish: Some(false),
    });
    store.save_execution(&real).unwrap();
    assert_eq!(scheduler.tick(now).await.unwrap().recovered, ["once"]);
    let done = store.get_job("once").unwrap().unwrap();
    assert_eq!(done.run_count, 1);
    assert_eq!(done.pending_slot, None);
    assert!(dispatcher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn incomplete_return_keeps_pending_but_explicit_cancel_consumes_the_slot() {
    let (pending, mut returned) = interrupted();
    let now = returned.slot;
    returned.started_at = Some(now);
    let store = Arc::new(MemoryCronStore::new());
    store.insert_legacy_job(&pending);
    store.save_execution(&returned).unwrap();
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    assert!(!scheduler.tick(now).await.unwrap().warnings.is_empty());
    assert_eq!(store.get_job("once").unwrap().unwrap(), pending);
    returned.started_at = None;
    returned.settlement = None;
    returned.error = Some("scheduler stopped before dispatch".into());
    store.save_execution(&returned).unwrap();
    scheduler.tick(now).await.unwrap();
    let cancelled = store.get_job("once").unwrap().unwrap();
    assert_eq!(cancelled.status_reason, Some(CronJobReason::Cancelled));
    assert_eq!(cancelled.pending_slot, None);
    assert!(!cancelled.enabled);
    assert!(dispatcher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn legacy_settlement_path_holds_v2_and_reopen_preserves_both_id_formats() {
    use crate::cron::store::FileCronStore;

    let temp = tempfile::tempdir().unwrap();
    let (pending, returned) = interrupted();
    let now = returned.slot;
    let store = Arc::new(FileCronStore::new(temp.path()).unwrap());
    store.save_job(&pending).unwrap();
    store.save_execution(&returned).unwrap();
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now);
    let mut report = TickReport::default();
    // 旧版只走版本 1 结算入口。版本 2 无法按已派发任务结算，保留待处理槽位。
    let stored = store.get_job("once").unwrap().unwrap();
    assert!(
        scheduler
            .recover_terminal_decision(&stored, &returned, &mut report)
            .await
            .unwrap()
    );
    assert!(!report.warnings.is_empty());
    assert_eq!(store.get_job("once").unwrap().unwrap(), stored);
    assert_eq!(scheduler.tick(now).await.unwrap().dispatched, ["once"]);
    drop(scheduler);
    drop(store);
    let reopened = FileCronStore::new(temp.path()).unwrap();
    assert_eq!(
        reopened.get_execution(&returned.id).unwrap().as_ref(),
        Some(&returned)
    );
    let completed = reopened
        .list_executions()
        .unwrap()
        .into_iter()
        .find(|entry| entry.status == ExecutionStatus::Completed)
        .unwrap();
    assert!(uuid::Uuid::parse_str(&completed.id).is_ok());
    assert_eq!(completed.settlement.unwrap().version, Some(1));
}
