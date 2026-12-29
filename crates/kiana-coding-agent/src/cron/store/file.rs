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
        Ok(self.records.put("jobs", &job.id, job)?)
    }

    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        let mut candidate = job.clone();
        candidate.version = expected;
        let value = serde_json::to_value(&candidate).map_err(|error| CronStoreError::Json {
            path: self.root.join("jobs").join(format!("{}.json", job.id)),
            source: error,
        })?;
        Ok(self
            .records
            .compare_and_swap("jobs", &job.id, expected, &value)?)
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
