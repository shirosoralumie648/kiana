//! 将定时任务和执行记录映射到文件集合，异步调用通过阻塞任务执行文件操作。

use super::*;
use kiana_core::storage::record_store::JsonRecordStore;

/// 文件实现：`<root>/jobs/<id>.json`、`<root>/executions/<id>.json`、`<root>/.lock`。
///
/// 本类型将 `CronJob`/`CronExecution` 映射为 [`JsonRecordStore`] 的 JSON 记录。
pub struct FileCronStore {
    root: PathBuf,
    records: JsonRecordStore,
}

impl FileCronStore {
    /// 创建目录与锁文件。
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, CronStoreError> {
        let root = root.into();
        let records = JsonRecordStore::new(&root)?;
        Self::ensure_collections(&records)?;
        Ok(Self { root, records })
    }

    pub(crate) async fn new_async(root: PathBuf) -> Result<Self, CronStoreError> {
        let records = JsonRecordStore::new_async(&root).await?;
        records
            .run_blocking(|records| Ok(Self::ensure_collections(records)))
            .await??;
        Ok(Self { root, records })
    }

    fn ensure_collections(records: &JsonRecordStore) -> Result<(), CronStoreError> {
        for collection in ["jobs", "executions"] {
            let directory = records.root().join(collection);
            fs::create_dir_all(&directory)
                .map_err(|error| CronStoreError::io(&directory, error))?;
            records.ensure_collection(collection)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn save_job_at(&self, job: &CronJob, now: i64) -> Result<(), CronStoreError> {
        self.save_job_with_clock(job, Some(now))
    }

    fn save_job_with_clock(&self, job: &CronJob, fixed: Option<i64>) -> Result<(), CronStoreError> {
        let mut invalid_schedule = None;
        let written = self
            .records
            .upsert("jobs", &job.id, |previous: Option<CronJob>| {
                if previous.as_ref().is_some_and(|old| {
                    old.version != job.version
                        || (old.pending_slot.is_some() && schedule_changed(job, Some(old)))
                }) {
                    return None;
                }
                if schedule_needs_validation(job, previous.as_ref())
                    && let Err(error) = validate_schedule_for_store(job)
                {
                    invalid_schedule = Some(error);
                    return None;
                }
                prepare_saved_job(job, previous.as_ref(), fixed.unwrap_or_else(now_secs))
            })?;
        if let Some(error) = invalid_schedule {
            return Err(error);
        }
        if !written {
            return Err(stale_job_error(&job.id));
        }
        self.confirm_after_write(&job.id, fixed);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn compare_and_swap_job_at(
        &self,
        expected: u64,
        job: &CronJob,
        now: i64,
    ) -> Result<bool, CronStoreError> {
        self.compare_and_swap_with_clock(expected, job, Some(now))
    }

    fn compare_and_swap_with_clock(
        &self,
        expected: u64,
        job: &CronJob,
        fixed: Option<i64>,
    ) -> Result<bool, CronStoreError> {
        let mut candidate = job.clone();
        candidate.version = expected;
        let mut invalid_schedule = None;
        let written = self
            .records
            .upsert("jobs", &job.id, |previous: Option<CronJob>| {
                let previous = previous?;
                if previous.version != expected
                    || (previous.pending_slot.is_some()
                        && schedule_changed(&candidate, Some(&previous)))
                {
                    return None;
                }
                if schedule_needs_validation(&candidate, Some(&previous))
                    && let Err(error) = validate_schedule_for_store(&candidate)
                {
                    invalid_schedule = Some(error);
                    return None;
                }
                prepare_saved_job(&candidate, Some(&previous), fixed.unwrap_or_else(now_secs))
            })?;
        if let Some(error) = invalid_schedule {
            return Err(error);
        }
        if written {
            self.confirm_after_write(&job.id, fixed);
        }
        Ok(written)
    }

    // The first write has already committed. A failed confirmation leaves the
    // revision unknown and is safe to retry on a subsequent successful write.
    fn confirm_after_write(&self, id: &str, fixed: Option<i64>) {
        let result = self
            .records
            .upsert("jobs", id, |previous: Option<CronJob>| {
                let mut job = previous?;
                history::confirm_revisions(&mut job, fixed.unwrap_or_else(now_secs)).then_some(job)
            });
        if let Err(error) = result {
            kiana_core::tracing::warn!(job_id = id, %error, "could not confirm schedule history; interval remains unknown");
        }
    }

    /// Read a job and executions from an existing ledger without preparing it.
    pub fn read_history_snapshot(
        root: impl Into<PathBuf>,
        id: &str,
    ) -> Result<(Option<CronJob>, Vec<CronExecution>), CronStoreError> {
        Ok(JsonRecordStore::read_existing_pair(
            root,
            "jobs",
            id,
            "executions",
        )?)
    }

    /// 根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl CronStore for FileCronStore {
    async fn run_async<T, F>(&self, action: F) -> Result<T, CronStoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Self) -> Result<T, CronStoreError> + Send + 'static,
    {
        let root = self.root.clone();
        self.records
            .run_blocking(move |records| {
                Ok(action(&Self {
                    root,
                    records: records.clone(),
                }))
            })
            .await?
    }

    fn list_jobs(&self) -> Result<Vec<CronJob>, CronStoreError> {
        let mut jobs: Vec<CronJob> = self.records.list("jobs")?;
        jobs.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(jobs)
    }

    fn get_job(&self, id: &str) -> Result<Option<CronJob>, CronStoreError> {
        Ok(self.records.get("jobs", id)?)
    }

    fn save_job(&self, job: &CronJob) -> Result<(), CronStoreError> {
        self.save_job_with_clock(job, None)
    }

    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        self.compare_and_swap_with_clock(expected, job, None)
    }

    fn supports_fenced_execution_start(&self) -> bool {
        true
    }

    fn start_execution_if_current(
        &self,
        job: &CronJob,
        execution: &CronExecution,
    ) -> Result<bool, CronStoreError> {
        Ok(self.records.insert_if(
            ("jobs", &job.id),
            ("executions", &execution.id),
            |current: &CronJob| {
                execution.job_id == job.id
                    && current.enabled
                    && current.version == job.version
                    && current.pending_slot == Some(execution.slot)
                    && current.pending_owner.as_ref() == Some(&execution.owner)
            },
            execution,
        )?)
    }

    fn save_execution(&self, execution: &CronExecution) -> Result<(), CronStoreError> {
        Ok(self.records.put("executions", &execution.id, execution)?)
    }

    fn supports_atomic_execution_updates(&self) -> bool {
        true
    }

    fn update_execution<R, F>(&self, id: &str, update: F) -> Result<Option<R>, CronStoreError>
    where
        F: FnOnce(&mut CronExecution) -> Option<R>,
    {
        Ok(self.records.update("executions", id, update)?)
    }

    fn get_execution(&self, id: &str) -> Result<Option<CronExecution>, CronStoreError> {
        Ok(self.records.get("executions", id)?)
    }

    fn list_executions(&self) -> Result<Vec<CronExecution>, CronStoreError> {
        let mut executions: Vec<CronExecution> = self.records.list("executions")?;
        executions.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(executions)
    }

    fn claim_delivery(
        &self,
        execution_id: &str,
        token: &str,
        now: i64,
    ) -> Result<Option<DeliveryRecord>, CronStoreError> {
        let token = token.to_string();
        Ok(self.records.update(
            "executions",
            execution_id,
            move |execution: &mut CronExecution| {
                if execution.delivery.is_some() {
                    return None;
                }
                let record = DeliveryRecord {
                    claim_token: token,
                    claimed_at: now,
                    delivered_at: None,
                    unknown: false,
                };
                execution.delivery = Some(record.clone());
                Some(record)
            },
        )?)
    }
}
