//! 无人值守 cron 调度器：tick、pending 槽位恢复、execution 账本与 delivery。
//!
//! 设计参照：
//! - `reference_project/deer-flow/backend/packages/harness/deerflow/persistence/scheduled_tasks/sql.py`
//!   的“先推进 next_run_at，再 claim/launch”顺序、lease/owner 存活判断；
//! - `reference_project/deer-flow/backend/packages/harness/deerflow/persistence/scheduled_task_runs/finalization.py`
//!   的终态推进；
//! - `reference_project/ClaudeCode/src/utils/cronScheduler.ts` 的启动追赶与 missed 记录；
//! - `reference_project/cline/sdk/packages/core/src/cron/runner/cron-runner.ts` 的
//!   claim token / 终态只结算一次。
//!
//! # tick 的顺序（不可交换）
//!
//! 1. 扫描 active execution：owner 指纹已死 → `unknown`（delivery 若已 claim 也标 unknown，
//!    **永不重试**）；
//! 2. 对每个 job：
//!    - `pending_slot` 存在：查同 `(job_id, slot)` 的 execution。
//!      - 有 active execution 且 owner 存活 → 跳过（别的进程在跑）；
//!      - 有 active execution 且 owner 已死 → unknown，清 pending、推进调度，**不重派**；
//!      - 有任何终态 execution → 清 pending、推进调度（崩溃在 dispatch 之后、清 pending 之前）；
//!      - 没有任何 execution（崩在持久化 pending 之后、写 execution 之前）→ 在 grace 内
//!        claim 并 dispatch **恰好一次**，超过 grace 记 `missed`；
//!    - 没有 pending 且 `next_run_at <= now`：
//!      - 超过 `next_run_at + grace_minutes` → `missed`；
//!      - 否则先 CAS 写入 `next_run_at`（已推进）与 `pending_slot`，再写 execution 并 dispatch。
//!
//! `grace_minutes` 是「最晚允许启动」余量，不是只限制扫描时刻：每次认领（写 `pending_slot`
//! 或恢复 pending）前都会重新读取时钟，排在慢任务后面导致启动时已超 grace 的槽位同样记
//! `missed`，并在 execution 的 `error` 里区分 `at scan`（扫描时已过期）与 `after queueing`
//! （扫描时未过期、排队后超过截止时间）。已认领开始执行的任务不因运行跨线被中止。
//!
//! # catch-up
//!
//! 恢复时若推进后的时间仍落在过去，下一次时间取 `now + clamp(半周期, 120s, 2h)`，
//! 避免停机很久后连续补跑。
//!
//! # delivery
//!
//! [`CronScheduler::claim_delivery`] 委托 store 的原子 claim；每行最多一次。claim 后若
//! owner 死亡，`recover_orphaned_executions` 把 execution 标为 `unknown` 并设置
//! `delivery.unknown = true`，之后 `mark_delivered` 拒绝执行。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::schedule::CompiledSchedule;
use super::store::{
    CronError, CronExecution, CronJob, CronJobReason, CronJobStatus, CronStore, CronStoreError,
    DeliveryRecord, DispatchOutcome, ExecutionOutcome, ExecutionSettlement, ExecutionStatus,
    JobNotice, ProcessFingerprint,
};
use super::time::{FixedOffset, now_secs};

mod lifecycle;
mod local;
mod maintenance;

/// missed 原因：扫描时已超宽限，或扫描时尚在宽限内、排队等待后被拖过截止时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissedReason {
    AtScan,
    AfterQueueing,
}

impl MissedReason {
    fn message(self, job: &CronJob, slot: i64, now: i64) -> String {
        match self {
            Self::AtScan => format!(
                "next_run_at exceeded grace at scan (late by {}s, grace {}s)",
                now.saturating_sub(slot),
                job.grace_minutes.saturating_mul(60)
            ),
            Self::AfterQueueing => format!(
                "next_run_at exceeded grace after queueing (late by {}s, grace {}s)",
                now.saturating_sub(slot),
                job.grace_minutes.saturating_mul(60)
            ),
        }
    }
}

