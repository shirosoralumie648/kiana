use std::sync::Arc;

use super::super::schedule::ScheduleSpec;
use super::super::store::MemoryCronStore;
use super::tests::{RecordingDispatcher, at, fixed_scheduler, job};
use super::*;

fn opted_grid_job(id: &str, schedule: ScheduleSpec, slot: i64, mode: CatchUpMode) -> CronJob {
    let mut task = job(id, schedule, slot);
    task.grace_minutes = 1;
    task.catch_up = Some(super::super::store::CatchUpV1 {
        version: 1,
        schedule: task.schedule.clone(),
        timezone: task.timezone.clone(),
        mode: mode.clone(),
        reason: (mode == CatchUpMode::Once).then(|| "still useful".to_string()),
        next_original: Some(slot),
        pending_original: None,
        pending_catch_up: false,
        extra: Default::default(),
    });
    task
}

#[tokio::test]
async fn grid_skip_does_not_turn_a_throttling_delay_into_a_slot() {
    for (schedule, old, next) in [
        (
            ScheduleSpec::cron("0 9 * * *"),
            "2026-11-01T09:00:00Z",
            "2026-11-04T09:00:00Z",
        ),
        (
            ScheduleSpec::every("24h"),
            "2026-11-01T00:00:00Z",
            "2026-11-04T00:00:00Z",
        ),
    ] {
        let store = Arc::new(MemoryCronStore::new());
        let dispatcher = Arc::new(RecordingDispatcher::default());
        store.insert_legacy_job(&opted_grid_job(
            "grid",
            schedule,
            at(old),
            CatchUpMode::Skip,
        ));
        let now = at("2026-11-03T10:00:00Z");
        let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
        scheduler.tick(now).await.unwrap();
        assert_eq!(
            store.get_job("grid").unwrap().unwrap().next_run_at,
            Some(at(next))
        );
        scheduler.tick(at("2026-11-03T12:00:00Z")).await.unwrap();
        assert!(dispatcher.seen.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn grid_catch_up_retains_original_and_does_not_repeat_after_restart() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let old = at("2026-11-01T09:00:00Z");
    let now = at("2026-11-03T10:00:00Z");
    store.insert_legacy_job(&opted_grid_job(
        "grid",
        ScheduleSpec::cron("0 9 * * *"),
        old,
        CatchUpMode::Once,
    ));
    fixed_scheduler(store.clone(), dispatcher.clone(), now)
        .tick(now)
        .await
        .unwrap();
    fixed_scheduler(store.clone(), dispatcher.clone(), now)
        .tick(now)
        .await
        .unwrap();
    let seen = dispatcher.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].slot, old);
    let policy = seen[0].job.catch_up.as_ref().unwrap();
    assert_eq!(policy.pending_original, Some(old));
    assert!(policy.pending_catch_up);
    drop(seen);
    let executions = store.list_executions().unwrap();
    let origin = executions[0].original_schedule.as_ref().unwrap();
    assert_eq!(origin.slot, old);
    assert!(origin.catch_up);
    assert_eq!(origin.reason.as_deref(), Some("still useful"));
    assert_eq!(
        store.get_job("grid").unwrap().unwrap().next_run_at,
        Some(at("2026-11-04T09:00:00Z"))
    );
}

#[tokio::test]
async fn grid_recovery_prioritizes_current_slot_and_repeated_ticks_do_not_duplicate() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-03T09:00:00Z");
    store.insert_legacy_job(&opted_grid_job(
        "grid",
        ScheduleSpec::cron("0 9 * * *"),
        at("2026-11-01T09:00:00Z"),
        CatchUpMode::Once,
    ));
    for _ in 0..3 {
        fixed_scheduler(store.clone(), dispatcher.clone(), now)
            .tick(now)
            .await
            .unwrap();
    }
    let seen = dispatcher.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].slot, now);
    assert!(!seen[0].job.catch_up.as_ref().unwrap().pending_catch_up);
}

#[tokio::test]
async fn pending_catch_up_recovers_after_grace_without_duplicate() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let old = at("2026-11-01T09:00:00Z");
    let now = at("2026-11-03T10:00:00Z");
    let next = at("2026-11-04T09:00:00Z");
    let mut task = opted_grid_job(
        "grid",
        ScheduleSpec::cron("0 9 * * *"),
        old,
        CatchUpMode::Once,
    );
    task.next_run_at = Some(next);
    task.pending_slot = Some(old);
    task.pending_owner = Some(ProcessFingerprint {
        pid: 0,
        start_time: Some(0),
    });
    let policy = task.catch_up.as_mut().unwrap();
    policy.next_original = Some(next);
    policy.pending_original = Some(old);
    policy.pending_catch_up = true;
    store.insert_legacy_job(&task);
    for _ in 0..2 {
        fixed_scheduler(store.clone(), dispatcher.clone(), now)
            .tick(now)
            .await
            .unwrap();
    }
    assert_eq!(dispatcher.seen.lock().unwrap().len(), 1);
    assert_eq!(store.list_executions().unwrap().len(), 1);
    assert_eq!(
        store.get_job("grid").unwrap().unwrap().next_run_at,
        Some(next)
    );
}

#[tokio::test]
async fn grid_grace_boundary_and_untrusted_anchor_are_fail_closed() {
    let slot = at("2026-11-03T09:00:00Z");
    for (delta, should_run) in [(60, true), (61, false)] {
        let store = Arc::new(MemoryCronStore::new());
        let dispatcher = Arc::new(RecordingDispatcher::default());
        store.insert_legacy_job(&opted_grid_job(
            "grid",
            ScheduleSpec::cron("0 9 * * *"),
            slot,
            CatchUpMode::Skip,
        ));
        fixed_scheduler(store.clone(), dispatcher.clone(), slot + delta)
            .tick(slot + delta)
            .await
            .unwrap();
        assert_eq!(
            dispatcher.seen.lock().unwrap().len(),
            usize::from(should_run)
        );
    }
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let mut task = opted_grid_job(
        "grid",
        ScheduleSpec::cron("0 9 * * *"),
        slot,
        CatchUpMode::Skip,
    );
    task.catch_up.as_mut().unwrap().next_original = Some(slot - 1);
    store.insert_legacy_job(&task);
    let report = fixed_scheduler(store, dispatcher.clone(), slot)
        .tick(slot)
        .await
        .unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("provenance"))
    );
    assert!(dispatcher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reserved_catch_up_is_recovered_before_a_new_valid_slot() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let old = at("2026-11-01T09:00:00Z");
    let now = at("2026-11-03T09:00:00Z");
    let mut task = opted_grid_job(
        "grid",
        ScheduleSpec::cron("0 9 * * *"),
        old,
        CatchUpMode::Once,
    );
    task.next_run_at = Some(now);
    task.pending_slot = Some(old);
    task.pending_owner = Some(ProcessFingerprint {
        pid: 0,
        start_time: Some(0),
    });
    let policy = task.catch_up.as_mut().unwrap();
    policy.next_original = Some(now);
    policy.pending_original = Some(old);
    policy.pending_catch_up = true;
    store.insert_legacy_job(&task);
    for _ in 0..3 {
        fixed_scheduler(store.clone(), dispatcher.clone(), now)
            .tick(now)
            .await
            .unwrap();
    }
    let seen = dispatcher.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].slot, old);
    assert_eq!(seen[1].slot, now);
}
