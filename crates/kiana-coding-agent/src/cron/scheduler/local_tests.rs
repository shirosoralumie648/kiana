use super::*;

#[tokio::test]
async fn local_offset_change_preserves_wall_slots_across_file_reopen() {
    use super::super::super::store::LocalScheduleV1;
    use std::sync::atomic::AtomicI32;

    for (old, new, due, next) in [
        (480, 420, "2026-01-05T00:30:00Z", "2026-01-05T01:30:00Z"),
        (420, 480, "2026-01-04T23:30:00Z", "2026-01-05T00:30:00Z"),
        // The same offset changes occur at a daylight-saving boundary.
        (-300, -240, "2026-03-08T11:30:00Z", "2026-03-08T12:30:00Z"),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileCronStore::new(dir.path()).expect("store");
        let new_due = at(due);
        let old_due = new_due + i64::from(new - old) * 60;
        let mut created = job("local", ScheduleSpec::cron("30 7,8 * * *"), old_due);
        created.timezone = "Local".to_string();
        created.grace_minutes = 0;
        created.local_schedule = Some(LocalScheduleV1 {
            version: 1,
            schedule: Some(created.schedule.clone()),
            offset_minutes: Some(old),
        });
        store.save_job_at(&created, old_due - 86_400).expect("save");
        drop(store);
        let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let clock = Arc::new(AtomicI64::new(new_due));
        let offset = Arc::new(AtomicI32::new(new));
        let clock_for_scheduler = clock.clone();
        let offset_for_scheduler = offset.clone();
        let scheduler = CronScheduler::new(
            store.clone(),
            ProcessFingerprint::current(),
            CronConfig::default(),
            dispatcher.clone(),
        )
        .with_clock(move || clock_for_scheduler.load(Ordering::SeqCst))
        .with_local_offset(move || {
            FixedOffset::from_minutes(offset_for_scheduler.load(Ordering::SeqCst))
        });
        if old_due < new_due {
            clock.store(old_due, Ordering::SeqCst);
            assert!(
                scheduler
                    .tick(old_due)
                    .await
                    .expect("old instant")
                    .dispatched
                    .is_empty()
            );
        }
        clock.store(new_due, Ordering::SeqCst);
        assert_eq!(
            scheduler.tick(new_due).await.expect("tick").dispatched,
            vec!["local"]
        );
        assert!(
            scheduler
                .tick(new_due)
                .await
                .expect("repeat")
                .dispatched
                .is_empty()
        );
        assert_eq!(
            store
                .get_job("local")
                .expect("get")
                .expect("job")
                .next_run_at,
            Some(at(next))
        );
        clock.store(at(next), Ordering::SeqCst);
        assert_eq!(
            scheduler.tick(at(next)).await.expect("next").dispatched,
            vec!["local"]
        );
        let seen = dispatcher.seen.lock().expect("seen");
        assert_eq!(
            seen.iter().map(|request| request.slot).collect::<Vec<_>>(),
            vec![new_due, at(next)]
        );
        assert_eq!(store.list_executions().expect("executions").len(), 2);
    }
}

#[tokio::test]
async fn legacy_local_without_offset_requires_review_but_fixed_offset_runs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileCronStore::new(dir.path()).expect("store");
    let due = at("2026-01-04T23:30:00Z");
    for (id, timezone) in [("legacy", "Local"), ("fixed", "+08:00")] {
        let mut created = job(id, ScheduleSpec::cron("30 7 * * 1"), due);
        created.timezone = timezone.to_string();
        created.grace_minutes = 0;
        store.save_job_at(&created, due - 86_400).expect("save");
    }
    drop(store);
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher,
    )
    .with_clock(move || due)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let report = scheduler.tick(due).await.expect("tick");
    assert_eq!(report.dispatched, vec!["fixed"]);
    assert!(
        report
            .skipped
            .iter()
            .any(|entry| entry.contains("legacy") && entry.contains("review"))
    );
    assert_eq!(
        store
            .get_job("legacy")
            .expect("get")
            .expect("job")
            .next_run_at,
        Some(due)
    );
    assert_eq!(store.list_executions().expect("executions").len(), 1);
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(scheduler.tick(due).await.expect("repeat").warnings.len(), 1);
    let reopened = Arc::new(FileCronStore::new(dir.path()).expect("reopen again"));
    let restarted = CronScheduler::new(
        reopened,
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || due)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    assert_eq!(
        restarted.tick(due).await.expect("restart").warnings.len(),
        1
    );
    let mut legacy = store.get_job("legacy").expect("get").expect("job");
    legacy.enabled = false;
    store.save_job_at(&legacy, due).expect("disable");
    let mut legacy = store.get_job("legacy").expect("get").expect("job");
    legacy.enabled = true;
    store.save_job_at(&legacy, due).expect("re-enable");
    let legacy = store.get_job("legacy").expect("get").expect("job");
    assert_eq!(legacy.local_schedule.as_ref().map(|s| s.version), Some(1));
    assert_eq!(
        legacy.next_run_at,
        legacy.compile().expect("compile").initial_next(due)
    );
}