/// catch-up 半周期下限（秒）。
pub const CATCH_UP_MIN_SECS: u64 = 120;
/// catch-up 半周期上限（秒）。
pub const CATCH_UP_MAX_SECS: u64 = 7_200;

/// 调度器配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronConfig {
    /// 受管脚本目录；设置了 `script` 的 job 只能是该目录内的相对路径。
    pub managed_script_dir: Option<PathBuf>,
    /// catch-up 下限。
    pub catch_up_min_secs: u64,
    /// catch-up 上限。
    pub catch_up_max_secs: u64,
}

impl Default for CronConfig {
    fn default() -> Self {
        Self {
            managed_script_dir: None,
            catch_up_min_secs: CATCH_UP_MIN_SECS,
            catch_up_max_secs: CATCH_UP_MAX_SECS,
        }
    }
}

/// 交给 agent 的一次调度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchRequest {
    /// job 快照（含 prompt/skills/model/script/context_from/workdir/timezone）。
    pub job: CronJob,
    /// 计划槽位。
    pub slot: i64,
    /// 对应的 execution id。
    pub execution_id: String,
}

/// 执行器契约；生产实现把请求交给 AgentSession，测试用记录替身。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait JobDispatcher: Send + Sync {
    /// 执行一次；`Err` 会写进 execution 的 `error` 并标 `failed`。
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String>;

    /// 与 [`Self::dispatch`] 相同，但可返回脚本的跳过/结束结果。
    ///
    /// 默认实现把 [`Self::dispatch`] 的结果当作普通模型回合，兼容只实现
    /// `dispatch` 的测试或自定义执行器。
    async fn dispatch_with_outcome(
        &self,
        request: DispatchRequest,
    ) -> Result<DispatchOutcome, String> {
        self.dispatch(request)
            .await
            .map(|()| DispatchOutcome::default())
    }
}

/// 一次 tick 的摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TickReport {
    /// 首次初始化 `next_run_at` 的 job。
    pub initialized: Vec<String>,
    /// 实际 dispatch 的 job（含 pending 恢复）。
    pub dispatched: Vec<String>,
    /// 从 pending_slot 恢复的 job。
    pub recovered: Vec<String>,
    /// 因 owner 死亡标 unknown 的 execution id。
    pub unknown: Vec<String>,
    /// 超过 grace 记 missed 的 job。
    pub missed: Vec<String>,
    /// dispatch 失败的 job。
    pub failed: Vec<String>,
    /// 因并发竞争/其他 owner 持有而跳过的 job。
    pub skipped: Vec<String>,
    /// 需要用户处理的调度警告。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// 本次 tick 需要发给用户的通知（停止、自动暂停等，已按任务去重）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<JobNotice>,
}

/// cron 调度器。
pub struct CronScheduler<S: CronStore> {
    store: Arc<S>,
    owner: ProcessFingerprint,
    config: CronConfig,
    dispatcher: Arc<dyn JobDispatcher>,
    counter: AtomicU64,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    local_offset: Arc<dyn Fn() -> Option<FixedOffset> + Send + Sync>,
}

impl<S: CronStore> CronScheduler<S> {
    /// 构造；`owner` 通常是 [`ProcessFingerprint::current`]。
    pub fn new(
        store: Arc<S>,
        owner: ProcessFingerprint,
        config: CronConfig,
        dispatcher: Arc<dyn JobDispatcher>,
    ) -> Self {
        Self {
            store,
            owner,
            config,
            dispatcher,
            counter: AtomicU64::new(0),
            clock: Arc::new(now_secs),
            local_offset: Arc::new(|| FixedOffset::parse("Local")),
        }
    }

    /// 替换读取当前 epoch 秒的时钟（测试用可控时钟）。
    #[must_use]
    pub fn with_clock<F>(mut self, clock: F) -> Self
    where
        F: Fn() -> i64 + Send + Sync + 'static,
    {
        self.clock = Arc::new(clock);
        self
    }

