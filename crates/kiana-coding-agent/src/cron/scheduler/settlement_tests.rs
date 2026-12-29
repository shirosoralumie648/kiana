use super::super::schedule::ScheduleSpec;
use super::super::store::MemoryCronStore;
use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

#[derive(Default)]
struct SnapshotStore {
    inner: MemoryCronStore,
    snapshot: Mutex<Option<(CronJob, Vec<CronExecution>)>>,
}

impl CronStore for SnapshotStore {
    fn list_jobs(&self) -> Result<Vec<CronJob>, CronStoreError> {
        self.inner.list_jobs()
    }
    fn get_job(&self, id: &str) -> Result<Option<CronJob>, CronStoreError> {
        self.inner.get_job(id)
    }
    fn save_job(&self, job: &CronJob) -> Result<(), CronStoreError> {
        self.inner.save_job(job)
    }
    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        let current = self.inner.get_job(&job.id)?.expect("job");
        if current.pending_slot.is_some() && job.pending_slot.is_none() {
            let executions = self.inner.list_executions()?;
            if executions
                .iter()
                .any(|e| e.slot == current.pending_slot.unwrap() && e.settlement.is_some())
            {
                *self.snapshot.lock().expect("snapshot") = Some((current, executions));
            }
        }
        self.inner.compare_and_swap_job(expected, job)
    }
    fn supports_fenced_execution_start(&self) -> bool {
        true
    }
    fn start_execution_if_current(
        &self,
        job: &CronJob,
        execution: &CronExecution,
    ) -> Result<bool, CronStoreError> {
        self.inner.start_execution_if_current(job, execution)
    }
    fn save_execution(&self, execution: &CronExecution) -> Result<(), CronStoreError> {
        self.inner.save_execution(execution)
    }
    fn supports_atomic_execution_updates(&self) -> bool {
        true
    }
    fn update_execution<R, F>(&self, id: &str, update: F) -> Result<Option<R>, CronStoreError>
    where
        F: FnOnce(&mut CronExecution) -> Option<R>,
    {
        self.inner.update_execution(id, update)
    }
    fn get_execution(&self, id: &str) -> Result<Option<CronExecution>, CronStoreError> {
        self.inner.get_execution(id)
    }
    fn list_executions(&self) -> Result<Vec<CronExecution>, CronStoreError> {
        self.inner.list_executions()
    }
    fn claim_delivery(
        &self,
        id: &str,
        token: &str,
        now: i64,
    ) -> Result<Option<DeliveryRecord>, CronStoreError> {
        self.inner.claim_delivery(id, token, now)
    }
}

struct Dispatcher {
    result: Result<DispatchOutcome, String>,
    calls: AtomicUsize,
}
#[async_trait]
impl JobDispatcher for Dispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        self.dispatch_with_outcome(request).await.map(|_| ())
    }
    async fn dispatch_with_outcome(&self, _: DispatchRequest) -> Result<DispatchOutcome, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.clone()
    }
}
fn runner<S: CronStore>(
    store: Arc<S>,
    dispatcher: Arc<Dispatcher>,
    clock: Arc<AtomicI64>,
) -> CronScheduler<S> {
    CronScheduler::new(
        store,
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher,
    )
    .with_clock(move || clock.load(Ordering::SeqCst))
}
fn restored(job: &CronJob, executions: &[CronExecution]) -> Arc<MemoryCronStore> {
    let store = Arc::new(MemoryCronStore::new());
    store.insert_legacy_job(job);
    for execution in executions {
        store.save_execution(execution).expect("execution");
    }
    store
}
fn assert_state(left: &CronJob, right: &CronJob) {
    assert_eq!(
        (
            left.enabled,
            left.status,
            left.status_reason,
            left.run_count,
            left.consecutive_failures,
            left.last_run_at,
            left.next_run_at,
            left.pending_slot,
            left.stop_notified
        ),
        (
            right.enabled,
            right.status,
            right.status_reason,
            right.run_count,
            right.consecutive_failures,
            right.last_run_at,
            right.next_run_at,
            right.pending_slot,
            right.stop_notified
        )
    );
    assert_eq!(left.last_error, right.last_error);
}

