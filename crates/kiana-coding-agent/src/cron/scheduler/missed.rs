//! Missed slot reservation and ledger finalization.
use super::*;

impl<S: CronStore> CronScheduler<S> {
    pub(super) async fn record_missed(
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
        if let Some(policy) = &mut reserved.catch_up {
            policy.pending_original = Some(slot);
            policy.pending_catch_up = false;
        }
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
        updated.next_run_at = if updated.catch_up.is_some() {
            Self::grid_next_eligible(&compiled, &updated, now)
        } else {
            self.advance(&compiled, slot, now)
        };
        if let Some(policy) = &mut updated.catch_up {
            policy.next_original = updated.next_run_at;
            policy.pending_original = None;
            policy.pending_catch_up = false;
        }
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
}
