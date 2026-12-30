//! 关闭信号只属于本次调度循环。直接 tick 或共享同一账本的其他循环不受影响。

use super::*;
use tokio::sync::watch;

pub(super) fn requested(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow() || stop.has_changed().is_err()
}

pub(super) enum Reservation<'a> {
    Unstarted,
    Recorded(&'a CronExecution),
    Review,
}

/// 只排除本宿主明确退还的未派发记录。同一秒可能多次接手，时间戳不能证明执行顺序。
pub(super) fn reservation<'a>(
    executions: &'a [CronExecution],
    job: &CronJob,
    slot: i64,
    report: &mut TickReport,
) -> Reservation<'a> {
    let job_id = &job.id;
    let mut recorded = None;
    for entry in executions
        .iter()
        .filter(|e| e.job_id == job.id && e.slot == slot)
    {
        if entry.status == ExecutionStatus::Cancelled
            && entry.attempts == 0
            && entry.started_at.is_none()
            && entry.finished_at.is_some()
            && entry.outcome.is_none()
            && entry.reason.is_none()
            && entry.delivery.is_none()
            && entry.context_evidence.is_none()
            && entry
                .settlement
                .as_ref()
                .is_some_and(|evidence| evidence.is_undispatched(job.version))
            && entry
                .original_schedule
                .as_ref()
                .is_none_or(|origin| origin.version == 1 && origin.slot == slot)
        {
            continue;
        }
        let unclear_cancel = entry.status == ExecutionStatus::Cancelled
            && (entry.settlement.is_some() || entry.finished_at.is_none());
        if unclear_cancel || recorded.is_some() {
            report.warnings.push(format!(
                "{job_id}：槽位 {slot} 的执行记录不完整或冲突，已保留槽位，请复核。"
            ));
            report.skipped.push(job_id.to_owned());
            return Reservation::Review;
        }
        recorded = Some(entry);
    }
    recorded.map_or(Reservation::Unstarted, Reservation::Recorded)
}

impl<S: CronStore> CronScheduler<S> {
    pub(in crate::cron) fn for_loop(&self, shutdown: watch::Receiver<bool>) -> Self {
        Self {
            store: self.store.clone(),
            owner: self.owner.clone(),
            config: self.config.clone(),
            dispatcher: self.dispatcher.clone(),
            clock: self.clock.clone(),
            local_offset: self.local_offset.clone(),
            takeover: self.takeover,
            shutdown: Some(shutdown),
        }
    }

    pub(crate) fn with_takeover(mut self, takeover: bool) -> Self {
        self.takeover = takeover;
        self
    }

    pub(super) fn can_dispatch(&self, job: &CronJob, report: &mut TickReport) -> bool {
        if self.stopping() {
            return false;
        }
        if self.takeover
            && !job
                .workdir
                .as_deref()
                .is_some_and(|dir| std::path::Path::new(dir).is_absolute())
        {
            report.skipped.push(job.id.clone());
            report.warnings.push(format!(
                "{}：接手时无法确认原工作目录，暂不执行。请退出使用该账本的所有会话，从原目录重启，或在停用期间为任务指定绝对路径 workdir。", job.id
            ));
            return false;
        }
        true
    }

    pub(in crate::cron) fn stopping(&self) -> bool {
        self.shutdown.as_ref().is_some_and(requested)
    }

