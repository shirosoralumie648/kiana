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
        self.jobs
            .lock()
            .expect("jobs")
            .insert(job.id.clone(), job.clone());
        Ok(())
    }

    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        let mut jobs = self.jobs.lock().expect("jobs");
        let current = jobs.get(&job.id).map(|job| job.version).unwrap_or(0);
        if current != expected {
            return Ok(false);
        }
        let mut updated = job.clone();
        updated.version = expected + 1;
        jobs.insert(job.id.clone(), updated);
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