    #[cfg(test)]
    fn with_local_offset<F>(mut self, offset: F) -> Self
    where
        F: Fn() -> Option<FixedOffset> + Send + Sync + 'static,
    {
        self.local_offset = Arc::new(offset);
        self
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    /// 当前配置。
    pub fn config(&self) -> &CronConfig {
        &self.config
    }

    /// 执行一次 tick。
    pub async fn tick(&self, now: i64) -> Result<TickReport, CronError> {
        if !self.store.supports_atomic_execution_updates()
            || !self.store.supports_fenced_execution_start()
        {
            return Err(CronStoreError::Io {
                path: std::path::PathBuf::from("executions"),
                source: std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "atomic execution update or fenced execution start is not implemented",
                ),
            }
            .into());
        }
        let jobs = self.store.run_async(|store| store.list_jobs()).await?;
        let mut report = TickReport::default();
        report
            .warnings
            .extend(jobs.iter().filter_map(Self::review_warning));
        let (unknown, executions) = self
            .store
            .run_async(move |store| {
                let unknown = Self::recover_orphaned(store, now)?;
                Ok((unknown, store.list_executions()?))
            })
            .await
            .map_err(|e| Self::tick_error(e.into(), &report.warnings))?;
        report.unknown = unknown;
        for job in jobs {
            if !job.enabled {
                self.classify_disabled_job(&job)
                    .await
                    .map_err(|e| Self::tick_error(e, &report.warnings))?;
                report.skipped.push(job.id);
                continue;
            }
            if self
                .recover_known_terminal(&job, &executions, &mut report)
                .await
                .map_err(|e| Self::tick_error(e, &report.warnings))?
            {
                continue;
            }
            let mut compiled = match job.compile() {
                Ok(compiled) => compiled,
                Err(error) => {
                    let reason = format!("{}: {error}", job.id);
                    report.warnings.push(reason.clone());
                    report.skipped.push(reason);
                    continue;
                }
            };
            if job.pending_slot.is_none()
                && executions
                    .iter()
                    .any(|execution| execution.job_id == job.id && execution.status.is_active())
            {
                report.skipped.push(job.id);
                continue;
            }
            let Some(job) = self
                .prepare_local(job, &mut compiled, &mut report)
                .await
                .map_err(|e| Self::tick_error(e, &report.warnings))?
            else {
                continue;
            };
            if job.pending_slot.is_some() {
                self.recover_pending(job, &compiled, now, &mut report)
                    .await
                    .map_err(|e| Self::tick_error(e, &report.warnings))?;
                continue;
            }
            if self
                .enforce_stop_conditions(&job, now, &mut report)
                .await
                .map_err(|e| Self::tick_error(e, &report.warnings))?
            {
                continue;
            }
            let Some(due) = job.next_run_at else {
                if compiled.is_one_shot()
                    && compiled.initial_next(now).is_some_and(|slot| slot <= now)
                {
                    // An old record has no evidence that it was enabled at this slot.
                    report.skipped.push(job.id);
                    continue;
                }
                let mut updated = job.clone();
                updated.next_run_at = compiled.initial_next(now);
                Self::warn_if_no_next(&updated, &mut report);
                updated.local_schedule = updated.local_snapshot(&compiled);
                if self
                    .compare_and_swap_job(updated)
                    .await
                    .map_err(|e| Self::tick_error(e.into(), &report.warnings))?
                    .is_some()
                {
                    report.initialized.push(job.id);
                } else {
                    report.skipped.push(job.id);
                }
                continue;
            };
            if due > now {
                continue;
            }
            if Self::exceeded_grace(&job, due, now) {
                self.record_missed(&job, due, now, MissedReason::AtScan, &mut report)
                    .await
                    .map_err(|e| Self::tick_error(e, &report.warnings))?;
                continue;
            }
            self.claim_and_dispatch(job, compiled, due, now, &mut report, false)
                .await
                .map_err(|e| Self::tick_error(e, &report.warnings))?;
        }
        Ok(report)
    }