#[tokio::test]
async fn terminal_snapshot_recovers_same_settlement_as_normal_dispatch() {
    let base = super::super::time::now_secs();
    for case in 0..4 {
        let original = Arc::new(SnapshotStore::default());
        let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
        job.next_run_at = Some(base);
        job.grace_minutes = 5;
        if case == 1 {
            job.max_runs = Some(1);
        }
        original.save_job(&job).expect("save");
        let result = if case == 2 {
            Err("failed".to_string())
        } else {
            Ok(DispatchOutcome {
                skipped: case == 0,
                finish: case == 0,
                reason: None,
            })
        };
        let dispatch = Arc::new(Dispatcher {
            result: result.clone(),
            calls: AtomicUsize::new(0),
        });
        let clock = Arc::new(AtomicI64::new(base));
        let scheduler = runner(original.clone(), dispatch.clone(), clock.clone());
        let rounds = if case == 2 { 3 } else { 1 };
        for i in 0..rounds {
            let time = base + i * 3600;
            clock.store(time, Ordering::SeqCst);
            scheduler.tick(time).await.expect("normal tick");
        }
        let (pending, executions) = original
            .snapshot
            .lock()
            .expect("snapshot")
            .clone()
            .expect("terminal snapshot");
        let resumed = restored(&pending, &executions);
        let resumed_dispatch = Arc::new(Dispatcher {
            result,
            calls: AtomicUsize::new(0),
        });
        let resume_scheduler = runner(resumed.clone(), resumed_dispatch.clone(), clock.clone());
        let time = base + (rounds - 1) * 3600;
        let report = resume_scheduler.tick(time).await.expect("recover");
        assert_eq!(report.dispatched.len(), 0);
        let normal_job = original.get_job("hourly").expect("get").expect("job");
        let recovered_job = resumed.get_job("hourly").expect("get").expect("job");
        assert_state(&normal_job, &recovered_job);
        let repeat = resume_scheduler.tick(time).await.expect("repeat");
        assert!(repeat.notices.is_empty());
        assert_state(
            &normal_job,
            &resumed.get_job("hourly").expect("get").expect("job"),
        );
        clock.store(time + 3600, Ordering::SeqCst);
        let before = dispatch.calls.load(Ordering::SeqCst);
        scheduler.tick(time + 3600).await.expect("normal next");
        resume_scheduler
            .tick(time + 3600)
            .await
            .expect("recovered next");
        assert_eq!(
            dispatch.calls.load(Ordering::SeqCst) - before,
            resumed_dispatch.calls.load(Ordering::SeqCst)
        );
        assert_eq!(
            resumed_dispatch.calls.load(Ordering::SeqCst),
            usize::from(case == 3)
        );
        assert!(report.notices.len() <= 1);
    }
}