    /// 仅在还没调用 dispatcher 的这一条路径上，才知道本次执行没有副作用。
    /// 先标记未派发，再释放认领者。两次写入之间退出也能沿用 pending 恢复。
    pub(super) async fn return_undispatched(
        &self,
        job: &CronJob,
        execution: CronExecution,
        report: &mut TickReport,
    ) -> Result<(), CronStoreError> {
        let slot = execution.slot;
        let job_version = job.version;
        let finished = self.now();
        let cancelled = self
            .store
            .run_async(move |store| {
                store.update_execution(&execution.id, |current| {
                    if *current != execution
                        || current.delivery.is_some()
                        || current.context_evidence.is_some()
                    {
                        return None;
                    }
                    current.status = ExecutionStatus::Cancelled;
                    current.attempts = 0;
                    current.started_at = None;
                    current.finished_at = Some(finished);
                    current.settlement = Some(ExecutionSettlement::undispatched(job_version));
                    current.error = Some("scheduler stopped before dispatch".to_owned());
                    Some(())
                })
            })
            .await?;
        if cancelled.is_some() {
            self.release_pending_owner(&job.id, slot).await?;
        } else {
            report.warnings.push(format!(
                "{}: reservation changed before shutdown; review execution",
                job.id
            ));
        }
        report.skipped.push(job.id.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cron::schedule::ScheduleSpec;
    use crate::cron::scheduler::tests::{RecordingDispatcher, fixed_scheduler, job};
    use crate::cron::store::MemoryCronStore;
    use tokio::sync::Notify;

    #[derive(Default)]
    struct BlockFirst {
        entered: Notify,
        release: Notify,
    }

    #[async_trait]
    impl JobDispatcher for BlockFirst {
        async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
            assert_eq!(request.job.id, "first", "dispatched after shutdown");
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        }
    }

    #[tokio::test]
    async fn shutdown_during_first_dispatch_leaves_same_slot_second_job_unclaimed() {
        let now = now_secs();
        let store = Arc::new(MemoryCronStore::new());
        for id in ["first", "second"] {
            store
                .save_job(&job(id, ScheduleSpec::duration("1h"), now))
                .unwrap();
        }
        let before = store.get_job("second").unwrap().unwrap();
        let dispatcher = Arc::new(BlockFirst::default());
        let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
        let (stop, shutdown) = watch::channel(false);
        let run = crate::cron::run_cron_loop(
            Arc::new(scheduler),
            std::time::Duration::from_secs(3600),
            shutdown,
            |report| assert_eq!(report.unwrap().dispatched, ["first"]),
        );
        tokio::join!(run, async {
            dispatcher.entered.notified().await;
            stop.send(true).unwrap();
            dispatcher.release.notify_one();
        });
        assert_eq!(store.get_job("second").unwrap().unwrap(), before);
        let executions = store.list_executions().unwrap();
        assert_eq!(executions.len(), 1);
        assert_eq!(executions[0].job_id, "first");
        assert_eq!(executions[0].status, ExecutionStatus::Completed);
    }

    #[tokio::test]
    async fn shutdown_before_execution_releases_claim_and_next_tick_recovers_once() {
        let now = now_secs();
        let store = Arc::new(MemoryCronStore::new());
        let mut pending = job("reserved", ScheduleSpec::duration("1h"), now + 3600);
        pending.pending_owner = Some(ProcessFingerprint::current());
        pending.pending_slot = Some(now);
        store.insert_legacy_job(&pending);
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
        let (_stop, shutdown) = watch::channel(true);
        scheduler
            .for_loop(shutdown)
            .dispatch_claimed(&pending, now, now, &mut TickReport::default(), false)
            .await
            .unwrap();
        let released = store.get_job("reserved").unwrap().unwrap();
        assert_eq!(released.pending_slot, Some(now));
        assert!(released.pending_owner.is_none());
        assert!(store.list_executions().unwrap().is_empty());
        assert_eq!(scheduler.tick(now).await.unwrap().dispatched, ["reserved"]);
        assert!(scheduler.tick(now).await.unwrap().dispatched.is_empty());
        assert_eq!(dispatcher.seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn shutdown_after_execution_write_returns_only_undispatched_slot() {
        let now = now_secs();
        let store = Arc::new(MemoryCronStore::new());
        let mut pending = job("reserved", ScheduleSpec::duration("1h"), now + 3600);
        pending.pending_owner = Some(ProcessFingerprint::current());
        pending.pending_slot = Some(now);
        store.insert_legacy_job(&pending);
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
        let execution = scheduler
            .start_execution(&pending, now, now, "reserved-execution".into())
            .await
            .unwrap()
            .unwrap();
        scheduler
            .return_undispatched(&pending, execution, &mut TickReport::default())
            .await
            .unwrap();
        let returned = store.get_job("reserved").unwrap().unwrap();
        assert_eq!(returned.next_run_at, Some(now + 3600));
        assert_eq!(returned.pending_slot, Some(now));
        assert_eq!(returned.pending_owner, None);
        assert_eq!(
            store.list_executions().unwrap()[0].status,
            ExecutionStatus::Cancelled
        );
        assert_eq!(scheduler.tick(now).await.unwrap().dispatched, ["reserved"]);
        assert!(scheduler.tick(now).await.unwrap().dispatched.is_empty());
        assert_eq!(dispatcher.seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn takeover_only_dispatches_jobs_with_explicit_workdir() {
        let now = now_secs();
        let store = Arc::new(MemoryCronStore::new());
        let implicit = job("implicit", ScheduleSpec::duration("1h"), now);
        let mut explicit = job("explicit", ScheduleSpec::duration("1h"), now);
        explicit.workdir = Some(std::env::temp_dir().to_string_lossy().into_owned());
        store.insert_legacy_job(&implicit);
        store.insert_legacy_job(&explicit);
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let scheduler = fixed_scheduler(store.clone(), dispatcher, now).with_takeover(true);
        let report = scheduler.tick(now).await.unwrap();
        assert_eq!(report.dispatched, ["explicit"]);
        assert_eq!(report.skipped, ["implicit"]);
        assert!(report.warnings.iter().any(|text| text.contains("workdir")));
        assert_eq!(store.get_job("implicit").unwrap().unwrap(), implicit);
        assert_eq!(
            scheduler
                .with_takeover(false)
                .tick(now)
                .await
                .unwrap()
                .dispatched,
            ["implicit"]
        );
    }
}