    /// 认领前用当前时钟复核「最晚允许启动」；排队拖过截止时间则记 missed，不产生副作用。
    async fn check_claim_grace(
        &self,
        job: &CronJob,
        slot: i64,
        scan_now: i64,
        report: &mut TickReport,
    ) -> Result<Option<i64>, CronError> {
        let claim_now = self.now();
        if Self::exceeded_grace(job, slot, claim_now) {
            let reason = if Self::exceeded_grace(job, slot, scan_now) {
                MissedReason::AtScan
            } else {
                MissedReason::AfterQueueing
            };
            self.record_missed(job, slot, claim_now, reason, report)
                .await?;
            return Ok(None);
        }
        Ok(Some(claim_now))
    }

    /// CAS 推进 `next_run_at`、写入 `pending_slot`，然后 dispatch。
    async fn claim_and_dispatch(
        &self,
        job: CronJob,
        compiled: CompiledSchedule,
        slot: i64,
        scan_now: i64,
        report: &mut TickReport,
        recovered: bool,
    ) -> Result<(), CronError> {
        let Some(now) = self.check_claim_grace(&job, slot, scan_now, report).await? else {
            return Ok(());
        };
        let mut updated = job.clone();
        updated.next_run_at = self.advance(&compiled, slot, now);
        updated.pending_slot = Some(slot);
        updated.pending_owner = Some(self.owner.clone());
        let Some(updated) = self.compare_and_swap_job(updated).await? else {
            report.skipped.push(job.id);
            return Ok(());
        };
        self.dispatch_claimed(&updated, slot, now, report, recovered)
            .await
    }

    async fn dispatch_claimed(
        &self,
        job: &CronJob,
        slot: i64,
        now: i64,
        report: &mut TickReport,
        recovered: bool,
    ) -> Result<(), CronError> {
        let execution_id = self.execution_id(&job.id, slot, now);
        let started = self
            .start_execution(job, slot, now, execution_id.clone())
            .await;
        let execution = match started {
            Ok(Some(execution)) => execution,
            Ok(None) => {
                self.release_pending_owner(&job.id, slot).await?;
                report.skipped.push(job.id.clone());
                return Ok(());
            }
            Err(error) => {
                let id = execution_id.clone();
                let owner = self.owner.clone();
                let _marked = self
                    .store
                    .run_async(move |store| {
                        store.update_execution(&id, |current| {
                            if current.status.is_active() && current.owner == owner {
                                current.status = ExecutionStatus::Unknown;
                                current.finished_at = Some(now);
                                current.error = Some("execution could not be started".to_string());
                                if let Some(delivery) = current.delivery.as_mut() {
                                    delivery.unknown = true;
                                }
                            }
                            Some(())
                        })
                    })
                    .await?;
                self.release_pending_owner(&job.id, slot).await?;
                return Err(error);
            }
        };
        if execution.status != ExecutionStatus::Running || execution.owner != self.owner {
            report.skipped.push(job.id.clone());
            return Ok(());
        }
        report.dispatched.push(job.id.clone());
        if recovered {
            report.recovered.push(job.id.clone());
        }
        let result = self
            .dispatcher
            .dispatch_with_outcome(DispatchRequest {
                job: job.clone(),
                slot,
                execution_id,
            })
            .await;
        self.finish_dispatch(job, execution, now, result, report)
            .await
    }

