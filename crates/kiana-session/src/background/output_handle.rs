//! Shared access to the bounded task output stream.

use super::*;

impl TaskOutputHandle {
    /// 测试用：直接包装一个已打开的输出文件。
    #[cfg(test)]
    pub(crate) fn from_output(output: BackgroundTaskOutput) -> Self {
        Self {
            inner: Arc::new(Mutex::new(output)),
        }
    }

    /// 追加文本。
    pub fn append(&self, text: &str) -> Result<AppendOutcome, BackgroundTaskError> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .append(text)
            .map_err(BackgroundTaskError::Io)
    }

    /// Append raw command output without converting its bytes to text.
    pub fn append_bytes(&self, bytes: &[u8]) -> Result<AppendOutcome, BackgroundTaskError> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .append_bytes(bytes)
            .map_err(BackgroundTaskError::Io)
    }

    pub fn mark_truncated(&self) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mark_truncated();
    }

    /// 输出路径。
    pub fn path(&self) -> PathBuf {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .path()
            .to_path_buf()
    }

    /// 已写字节数。
    pub fn written(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .written()
    }

    /// 是否截断。
    pub fn is_truncated(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_truncated()
    }
}

impl BackgroundTaskManager {
    /// 读取任务记录。
    pub async fn task(
        &self,
        task_id: &str,
    ) -> Result<Option<BackgroundTaskRecord>, BackgroundTaskError> {
        let mut record = self.inner.options.journal.load(task_id).await?;
        if let Some(record) = record.as_mut().filter(|record| !record.is_terminal()) {
            let slot = self
                .inner
                .tasks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(task_id)
                .cloned();
            if let Some(slot) = slot {
                let output = slot.output.lock().unwrap_or_else(|p| p.into_inner());
                record.output_bytes = output.written();
                record.output_truncated = output.is_truncated();
            }
        }
        Ok(record)
    }
}

impl BackgroundTaskManager {
    /// A promoted command is already running. If it is cancelled while queued,
    /// drive its work with the cancelled token so it can stop the existing process.
    pub(super) async fn start_promoted<F, Fut>(
        self: &Arc<Self>,
        spec: BackgroundTaskSpec,
        work: F,
    ) -> Result<BackgroundTaskHandle, BackgroundTaskError>
    where
        F: FnOnce(BackgroundTaskContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = TaskOutcome> + Send + 'static,
    {
        self.start_promoted_with_permits(spec, work, background_permits())
            .await
    }

    pub(super) async fn start_promoted_with_permits<F, Fut>(
        self: &Arc<Self>,
        spec: BackgroundTaskSpec,
        work: F,
        permits: Arc<Semaphore>,
    ) -> Result<BackgroundTaskHandle, BackgroundTaskError>
    where
        F: FnOnce(BackgroundTaskContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = TaskOutcome> + Send + 'static,
    {
        tokio::runtime::Handle::try_current().map_err(|_| BackgroundTaskError::NoRuntime)?;
        let immediate = permits.clone().try_acquire_owned().ok();
        let status = if immediate.is_some() {
            BackgroundTaskStatus::Running
        } else {
            BackgroundTaskStatus::Queued
        };
        let prepared = self.prepare(spec, None, true, status).await?;
        let PreparedTask {
            task_id,
            output_path,
            slot,
            context,
            live_guard,
            grant_guard,
            grant,
        } = prepared;
        let manager = Arc::clone(self);
        let spawn_task_id = task_id.clone();
        let join = tokio::spawn(async move {
            let _live_guard = live_guard;
            let _grant_guard = grant_guard;
            manager
                .run_task(
                    &spawn_task_id,
                    context,
                    work,
                    immediate,
                    permits,
                    TaskLaunch {
                        grant,
                        kind: super::LaunchKind::Promoted,
                    },
                )
                .await;
        });
        *slot.join.lock().unwrap_or_else(|p| p.into_inner()) = Some(join);
        Ok(BackgroundTaskHandle {
            task_id,
            output_path,
        })
    }
}