#[tokio::test]
async fn changed_job_version_and_unknown_evidence_never_apply_old_decision() {
    let base = super::super::time::now_secs();
    for mode in 0..5 {
        let original = Arc::new(SnapshotStore::default());
        let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
        job.next_run_at = Some(base);
        job.grace_minutes = 5;
        original.save_job(&job).expect("save");
        let clock = Arc::new(AtomicI64::new(base));
        let dispatch = Arc::new(Dispatcher {
            result: Ok(DispatchOutcome {
                finish: true,
                ..DispatchOutcome::default()
            }),
            calls: AtomicUsize::new(0),
        });
        runner(original.clone(), dispatch, clock.clone())
            .tick(base)
            .await
            .expect("tick");
        let (pending, mut executions) = original
            .snapshot
            .lock()
            .expect("snapshot")
            .clone()
            .expect("snapshot");
        if mode == 3 {
            executions
                .last_mut()
                .expect("execution")
                .settlement
                .as_mut()
                .expect("settlement")
                .version = Some(2);
        }
        let resumed = restored(&pending, &executions);
        if mode < 3 {
            let mut changed = resumed.get_job("hourly").expect("get").expect("job");
            match mode {
                0 => {
                    changed.enabled = false;
                    changed.status = CronJobStatus::Paused;
                    changed.status_reason = Some(CronJobReason::UserPaused);
                }
                1 => {
                    changed.next_run_at = Some(base + 7200);
                }
                2 => {
                    changed.enabled = false;
                    resumed.save_job(&changed).expect("pause");
                    changed = resumed.get_job("hourly").expect("get").expect("job");
                    changed.enabled = true;
                }
                _ => unreachable!(),
            }
            resumed.save_job(&changed).expect("user change");
        }
        if mode == 4 {
            let mut changed = resumed.get_job("hourly").expect("get").expect("job");
            changed.enabled = false;
            resumed.save_job(&changed).expect("pause before reschedule");
            changed = resumed.get_job("hourly").expect("get").expect("job");
            changed.enabled = true;
            resumed
                .save_job(&changed)
                .expect("resume before reschedule");
            changed = resumed.get_job("hourly").expect("get").expect("job");
            changed.schedule = ScheduleSpec::duration("2h");
            resumed.save_job(&changed).expect("reschedule");
        }
        let dispatcher = Arc::new(Dispatcher {
            result: Ok(DispatchOutcome::default()),
            calls: AtomicUsize::new(0),
        });
        let report = runner(resumed.clone(), dispatcher.clone(), clock)
            .tick(base)
            .await
            .expect("recover");
        let actual = resumed.get_job("hourly").expect("get").expect("job");
        assert_ne!(actual.status_reason, Some(CronJobReason::ScriptFinished));
        assert_eq!(actual.run_count, 0);
        if mode == 0 {
            assert!(!actual.enabled);
        }
        if mode == 1 {
            assert_eq!(actual.next_run_at, Some(base + 7200));
        }
        assert!(report.notices.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn file_store_reopen_recovers_terminal_snapshot_without_replay() {
    use super::super::store::FileCronStore;
    let base = super::super::time::now_secs();
    let source = Arc::new(SnapshotStore::default());
    let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
    job.next_run_at = Some(base);
    job.grace_minutes = 5;
    source.save_job(&job).expect("save");
    let dispatcher = Arc::new(Dispatcher {
        result: Ok(DispatchOutcome {
            finish: true,
            ..DispatchOutcome::default()
        }),
        calls: AtomicUsize::new(0),
    });
    let clock = Arc::new(AtomicI64::new(base));
    runner(source.clone(), dispatcher.clone(), clock.clone())
        .tick(base)
        .await
        .expect("tick");
    let (pending, executions) = source
        .snapshot
        .lock()
        .expect("snapshot")
        .clone()
        .expect("snapshot");
    let dir = tempfile::tempdir().expect("dir");
    let file = FileCronStore::new(dir.path()).expect("file store");
    file.save_job(&pending).expect("job");
    for execution in &executions {
        file.save_execution(execution).expect("execution");
    }
    drop(file);
    let reopened = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let report = runner(reopened.clone(), dispatcher.clone(), clock)
        .tick(base)
        .await
        .expect("recover");
    let actual = reopened.get_job("hourly").expect("read").expect("job");
    assert_eq!(actual.status_reason, Some(CronJobReason::ScriptFinished));
    assert_eq!(actual.run_count, 1);
    assert_eq!(report.notices.len(), 1);
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    drop(reopened);
    let reopened = FileCronStore::new(dir.path()).expect("second reopen");
    assert_eq!(
        reopened
            .get_job("hourly")
            .expect("read")
            .expect("job")
            .run_count,
        1
    );
}

#[tokio::test]
async fn pending_settlement_precedes_deadline_check_after_late_restart() {
    let base = super::super::time::now_secs();
    let source = Arc::new(SnapshotStore::default());
    let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
    job.next_run_at = Some(base);
    job.deadline = Some(base + 60);
    source.save_job(&job).expect("save");
    let dispatcher = Arc::new(Dispatcher {
        result: Ok(DispatchOutcome::default()),
        calls: AtomicUsize::new(0),
    });
    let clock = Arc::new(AtomicI64::new(base));
    runner(source.clone(), dispatcher.clone(), clock.clone())
        .tick(base)
        .await
        .expect("tick");
    let (pending, executions) = source
        .snapshot
        .lock()
        .expect("snapshot")
        .clone()
        .expect("snapshot");
    let resumed = restored(&pending, &executions);
    clock.store(base + 120, Ordering::SeqCst);
    let scheduler = runner(resumed.clone(), dispatcher, clock);
    scheduler.tick(base + 120).await.expect("recover");
    let recovered = resumed.get_job("hourly").expect("read").expect("job");
    assert_eq!(recovered.run_count, 1);
    assert!(recovered.enabled);
    scheduler.tick(base + 120).await.expect("enforce deadline");
    let stopped = resumed.get_job("hourly").expect("read").expect("job");
    assert_eq!(stopped.status_reason, Some(CronJobReason::DeadlineReached));
    assert_eq!(stopped.run_count, 1);
}

#[tokio::test]
async fn unknown_and_incomplete_evidence_remain_pending_across_restarts() {
    let base = super::super::time::now_secs();
    for mode in 0..7 {
        let source = Arc::new(SnapshotStore::default());
        let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
        job.next_run_at = Some(base);
        source.save_job(&job).expect("save");
        let dispatch = Arc::new(Dispatcher {
            result: Ok(DispatchOutcome {
                finish: true,
                ..DispatchOutcome::default()
            }),
            calls: AtomicUsize::new(0),
        });
        let clock = Arc::new(AtomicI64::new(base));
        runner(source.clone(), dispatch, clock.clone())
            .tick(base)
            .await
            .expect("run");
        let (pending, mut executions) = source
            .snapshot
            .lock()
            .expect("snapshot")
            .clone()
            .expect("snapshot");
        let execution = executions.last_mut().expect("execution");
        match mode {
            0 => execution.settlement.as_mut().expect("evidence").version = Some(2),
            1 => execution.settlement.as_mut().expect("evidence").finish = None,
            2 => execution.finished_at = None,
            3 => execution.outcome = None,
            4 => execution.settlement = None,
            5 => execution.settlement.as_mut().expect("evidence").finish = None,
            6 => {}
            _ => unreachable!(),
        }
        let dir = tempfile::tempdir().expect("dir");
        let file = super::super::store::FileCronStore::new(dir.path()).expect("store");
        file.save_job(&pending).expect("job");
        if mode >= 5 {
            let mut edited = file.get_job("hourly").expect("read").expect("job");
            edited.prompt = "changed while pending".to_string();
            file.save_job(&edited).expect("edit");
        }
        for execution in &executions {
            file.save_execution(execution).expect("execution");
        }
        drop(file);
        let dispatcher = Arc::new(Dispatcher {
            result: Ok(DispatchOutcome::default()),
            calls: AtomicUsize::new(0),
        });
        for offset in [0, 3600, 7200] {
            clock.store(base + offset, Ordering::SeqCst);
            let store =
                Arc::new(super::super::store::FileCronStore::new(dir.path()).expect("reopen"));
            let report = runner(store.clone(), dispatcher.clone(), clock.clone())
                .tick(base + offset)
                .await
                .expect("tick");
            assert!(!report.warnings.is_empty());
            assert_eq!(
                store
                    .get_job("hourly")
                    .expect("read")
                    .expect("job")
                    .pending_slot,
                Some(base)
            );
            assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        }
    }
}

#[tokio::test]
async fn pending_without_execution_cannot_dispatch_after_stop_condition() {
    let base = super::super::time::now_secs();
    for deadline_case in [true, false] {
        let store = Arc::new(MemoryCronStore::new());
        let mut job = CronJob::new("pending", "prompt", ScheduleSpec::duration("1h"));
        job.next_run_at = Some(base + 3600);
        job.pending_slot = Some(base);
        job.pending_owner = Some(ProcessFingerprint::for_pid(u32::MAX));
        job.grace_minutes = 60;
        if deadline_case {
            job.deadline = Some(base + 1);
        } else {
            job.max_runs = Some(1);
            job.run_count = 1;
        }
        store.insert_legacy_job(&job);
        let dispatcher = Arc::new(Dispatcher {
            result: Ok(DispatchOutcome::default()),
            calls: AtomicUsize::new(0),
        });
        let clock = Arc::new(AtomicI64::new(base + 2));
        let report = runner(store.clone(), dispatcher.clone(), clock)
            .tick(base + 2)
            .await
            .expect("tick");
        assert!(report.dispatched.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        let stopped = store.get_job("pending").expect("get").expect("job");
        assert!(!stopped.enabled);
        assert_eq!(
            stopped.status_reason,
            Some(if deadline_case {
                CronJobReason::DeadlineReached
            } else {
                CronJobReason::MaxRunsReached
            })
        );
    }
}

#[tokio::test]
async fn terminal_local_job_settles_when_current_offset_unavailable() {
    use super::super::store::LocalScheduleV1;
    let base = super::super::time::now_secs();
    let source = Arc::new(SnapshotStore::default());
    let mut job = CronJob::new("local", "prompt", ScheduleSpec::cron("0 * * * *"));
    job.timezone = "Local".to_string();
    job.next_run_at = Some(base);
    job.local_schedule = Some(LocalScheduleV1 {
        version: 1,
        schedule: Some(job.schedule.clone()),
        offset_minutes: Some(0),
    });
    source.save_job(&job).expect("save");
    let dispatcher = Arc::new(Dispatcher {
        result: Ok(DispatchOutcome {
            finish: true,
            ..DispatchOutcome::default()
        }),
        calls: AtomicUsize::new(0),
    });
    let clock = Arc::new(AtomicI64::new(base));
    runner(source.clone(), dispatcher.clone(), clock.clone())
        .with_local_offset(|| Some(FixedOffset::utc()))
        .tick(base)
        .await
        .expect("run");
    let (pending, executions) = source
        .snapshot
        .lock()
        .expect("snapshot")
        .clone()
        .expect("snapshot");
    let restored = restored(&pending, &executions);
    let report = runner(restored.clone(), dispatcher, clock)
        .with_local_offset(|| None)
        .tick(base)
        .await
        .expect("recover");
    let job = restored.get_job("local").expect("get").expect("job");
    assert_eq!(job.status_reason, Some(CronJobReason::ScriptFinished));
    assert_eq!(job.run_count, 1);
    assert_eq!(report.notices.len(), 1);
}

#[path = "settlement_file_tests.rs"]
mod settlement_file_tests;