#[tokio::test]
async fn pending_recovery_keeps_claimed_slot_and_then_translates_next() {
    use super::super::super::store::LocalScheduleV1;

    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileCronStore::new(dir.path()).expect("store");
    let due = at("2026-01-04T23:30:00Z");
    let mut pending = job(
        "pending-local",
        ScheduleSpec::cron("30 7,8 * * 1"),
        due + 3600,
    );
    pending.timezone = "Local".into();
    pending.grace_minutes = 0;
    pending.pending_slot = Some(due);
    pending.local_schedule = Some(LocalScheduleV1 {
        version: 1,
        schedule: Some(pending.schedule.clone()),
        offset_minutes: Some(480),
    });
    store.save_job_at(&pending, due - 60).expect("save");
    drop(store);
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let clock = Arc::new(AtomicI64::new(due));
    let clock_for_scheduler = clock.clone();
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || clock_for_scheduler.load(Ordering::SeqCst))
    .with_local_offset(|| FixedOffset::from_minutes(420));
    assert_eq!(
        scheduler.tick(due).await.expect("recover").dispatched,
        vec!["pending-local"]
    );
    let next = at("2026-01-05T01:30:00Z");
    clock.store(next, Ordering::SeqCst);
    assert_eq!(
        scheduler.tick(next).await.expect("next").dispatched,
        vec!["pending-local"]
    );
    assert_eq!(
        dispatcher
            .seen
            .lock()
            .expect("seen")
            .iter()
            .map(|r| r.slot)
            .collect::<Vec<_>>(),
        vec![due, next]
    );
    assert_eq!(store.list_executions().expect("ledger").len(), 2);
}

#[tokio::test]
async fn weekly_local_westward_shift_does_not_dispatch_old_instant() {
    use super::super::super::store::LocalScheduleV1;
    let dir = tempfile::tempdir().expect("tempdir");
    let old_due = at("2026-01-04T23:30:00Z");
    let new_due = at("2026-01-05T00:30:00Z");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut created = job("weekly", ScheduleSpec::cron("30 7 * * 1"), old_due);
    created.timezone = "Local".into();
    created.grace_minutes = 0;
    created.local_schedule = Some(LocalScheduleV1 {
        version: 1,
        schedule: Some(created.schedule.clone()),
        offset_minutes: Some(480),
    });
    store.save_job_at(&created, old_due - 86_400).expect("save");
    drop(store);
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let clock = Arc::new(AtomicI64::new(old_due));
    let clock_for_scheduler = clock.clone();
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || clock_for_scheduler.load(Ordering::SeqCst))
    .with_local_offset(|| FixedOffset::from_minutes(420));
    assert!(
        scheduler
            .tick(old_due)
            .await
            .expect("old instant")
            .dispatched
            .is_empty()
    );
    clock.store(new_due, Ordering::SeqCst);
    assert_eq!(
        scheduler
            .tick(new_due)
            .await
            .expect("new instant")
            .dispatched,
        vec!["weekly"]
    );
    assert!(
        scheduler
            .tick(new_due)
            .await
            .expect("repeat")
            .dispatched
            .is_empty()
    );
    assert_eq!(
        store
            .get_job("weekly")
            .expect("get")
            .expect("job")
            .next_run_at,
        Some(new_due + 7 * 86_400)
    );
    assert_eq!(store.list_executions().expect("ledger").len(), 1);
}

