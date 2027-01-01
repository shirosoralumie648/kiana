//! Cron execution recovery and delivery bookkeeping.

use super::shutdown::{Reservation, reservation};
use super::*;

impl<S: CronStore> CronScheduler<S> {
    /// 把 owner 已死亡的 active execution 标为 `unknown`；返回 execution id。
    ///
    /// delivery 已 claim 的同样标 `unknown`，调用方不得再投递。
    pub fn recover_orphaned_executions(&self, now: i64) -> Result<Vec<String>, CronError> {
        Ok(Self::recover_orphaned(self.store.as_ref(), now)?)
    }

    pub(super) fn recover_orphaned(store: &S, now: i64) -> Result<Vec<String>, CronStoreError> {
        let mut recovered = Vec::new();
        for execution in store.list_executions()? {
            if !execution.status.is_active() || execution.owner.is_alive() {
                continue;
            }
            let id = execution.id.clone();
            if store
                .update_execution(&id, |current| {
                    if !current.status.is_active()
                        || current.owner != execution.owner
                        || current.owner.is_alive()
                    {
                        return None;
                    }
                    current.status = ExecutionStatus::Unknown;
                    current.finished_at = Some(now);
                    current.error = Some("owner process died".to_string());
                    if let Some(delivery) = current.delivery.as_mut() {
                        delivery.unknown = true;
                    }
                    Some(())
                })?
                .is_some()
            {
                recovered.push(id);
            }
        }
        Ok(recovered)
    }

    /// 原子 claim 一次 delivery；每行最多一次。
    pub fn claim_delivery(
        &self,
        execution_id: &str,
        token: impl Into<String>,
    ) -> Result<DeliveryRecord, CronError> {
        let now = now_secs();
        match self
            .store
            .claim_delivery(execution_id, &token.into(), now)?
        {
            Some(record) => Ok(record),
            None => {
                if self.store.get_execution(execution_id)?.is_none() {
                    Err(CronError::ExecutionNotFound(execution_id.to_string()))
                } else {
                    Err(CronError::DeliveryAlreadyClaimed(execution_id.to_string()))
                }
            }
        }
    }

    /// 标记 delivery 已投递；token 必须匹配，unknown 一律拒绝。
    pub fn mark_delivered(
        &self,
        execution_id: &str,
        token: &str,
        now: i64,
    ) -> Result<(), CronError> {
        let result = self.store.update_execution(execution_id, |execution| {
            let Some(delivery) = execution.delivery.as_mut() else {
                return Some(Err(CronError::DeliveryAlreadyClaimed(
                    execution_id.to_string(),
                )));
            };
            if delivery.unknown {
                return Some(Err(CronError::DeliveryUnknown(execution_id.to_string())));
            }
            if delivery.claim_token != token {
                return Some(Err(CronError::DeliveryTokenMismatch(
                    execution_id.to_string(),
                )));
            }
            delivery.delivered_at = Some(now);
            Some(Ok(()))
        })?;
        result.unwrap_or_else(|| Err(CronError::ExecutionNotFound(execution_id.to_string())))
    }

    /// 显式取消一次执行；终态保持不变。
    pub fn cancel_execution(&self, execution_id: &str, now: i64) -> Result<(), CronError> {
        self.store
            .update_execution(execution_id, |execution| {
                if execution.status.is_active() {
                    execution.status = ExecutionStatus::Cancelled;
                    execution.finished_at = Some(now);
                    execution.error = Some("cancelled".to_string());
                }
                Some(())
            })?
            .ok_or_else(|| CronError::ExecutionNotFound(execution_id.to_string()))?;
        Ok(())
    }

    pub(super) async fn recover_pending(
        &self,
        job: CronJob,
        compiled: &CompiledSchedule,
        now: i64,
        report: &mut TickReport,
    ) -> Result<(), CronError> {
        let Some(slot) = job.pending_slot else {
            return Ok(());
        };
        let store = &self.store;
        let executions = store.run_async(|store| store.list_executions()).await?;
        let existing = reservation(&executions, &job, slot, report);
        if matches!(existing, Reservation::Review) {
            return Ok(());
        }

        if let Reservation::Recorded(existing) = existing {
            let mut execution = existing.clone();
            let mut final_status = execution.status;
            if execution.status.is_active() {
                if execution.owner.is_alive() {
                    report.skipped.push(job.id);
                    return Ok(());
                }
                let id = execution.id.clone();
                let expected_owner = execution.owner.clone();
                let update_id = id.clone();
                let status = self
                    .store
                    .run_async(move |store| {
                        store.update_execution(&update_id, |current| {
                            if current.status.is_active()
                                && current.owner == expected_owner
                                && !current.owner.is_alive()
                            {
                                current.status = ExecutionStatus::Unknown;
                                current.finished_at = Some(now);
                                current.error = Some("owner process died".to_string());
                                if let Some(delivery) = current.delivery.as_mut() {
                                    delivery.unknown = true;
                                }
                            }
                            Some(current.clone())
                        })
                    })
                    .await?;
                let Some(current) = status else {
                    report.skipped.push(job.id);
                    return Ok(());
                };
                if current.status.is_active() {
                    report.skipped.push(job.id);
                    return Ok(());
                }
                final_status = current.status;
                execution = current;
                if final_status == ExecutionStatus::Unknown {
                    report.unknown.push(id);
                }
            }
            if self
                .recover_terminal_decision(&job, &execution, report)
                .await?
            {
                return Ok(());
            }
            // 已有 execution（无论刚才标 unknown 还是终态）都绝不重派。
            let mut updated = job.clone();
            updated.pending_slot = None;
            updated.pending_owner = None;
            updated.next_run_at = if updated.catch_up.is_some() {
                Self::grid_next_eligible(compiled, &updated, now)
            } else {
                self.advance(compiled, slot, now)
            };
            if let Some(policy) = &mut updated.catch_up {
                policy.next_original = updated.next_run_at;
                policy.pending_original = None;
                policy.pending_catch_up = false;
            }
            if compiled.is_one_shot() {
                updated.enabled = false;
                let (status, reason) = super::lifecycle::one_shot_terminal_state(final_status);
                updated.status = status;
                updated.status_reason = Some(reason);
                updated.stop_notified = true;
            }
            if self.compare_and_swap_job(updated).await?.is_some() {
                report.recovered.push(job.id);
            }
            return Ok(());
        }

        self.recover_unstarted(job, compiled, slot, now, report)
            .await
    }

