//! Cron execution recovery and delivery bookkeeping.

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
        for mut execution in store.list_executions()? {
            if !execution.status.is_active() || execution.owner.is_alive() {
                continue;
            }
            execution.status = ExecutionStatus::Unknown;
            execution.finished_at = Some(now);
            execution.error = Some("owner process died".to_string());
            if let Some(delivery) = execution.delivery.as_mut() {
                delivery.unknown = true;
            }
            store.save_execution(&execution)?;
            recovered.push(execution.id);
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
        let mut execution = self
            .store
            .get_execution(execution_id)?
            .ok_or_else(|| CronError::ExecutionNotFound(execution_id.to_string()))?;
        let delivery = execution
            .delivery
            .as_mut()
            .ok_or_else(|| CronError::DeliveryAlreadyClaimed(execution_id.to_string()))?;
        if delivery.unknown {
            return Err(CronError::DeliveryUnknown(execution_id.to_string()));
        }
        if delivery.claim_token != token {
            return Err(CronError::DeliveryTokenMismatch(execution_id.to_string()));
        }
        delivery.delivered_at = Some(now);
        self.store.save_execution(&execution)?;
        Ok(())
    }

    /// 显式取消一次执行；终态保持不变。
    pub fn cancel_execution(&self, execution_id: &str, now: i64) -> Result<(), CronError> {
        let mut execution = self
            .store
            .get_execution(execution_id)?
            .ok_or_else(|| CronError::ExecutionNotFound(execution_id.to_string()))?;
        if execution.status.is_active() {
            execution.status = ExecutionStatus::Cancelled;
            execution.finished_at = Some(now);
            execution.error = Some("cancelled".to_string());
            self.store.save_execution(&execution)?;
        }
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
        let existing = executions
            .iter()
            .filter(|execution| execution.job_id == job.id && execution.slot == slot)
            .max_by_key(|execution| execution.claimed_at);

        if let Some(existing) = existing {
            let mut execution = existing.clone();
            let mut final_status = execution.status;
            if execution.status.is_active() {
                if execution.owner.is_alive() {
                    report.skipped.push(job.id);
                    return Ok(());
                }
                execution.status = ExecutionStatus::Unknown;
                final_status = ExecutionStatus::Unknown;
                execution.finished_at = Some(now);
                execution.error = Some("owner process died".to_string());
                if let Some(delivery) = execution.delivery.as_mut() {
                    delivery.unknown = true;
                }
                let id = execution.id.clone();
                self.save_execution(execution).await?;
                report.unknown.push(id);
            }
            // 已有 execution（无论刚才标 unknown 还是终态）都绝不重派。
            let mut updated = job.clone();
            updated.pending_slot = None;
            updated.pending_owner = None;
            updated.next_run_at = self.advance(compiled, slot, now);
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

        if Self::exceeded_grace(&job, slot, now) {
            self.record_missed(&job, slot, now, MissedReason::AtScan, report)
                .await?;
            return Ok(());
        }
        if let Some(owner) = &job.pending_owner
            && owner.is_alive()
        {
            report.skipped.push(job.id);
            return Ok(());
        }
        // 崩在“持久化 pending”与“写 execution”之间：claim owner 后恰好 dispatch 一次。
        // 认领前先重新核对宽限，避免被前面的慢任务拖过截止时间。
        let Some(claim_now) = self.check_claim_grace(&job, slot, now, report).await? else {
            return Ok(());
        };
        let mut updated = job.clone();
        updated.pending_owner = Some(self.owner.clone());
        let Some(updated) = self.compare_and_swap_job(updated).await? else {
            report.skipped.push(job.id);
            return Ok(());
        };
        self.dispatch_claimed(&updated, slot, claim_now, report, true)
            .await
    }
}