#[tokio::test]
async fn direct_schedule_edit_requires_review_instead_of_running_old_slot() {
    use super::super::super::store::LocalScheduleV1;
    let dir = tempfile::tempdir().expect("tempdir");
    let due = at("2026-01-04T23:30:00Z");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut created = job("edited", ScheduleSpec::cron("30 7 * * 1"), due);
    created.timezone = "Local".into();
    created.local_schedule = Some(LocalScheduleV1 {
        version: 1,
        schedule: Some(created.schedule.clone()),
        offset_minutes: Some(480),
    });
    store.save_job_at(&created, due - 60).expect("save");
    drop(store);
    let path = dir.path().join("jobs/edited.json");
    let text = std::fs::read_to_string(&path).expect("read job");
    // Change only the user configuration, leaving its saved snapshot intact.
    let edited = text.replacen("30 7 * * 1", "30 9 * * 1", 1);
    assert_ne!(text, edited);
    std::fs::write(&path, edited).expect("edit job");
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || due)
    .with_local_offset(|| FixedOffset::from_minutes(480));
    let report = scheduler.tick(due).await.expect("tick");
    assert_eq!(report.warnings.len(), 1);
    assert!(report.dispatched.is_empty());
    assert!(store.list_executions().expect("ledger").is_empty());
}

#[tokio::test]
async fn later_job_error_does_not_consume_local_review_warning() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-01-05T00:30:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(true),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: true,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: false,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    let mut legacy = job("a-local", ScheduleSpec::cron("30 7 * * 1"), now);
    legacy.timezone = "Local".into();
    store.save_job(&legacy).expect("save legacy");
    let mut expired = job("z-fails", ScheduleSpec::duration("1h"), now - 1000);
    expired.grace_minutes = 0;
    store.save_job(&expired).expect("save expired");
    let scheduler = CronScheduler::new(
        store,
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let error = scheduler
        .tick(now)
        .await
        .expect_err("later missed write fails");
    assert!(error.to_string().contains("a-local"));
    let reopened = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let restarted = CronScheduler::new(
        reopened,
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let report = restarted.tick(now).await.expect("restart");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("a-local"))
    );
}

#[tokio::test]
async fn earlier_job_error_does_not_hide_later_local_review_warning() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-01-05T00:30:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(true),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: true,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: false,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    let mut legacy = job("z-local", ScheduleSpec::cron("30 7 * * 1"), now);
    legacy.timezone = "Local".into();
    store.save_job(&legacy).expect("save legacy");
    let mut expired = job("a-fails", ScheduleSpec::duration("1h"), now - 1000);
    expired.grace_minutes = 0;
    store.save_job(&expired).expect("save expired");
    let scheduler = CronScheduler::new(
        store,
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let error = scheduler
        .tick(now)
        .await
        .expect_err("later missed write fails");
    assert!(error.to_string().contains("z-local"));
    let reopened = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let restarted = CronScheduler::new(
        reopened,
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let report = restarted.tick(now).await.expect("restart");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("z-local"))
    );
}

#[tokio::test]
async fn shifted_expired_slot_is_missed_and_existing_ledger_is_untouched() {
    use super::super::super::store::LocalScheduleV1;
    let dir = tempfile::tempdir().expect("tempdir");
    let shifted = at("2026-01-05T00:30:00Z");
    let now = shifted + 1;
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut created = job("daily", ScheduleSpec::cron("30 7 * * *"), shifted - 3600);
    created.timezone = "Local".into();
    created.grace_minutes = 0;
    created.local_schedule = Some(LocalScheduleV1 {
        version: 1,
        schedule: Some(created.schedule.clone()),
        offset_minutes: Some(480),
    });
    store.save_job_at(&created, shifted - 86_400).expect("save");
    let owner = ProcessFingerprint::current();
    let mut completed = CronExecution::claimed(
        "past-completed",
        &created,
        shifted - 86_400,
        owner.clone(),
        shifted - 86_400,
    );
    completed.status = ExecutionStatus::Completed;
    let mut missed = CronExecution::claimed(
        "past-missed",
        &created,
        shifted - 2 * 86_400,
        owner,
        shifted - 2 * 86_400,
    );
    missed.status = ExecutionStatus::Missed;
    store.save_execution(&completed).expect("save completed");
    store.save_execution(&missed).expect("save missed");
    drop(store);
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now)
    .with_local_offset(|| FixedOffset::from_minutes(420));
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.missed, vec!["daily"]);
    assert!(report.dispatched.is_empty());
    assert_eq!(
        store.get_execution("past-completed").expect("get"),
        Some(completed)
    );
    assert_eq!(
        store.get_execution("past-missed").expect("get"),
        Some(missed)
    );
    let executions = store.list_executions().expect("ledger");
    assert_eq!(executions.len(), 3);
    assert!(
        executions
            .iter()
            .any(|execution| execution.slot == shifted
                && execution.status == ExecutionStatus::Missed)
    );
}
