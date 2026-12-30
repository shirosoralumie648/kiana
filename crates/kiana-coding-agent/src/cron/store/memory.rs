use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// 内存实现（测试/嵌入参考）。
#[derive(Default)]
pub struct MemoryCronStore {
    jobs: Mutex<BTreeMap<String, CronJob>>,
    executions: Mutex<BTreeMap<String, CronExecution>>,
}

impl MemoryCronStore {
    #[cfg(test)]
    pub(crate) fn insert_legacy_job(&self, job: &CronJob) {
        self.jobs
            .lock()
            .expect("jobs")
            .insert(job.id.clone(), job.clone());
    }

    /// 空 store。
    pub fn new() -> Self {
        Self::default()
    }
}

impl CronStore for MemoryCronStore {
    fn list_jobs(&self) -> Result<Vec<CronJob>, CronStoreError> {
        Ok(self.jobs.lock().expect("jobs").values().cloned().collect())
    }

    fn get_job(&self, id: &str) -> Result<Option<CronJob>, CronStoreError> {
        Ok(self.jobs.lock().expect("jobs").get(id).cloned())
    }

    fn save_job(&self, job: &CronJob) -> Result<(), CronStoreError> {
        let mut jobs = self.jobs.lock().expect("jobs");
        let previous = jobs.get(&job.id);
        if previous.is_some_and(|old| {
            old.version != job.version
                || (old.pending_slot.is_some() && schedule_changed(job, Some(old)))
        }) {
            return Err(stale_job_error(&job.id));
        }
        if schedule_needs_validation(job, previous) {
            validate_schedule_for_store(job)?;
        }
        let saved =
            prepare_saved_job(job, previous, now_secs()).ok_or_else(|| stale_job_error(&job.id))?;
        jobs.insert(job.id.clone(), saved);
        if let Some(current) = jobs.get_mut(&job.id) {
            history::confirm_revisions(current, now_secs());
        }
        Ok(())
    }

    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        let mut jobs = self.jobs.lock().expect("jobs");
        let Some(previous) = jobs.get(&job.id) else {
            return Ok(false);
        };
        if previous.version != expected
            || (previous.pending_slot.is_some() && schedule_changed(job, Some(previous)))
        {
            return Ok(false);
        }
        if schedule_needs_validation(job, Some(previous)) {
            validate_schedule_for_store(job)?;
        }
        let mut candidate = job.clone();
        candidate.version = expected;
        let Some(updated) = prepare_saved_job(&candidate, Some(previous), now_secs()) else {
            return Ok(false);
        };
        jobs.insert(job.id.clone(), updated);
        if let Some(current) = jobs.get_mut(&job.id) {
            history::confirm_revisions(current, now_secs());
        }
        Ok(true)
    }

    fn supports_fenced_execution_start(&self) -> bool {
        true
    }

    fn start_execution_if_current(
        &self,
        job: &CronJob,
        execution: &CronExecution,
    ) -> Result<bool, CronStoreError> {
        let jobs = self.jobs.lock().expect("jobs");
        let Some(current) = jobs.get(&job.id) else {
            return Ok(false);
        };
        if execution.job_id != job.id
            || !current.enabled
            || current.version != job.version
            || current.pending_slot != Some(execution.slot)
            || current.pending_owner.as_ref() != Some(&execution.owner)
        {
            return Ok(false);
        }
        let mut executions = self.executions.lock().expect("executions");
        if executions.contains_key(&execution.id) {
            return Ok(false);
        }
        executions.insert(execution.id.clone(), execution.clone());
        Ok(true)
    }

    fn save_execution(&self, execution: &CronExecution) -> Result<(), CronStoreError> {
        self.executions
            .lock()
            .expect("executions")
            .insert(execution.id.clone(), execution.clone());
        Ok(())
    }

    fn supports_atomic_execution_updates(&self) -> bool {
        true
    }

    fn update_execution<R, F>(&self, id: &str, update: F) -> Result<Option<R>, CronStoreError>
    where
        F: FnOnce(&mut CronExecution) -> Option<R>,
    {
        let mut executions = self.executions.lock().expect("executions");
        let Some(current) = executions.get_mut(id) else {
            return Ok(None);
        };
        let mut candidate = current.clone();
        let result = update(&mut candidate);
        if result.is_some() {
            *current = candidate;
        }
        Ok(result)
    }

    fn get_execution(&self, id: &str) -> Result<Option<CronExecution>, CronStoreError> {
        Ok(self.executions.lock().expect("executions").get(id).cloned())
    }

    fn list_executions(&self) -> Result<Vec<CronExecution>, CronStoreError> {
        Ok(self
            .executions
            .lock()
            .expect("executions")
            .values()
            .cloned()
            .collect())
    }

    fn claim_delivery(
        &self,
        execution_id: &str,
        token: &str,
        now: i64,
    ) -> Result<Option<DeliveryRecord>, CronStoreError> {
        let mut executions = self.executions.lock().expect("executions");
        let Some(execution) = executions.get_mut(execution_id) else {
            return Ok(None);
        };
        if execution.delivery.is_some() {
            return Ok(None);
        }
        let record = DeliveryRecord {
            claim_token: token.to_string(),
            claimed_at: now,
            delivered_at: None,
            unknown: false,
        };
        execution.delivery = Some(record.clone());
        Ok(Some(record))
    }
}