    async fn recover_unstarted(
        &self,
        job: CronJob,
        compiled: &CompiledSchedule,
        slot: i64,
        now: i64,
        report: &mut TickReport,
    ) -> Result<(), CronError> {
        if let Some(owner) = &job.pending_owner
            && owner.is_alive()
        {
            report.skipped.push(job.id);
            return Ok(());
        }
        if !self.can_dispatch(&job, report) {
            return Ok(());
        }
        if self.enforce_stop_conditions(&job, now, report).await? {
            return Ok(());
        }
        let catching_up = job
            .catch_up
            .as_ref()
            .is_some_and(|policy| policy.pending_catch_up);
        if !catching_up && Self::exceeded_grace(&job, slot, now) {
            self.record_missed(&job, slot, now, MissedReason::AtScan, report)
                .await?;
            return Ok(());
        }
        // 崩在“持久化 pending”与“写 execution”之间：claim owner 后恰好 dispatch 一次。
        // 认领前先重新核对宽限，避免被前面的慢任务拖过截止时间。
        let claim_now = if catching_up {
            self.now()
        } else {
            let Some(claim_now) = self.check_claim_grace(&job, slot, now, report).await? else {
                return Ok(());
            };
            claim_now
        };
        let mut updated = job.clone();
        if catching_up && updated.next_run_at.is_some_and(|next| next <= claim_now) {
            updated.next_run_at = Self::grid_next_eligible(compiled, &updated, claim_now);
            if let Some(policy) = &mut updated.catch_up {
                policy.next_original = updated.next_run_at;
            }
        }
        if self.stopping() {
            return Ok(());
        }
        updated.pending_owner = Some(self.owner.clone());
        let Some(updated) = self.compare_and_swap_job(updated).await? else {
            report.skipped.push(job.id);
            return Ok(());
        };
        self.dispatch_claimed(&updated, slot, claim_now, report, true)
            .await
    }
    /// A completed pending execution can settle without compiling Local time.
    pub(super) async fn recover_known_terminal(
        &self,
        job: &CronJob,
        executions: &[CronExecution],
        report: &mut TickReport,
    ) -> Result<bool, CronError> {
        let Some(slot) = job.pending_slot else {
            return Ok(false);
        };
        let execution = match reservation(executions, job, slot, report) {
            Reservation::Review => return Ok(true),
            Reservation::Unstarted => return Ok(false),
            Reservation::Recorded(existing) => existing,
        };
        if !execution.status.is_terminal() {
            return Ok(false);
        }
        self.recover_terminal_decision(job, execution, report).await
    }

    /// Apply terminal evidence without relying on the current Local timezone.
    /// Unknown or incomplete evidence holds the pending slot for review.
    pub(super) async fn recover_terminal_decision(
        &self,
        job: &CronJob,
        execution: &CronExecution,
        report: &mut TickReport,
    ) -> Result<bool, CronError> {
        if !matches!(
            execution.status,
            ExecutionStatus::Completed | ExecutionStatus::Failed | ExecutionStatus::Unknown
        ) && execution.settlement.is_none()
        {
            return Ok(false);
        }
        if let Some((updated, notice)) = super::lifecycle::settlement_for(job, execution) {
            if self.compare_and_swap_job(updated).await?.is_some() {
                if let Some(notice) = notice {
                    report.notices.push(notice);
                }
                report.recovered.push(job.id.clone());
            }
            return Ok(true);
        }
        // A changed version alone does not prove the user chose to discard the
        // execution: even editing a prompt increments the version. Keep the
        // reservation until the user explicitly pauses and re-enables the job.
        report.warnings.push(format!(
            "{}: terminal settlement unknown or task changed; review execution before resuming",
            job.id
        ));
        report.skipped.push(job.id.clone());
        Ok(true)
    }
}