    async fn record_missed(
        &self,
        job: &CronJob,
        slot: i64,
        now: i64,
        reason: MissedReason,
        report: &mut TickReport,
    ) -> Result<(), CronError> {
        // Reserve this slot before writing its missed ledger entry. If writing or
        // finalizing fails, pending recovery can finish it without dispatching.
        let mut reserved = job.clone();
        reserved.pending_slot = Some(slot);
        reserved.pending_owner = Some(self.owner.clone());
        let Some(reserved) = self.compare_and_swap_job(reserved).await? else {
            report.skipped.push(job.id.clone());
            return Ok(());
        };
        let execution_id = self.execution_id(&job.id, slot, now);
        let mut execution =
            CronExecution::claimed(execution_id, &reserved, slot, self.owner.clone(), now);
        execution.status = ExecutionStatus::Missed;
        execution.finished_at = Some(now);
        execution.error = Some(reason.message(&reserved, slot, now));
        let write_job = reserved.clone();
        let written = self
            .store
            .run_async(move |store| store.start_execution_if_current(&write_job, &execution))
            .await;
        if !matches!(written, Ok(true)) {
            // A failed write may still have reached disk. Leave the pending slot
            // in place and release its owner so recovery checks the ledger first.
            self.release_pending_owner(&reserved.id, slot).await?;
            return match written {
                Err(error) => Err(error.into()),
                Ok(false) => {
                    report.skipped.push(job.id.clone());
                    Ok(())
                }
                Ok(true) => unreachable!(),
            };
        }

        let mut compiled = job.compile()?;
        if job.timezone.trim().eq_ignore_ascii_case("local")
            && let Some(snapshot) = &job.local_schedule
            && snapshot.version == 1
            && let Some(offset) = snapshot.offset_minutes.and_then(FixedOffset::from_minutes)
            && let CompiledSchedule::Cron { timezone, .. } = &mut compiled
        {
            *timezone = offset;
        }
        let mut updated = reserved;
        updated.pending_slot = None;
        updated.pending_owner = None;
        updated.next_run_at = self.advance(&compiled, slot, now);
        if compiled.is_one_shot() {
            updated.enabled = false;
            updated.status = CronJobStatus::Finished;
            updated.status_reason = Some(CronJobReason::Missed);
            updated.stop_notified = true;
        }
        if self.compare_and_swap_job(updated).await?.is_some() {
            report.missed.push(job.id.clone());
        } else {
            report.skipped.push(job.id.clone());
        }
        Ok(())
    }

    /// Release only our own pending slot; recovery always inspects the ledger first.
    async fn release_pending_owner(&self, job_id: &str, slot: i64) -> Result<(), CronStoreError> {
        for _ in 0..16 {
            let id = job_id.to_owned();
            let current = self
                .store
                .run_async(move |store| store.get_job(&id))
                .await?;
            let Some(mut current) = current else {
                return Ok(());
            };
            if current.pending_slot != Some(slot)
                || current.pending_owner.as_ref() != Some(&self.owner)
            {
                return Ok(());
            }
            current.pending_owner = None;
            if self.compare_and_swap_job(current).await?.is_some() {
                return Ok(());
            }
        }
        Err(CronStoreError::Io {
            path: std::path::PathBuf::from("jobs").join(job_id),
            source: std::io::Error::other("pending owner could not be released after 16 conflicts"),
        })
    }

    async fn compare_and_swap_job(
        &self,
        mut job: CronJob,
    ) -> Result<Option<CronJob>, CronStoreError> {
        self.store
            .run_async(move |store| {
                if store.compare_and_swap_job(job.version, &job)? {
                    job.version += 1;
                    Ok(Some(job))
                } else {
                    Ok(None)
                }
            })
            .await
    }

    fn exceeded_grace(job: &CronJob, slot: i64, now: i64) -> bool {
        let grace = job.grace_minutes.saturating_mul(60) as i64;
        now > slot.saturating_add(grace)
    }

    /// 计算下一槽位；若仍在过去则按半周期 clamp 到未来。
    fn advance(&self, compiled: &CompiledSchedule, slot: i64, now: i64) -> Option<i64> {
        if compiled.is_one_shot() {
            return None;
        }
        let next = compiled.next_after(slot)?;
        if next > now {
            return Some(next);
        }
        let half = compiled
            .half_period_secs(now)
            .unwrap_or(self.config.catch_up_min_secs);
        let minimum = self.config.catch_up_min_secs;
        let maximum = self.config.catch_up_max_secs.max(minimum);
        let delay = half.clamp(minimum, maximum) as i64;
        Some(now.saturating_add(delay))
    }

    fn execution_id(&self, job_id: &str, slot: i64, now: i64) -> String {
        let counter = self.counter.fetch_add(1, Ordering::Relaxed);
        format!("{job_id}-{slot}-{now}-{counter}")
    }
}

#[cfg(test)]
mod settlement_tests;
#[cfg(test)]
mod tests;
