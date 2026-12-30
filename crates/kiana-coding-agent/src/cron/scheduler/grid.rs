//! Validation and selection for explicitly anchored grid plans.
use super::*;

impl<S: CronStore> CronScheduler<S> {
    pub(super) fn has_unreserved_active(job: &CronJob, executions: &[CronExecution]) -> bool {
        job.pending_slot.is_none()
            && executions
                .iter()
                .any(|e| e.job_id == job.id && e.status.is_active())
    }

    pub(super) fn valid_grid_policy(
        job: &CronJob,
        compiled: &CompiledSchedule,
        report: &mut TickReport,
    ) -> bool {
        let Some(policy) = &job.catch_up else {
            return true;
        };
        let valid = policy.version == 1
            && policy.extra.is_empty()
            && matches!(
                compiled,
                CompiledSchedule::Cron { .. } | CompiledSchedule::Every { .. }
            )
            && !matches!(&policy.mode, CatchUpMode::Unknown(_))
            && (!policy.pending_catch_up || policy.mode == CatchUpMode::Once)
            && policy.next_original == job.next_run_at
            && policy.schedule == job.schedule
            && policy.timezone == job.timezone
            && (policy.mode != CatchUpMode::Once
                || policy.reason.as_ref().is_some_and(|r| !r.trim().is_empty()))
            && (if let Some(slot) = job.pending_slot {
                policy.pending_original == Some(slot)
            } else {
                policy.pending_original.is_none() && !policy.pending_catch_up
            });
        if !valid {
            report
                .warnings
                .push(format!("{}: grid provenance requires review", job.id));
            report.skipped.push(job.id.clone());
        }
        valid
    }

    pub(super) fn should_catch_up(compiled: &CompiledSchedule, job: &CronJob, now: i64) -> bool {
        job.catch_up
            .as_ref()
            .is_some_and(|policy| policy.mode == CatchUpMode::Once)
            && Self::grid_next_eligible(compiled, job, now).is_none_or(|slot| slot > now)
    }
    pub(super) async fn dispatch_due(
        &self,
        job: CronJob,
        compiled: CompiledSchedule,
        due: i64,
        now: i64,
        report: &mut TickReport,
    ) -> Result<(), CronError> {
        let mut catch_up = false;
        if Self::exceeded_grace(&job, due, now) {
            catch_up = Self::should_catch_up(&compiled, &job, now);
            if !catch_up {
                return self
                    .record_missed(&job, due, now, MissedReason::AtScan, report)
                    .await;
            }
        }
        self.claim_and_dispatch(job, compiled, due, now, report, catch_up)
            .await
    }
}
