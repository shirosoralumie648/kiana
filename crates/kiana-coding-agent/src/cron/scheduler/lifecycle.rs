//! 任务生命周期：派发开始/结束、停止条件、连续失败暂停和旧停用任务归类。

use super::*;

/// 连续失败达到这个次数后自动暂停。
pub(super) const MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// 脚本跳过且没有给出原因时的默认原因。
const DEFAULT_SKIP_REASON: &str = "已检查，无变化";

impl<S: CronStore> CronScheduler<S> {
    /// 创建 execution，并保存 Claimed → Running 两次状态。
    pub(super) async fn start_execution(
        &self,
        job: &CronJob,
        slot: i64,
        now: i64,
        execution_id: String,
    ) -> Result<Option<CronExecution>, CronError> {
        let execution = CronExecution::claimed(execution_id, job, slot, self.owner.clone(), now);
        let job = job.clone();
        let start_time = self.now();
        let execution = self
            .store
            .run_async(move |store| {
                if !store.start_execution_if_current(&job, &execution)? {
                    return Ok(None);
                }
                let id = execution.id.clone();
                store.update_execution(&id, |current| {
                    if current.status == ExecutionStatus::Claimed
                        && current.owner == execution.owner
                    {
                        current.status = ExecutionStatus::Running;
                        current.started_at = Some(start_time);
                        current.attempts = 1;
                    }
                    Some(current.clone())
                })
            })
            .await?;
        Ok(execution)
    }

    /// 结算一次派发：写 execution，更新失败计数、状态原因和结束条件，再 CAS 回 job。
    pub(super) async fn finish_dispatch(
        &self,
        job: &CronJob,
        mut execution: CronExecution,
        now: i64,
        result: Result<DispatchOutcome, String>,
        report: &mut TickReport,
    ) -> Result<(), CronError> {
        let finished_at = self.now();
        let mut updated = job.clone();
        updated.pending_slot = None;
        updated.pending_owner = None;
        updated.last_run_at = Some(now);
        updated.run_count = job.run_count.saturating_add(1);
        updated.stop_notified = false;
        let mut notice = None;

        let dispatch_failed = result.is_err();
        match result {
            Ok(outcome) => {
                let skipped = outcome.skipped;
                let finish = outcome.finish;
                let reason = outcome.reason;
                execution.status = ExecutionStatus::Completed;
                execution.outcome = Some(if skipped {
                    ExecutionOutcome::SkippedNoChange
                } else {
                    ExecutionOutcome::ModelTurn
                });
                execution.reason = if skipped {
                    Some(reason.unwrap_or_else(|| DEFAULT_SKIP_REASON.to_string()))
                } else {
                    reason
                };
                updated.consecutive_failures = 0;
                updated.last_error = None;
                updated.status = CronJobStatus::Active;
                updated.status_reason = None;
                if finish {
                    stop_job(
                        &mut updated,
                        CronJobStatus::Finished,
                        CronJobReason::ScriptFinished,
                        &mut notice,
                    );
                } else {
                    apply_stop_conditions(&mut updated, finished_at, &mut notice);
                }
            }
            Err(error) => {
                execution.status = ExecutionStatus::Failed;
                execution.error = Some(error.clone());
                updated.consecutive_failures = job.consecutive_failures.saturating_add(1);
                updated.last_error = Some(error);
                updated.status = CronJobStatus::Failed;
                updated.status_reason = Some(CronJobReason::ScriptFailed);
                if updated.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                    stop_job(
                        &mut updated,
                        CronJobStatus::Paused,
                        CronJobReason::ConsecutiveFailures,
                        &mut notice,
                    );
                } else {
                    apply_stop_conditions(&mut updated, finished_at, &mut notice);
                }
            }
        }
        execution.finished_at = Some(finished_at);
        let id = execution.id.clone();
        let owner = execution.owner.clone();
        let committed = self
            .store
            .run_async(move |store| {
                store.update_execution(&id, |current| {
                    if current.status != ExecutionStatus::Running || current.owner != owner {
                        return None;
                    }
                    current.status = execution.status;
                    current.outcome = execution.outcome;
                    current.reason = execution.reason;
                    current.error = execution.error;
                    current.finished_at = execution.finished_at;
                    Some(())
                })
            })
            .await?;
        if committed.is_none() {
            report.skipped.push(job.id.clone());
            return Ok(());
        }

        if dispatch_failed {
            report.failed.push(job.id.clone());
        }

