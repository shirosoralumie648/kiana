use super::*;

struct FileSnapshotStore {
    inner: super::super::super::store::FileCronStore,
    snapshot: std::path::PathBuf,
}
impl CronStore for FileSnapshotStore {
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
        if current.pending_slot.is_some()
            && job.pending_slot.is_none()
            && self
                .inner
                .list_executions()?
                .iter()
                .any(|e| e.slot == current.pending_slot.expect("slot") && e.settlement.is_some())
        {
            // No other writer is active in this test; copy the actual committed
            // record bytes at the boundary between the two store writes.
            for collection in ["jobs", "executions"] {
                for entry in
                    std::fs::read_dir(self.inner.root().join(collection)).expect("read dir")
                {
                    let entry = entry.expect("entry");
                    if entry.path().extension().is_some_and(|ext| ext == "json") {
                        std::fs::copy(
                            entry.path(),
                            self.snapshot.join(collection).join(entry.file_name()),
                        )
                        .expect("copy record");
                    }
                }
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

#[tokio::test]
async fn actual_file_boundary_reopens_with_history_and_settles_once() {
    use super::super::super::store::FileCronStore;
    let base = super::super::super::time::now_secs();
    let live_dir = tempfile::tempdir().expect("live");
    let snapshot_dir = tempfile::tempdir().expect("snapshot");
    drop(FileCronStore::new(snapshot_dir.path()).expect("initialize snapshot"));
    let source = Arc::new(FileSnapshotStore {
        inner: FileCronStore::new(live_dir.path()).expect("source"),
        snapshot: snapshot_dir.path().to_path_buf(),
    });
    let mut job = CronJob::new("hourly", "prompt", ScheduleSpec::duration("1h"));
    job.next_run_at = Some(base);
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
        .expect("run");
    let normal = source.get_job("hourly").expect("read").expect("job");
    let reopened = Arc::new(FileCronStore::new(snapshot_dir.path()).expect("reopen snapshot"));
    let pending = reopened.get_job("hourly").expect("read").expect("pending");
    let old_history = pending
        .schedule_history
        .clone()
        .expect("history before settlement");
    assert_eq!(pending.pending_slot, Some(base));
    assert!(
        reopened.list_executions().expect("executions")[0]
            .settlement
            .is_some()
    );
    let scheduler = runner(reopened.clone(), dispatcher.clone(), clock);
    let first = scheduler.tick(base).await.expect("recover");
    assert_eq!(first.notices.len(), 1);
    let recovered = reopened.get_job("hourly").expect("read").expect("job");
    assert_state(&normal, &recovered);
    let history = recovered.schedule_history.as_ref().expect("history");
    let normal_history = normal.schedule_history.as_ref().expect("normal history");
    assert_eq!(history.revisions.len(), old_history.revisions.len() + 1);
    assert_eq!(history.revisions.len(), normal_history.revisions.len());
    for ((before, after), normal_revision) in old_history
        .revisions
        .iter()
        .zip(&history.revisions)
        .zip(&normal_history.revisions)
    {
        assert_eq!(before.sequence, after.sequence);
        assert_eq!(before.job_version, after.job_version);
        assert_eq!(before.schedule, after.schedule);
        assert_eq!(before.enabled, after.enabled);
        assert_eq!(after.sequence, normal_revision.sequence);
        assert_eq!(after.job_version, normal_revision.job_version);
    }
    let last = history.revisions.last().expect("settlement revision");
    let normal_last = normal_history
        .revisions
        .last()
        .expect("normal settlement revision");
    assert_eq!(
        (
            last.sequence,
            last.job_version,
            last.enabled,
            last.status,
            last.first_slot
        ),
        (
            normal_last.sequence,
            normal_last.job_version,
            normal_last.enabled,
            normal_last.status,
            normal_last.first_slot
        )
    );
    assert!(
        scheduler
            .tick(base + 3600)
            .await
            .expect("next")
            .notices
            .is_empty()
    );
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn leap_day_terminal_snapshot_recovers_without_early_repeat() {
    let slot = super::super::super::time::parse_iso8601("2028-02-29T09:00:00Z").expect("slot");
    let next = super::super::super::time::parse_iso8601("2032-02-29T09:00:00Z").expect("next");
    let original = Arc::new(SnapshotStore::default());
    let mut job = CronJob::new("leap", "prompt", ScheduleSpec::cron("0 9 29 2 *"));
    job.next_run_at = Some(slot);
    job.grace_minutes = 5;
    original.save_job(&job).expect("save");
    let dispatcher = Arc::new(Dispatcher {
        result: Ok(DispatchOutcome::default()),
        calls: AtomicUsize::new(0),
    });
    let clock = Arc::new(AtomicI64::new(slot));
    let normal = runner(original.clone(), dispatcher.clone(), clock.clone());
    normal.tick(slot).await.expect("normal tick");
    let (pending, executions) = original
        .snapshot
        .lock()
        .expect("snapshot")
        .clone()
        .expect("terminal snapshot");
    let reopened = restored(&pending, &executions);
    let recovery_dispatcher = Arc::new(Dispatcher {
        result: Ok(DispatchOutcome::default()),
        calls: AtomicUsize::new(0),
    });
    let recovery = runner(reopened.clone(), recovery_dispatcher.clone(), clock.clone());
    recovery.tick(slot).await.expect("recover");
    let normal_job = original.get_job("leap").expect("get").expect("job");
    let recovered_job = reopened.get_job("leap").expect("get").expect("job");
    assert_state(&normal_job, &recovered_job);
    assert_eq!(recovered_job.next_run_at, Some(next));
    for later in [slot + 120, slot + 86_400] {
        clock.store(later, Ordering::SeqCst);
        assert!(
            normal
                .tick(later)
                .await
                .expect("normal later")
                .dispatched
                .is_empty()
        );
        assert!(
            recovery
                .tick(later)
                .await
                .expect("recovery later")
                .dispatched
                .is_empty()
        );
    }
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(recovery_dispatcher.calls.load(Ordering::SeqCst), 0);
}