        let one_shot = job
            .compile()
            .map(|compiled| compiled.is_one_shot())
            .unwrap_or(false);
        if one_shot && updated.enabled {
            updated.enabled = false;
            if updated.status == CronJobStatus::Active {
                updated.status = CronJobStatus::Finished;
                updated.status_reason = Some(CronJobReason::OneShotCompleted);
            } else if updated.status == CronJobStatus::Failed {
                updated.status_reason = Some(CronJobReason::ScriptFailed);
            }
            updated.stop_notified = true;
        }
        if self.compare_and_swap_job(updated).await?.is_some()
            && let Some(notice) = notice
        {
            report.notices.push(notice);
        }
        Ok(())
    }

    /// 派发前检查 `deadline` / `max_runs`；已到条件则停用并返回 `true`。
    pub(super) async fn enforce_stop_conditions(
        &self,
        job: &CronJob,
        now: i64,
        report: &mut TickReport,
    ) -> Result<bool, CronError> {
        let reason = if job.deadline.is_some_and(|deadline| now >= deadline) {
            Some(CronJobReason::DeadlineReached)
        } else if job
            .max_runs
            .is_some_and(|max_runs| job.run_count >= max_runs)
        {
            Some(CronJobReason::MaxRunsReached)
        } else {
            None
        };
        let Some(reason) = reason else {
            return Ok(false);
        };
        let mut updated = job.clone();
        updated.stop_notified = false;
        let mut notice = None;
        stop_job(&mut updated, CronJobStatus::Finished, reason, &mut notice);
        if self.compare_and_swap_job(updated).await?.is_some() {
            if let Some(notice) = notice {
                report.notices.push(notice);
            }
        } else {
            report.skipped.push(job.id.clone());
        }
        Ok(true)
    }

    /// 给旧记录或手动停用的任务补上状态和原因；不发通知。
    pub(super) async fn classify_disabled_job(&self, job: &CronJob) -> Result<(), CronError> {
        if job.status != CronJobStatus::Active && job.status_reason.is_some() {
            if job.stop_notified {
                return Ok(());
            }
            let mut updated = job.clone();
            updated.stop_notified = true;
            let _updated = self.compare_and_swap_job(updated).await?;
            return Ok(());
        }
        let one_shot_completed = job
            .compile()
            .map(|compiled| compiled.is_one_shot())
            .unwrap_or(false)
            && job.last_run_at.is_some();
        let (status, reason) = if one_shot_completed {
            (CronJobStatus::Finished, CronJobReason::OneShotCompleted)
        } else {
            (CronJobStatus::Paused, CronJobReason::UserPaused)
        };
        if job.status == status && job.status_reason == Some(reason) && job.stop_notified {
            return Ok(());
        }
        let mut updated = job.clone();
        updated.status = status;
        updated.status_reason = Some(reason);
        updated.stop_notified = true;
        let _updated = self.compare_and_swap_job(updated).await?;
        Ok(())
    }
}

fn stop_job(
    job: &mut CronJob,
    status: CronJobStatus,
    reason: CronJobReason,
    notice: &mut Option<JobNotice>,
) {
    job.enabled = false;
    job.status = status;
    job.status_reason = Some(reason);
    job.next_run_at = None;
    job.pending_slot = None;
    job.pending_owner = None;
    if !job.stop_notified {
        *notice = Some(JobNotice::new(job.id.clone(), reason, None));
        job.stop_notified = true;
    }
}

fn apply_stop_conditions(job: &mut CronJob, now: i64, notice: &mut Option<JobNotice>) {
    if job.deadline.is_some_and(|deadline| now >= deadline) {
        stop_job(
            job,
            CronJobStatus::Finished,
            CronJobReason::DeadlineReached,
            notice,
        );
    } else if job
        .max_runs
        .is_some_and(|max_runs| job.run_count >= max_runs)
    {
        stop_job(
            job,
            CronJobStatus::Finished,
            CronJobReason::MaxRunsReached,
            notice,
        );
    }
}

/// 一次性任务在 pending 恢复时按已有 execution 终态得到状态与原因。
pub(super) fn one_shot_terminal_state(status: ExecutionStatus) -> (CronJobStatus, CronJobReason) {
    match status {
        ExecutionStatus::Completed => (CronJobStatus::Finished, CronJobReason::OneShotCompleted),
        ExecutionStatus::Failed => (CronJobStatus::Failed, CronJobReason::ScriptFailed),
        ExecutionStatus::Missed => (CronJobStatus::Finished, CronJobReason::Missed),
        ExecutionStatus::Unknown => (CronJobStatus::Failed, CronJobReason::Unknown),
        ExecutionStatus::Cancelled => (CronJobStatus::Finished, CronJobReason::Cancelled),
        ExecutionStatus::Claimed | ExecutionStatus::Running => {
            (CronJobStatus::Failed, CronJobReason::Unknown)
        }
    }
}
