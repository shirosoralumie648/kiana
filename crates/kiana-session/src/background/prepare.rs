//! 后台任务登记及收尾许可生命周期。

use super::*;

pub(super) struct GrantGuard {
    manager: Arc<BackgroundTaskManager>,
    task_id: String,
}

impl Drop for GrantGuard {
    fn drop(&mut self) {
        self.manager.forget_grant(&self.task_id);
    }
}

impl BackgroundTaskManager {
    /// 打开输出文件、登记活任务并写入 journal 初始记录（`Queued` 或 `Running`）；
    /// 执行器由调用方负责。
    pub(super) async fn prepare(
        self: &Arc<Self>,
        spec: BackgroundTaskSpec,
        host: Option<CancellationToken>,
        abort_on_cancel: bool,
        initial_status: BackgroundTaskStatus,
    ) -> Result<PreparedTask, BackgroundTaskError> {
        let charge_source = spec.charge_source.unwrap_or_else(|| {
            closeout::infer_spec_charge_source(
                &spec.tool,
                spec.description.as_deref(),
                spec.work_backed,
            )
        });
        // 收尾策略检查发生在打开输出文件、写 journal 之前：被拦截的启动不留记录。
        let task_id = format!("task_{}", uuid::Uuid::new_v4());
        let grant = self.register_grant(
            &task_id,
            &spec.parent_session_id,
            &spec.parent_turn_id,
            charge_source,
            // 与任务、付费许可共用同一个子 token，取消从排队起就能同步送达，不能反向取消宿主。
            host.as_ref()
                .map(CancellationToken::child_token)
                .unwrap_or_default(),
        )?;
        let grant_guard = GrantGuard {
            manager: Arc::clone(self),
            task_id: task_id.clone(),
        };
        // 先登记再写 Running 记录：否则另一个会话的 sweep 可能在这两步之间把记录
        // 当成“进程丢失”终结掉。早期返回时 guard 随作用域 drop，登记不会残留。
        let live_guard = LiveTaskGuard::register(&task_id);
        let acceptance_criteria = spec.acceptance_criteria.clone();
        let acceptance_workdir = spec
            .workdir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let output_path = self
            .inner
            .options
            .output_dir
            .join(format!("{task_id}.output"));
        let output = BackgroundTaskOutput::open(&output_path, self.inner.options.max_output_bytes)
            .map_err(|error| BackgroundTaskError::OutputRejected {
                path: output_path.to_string_lossy().into_owned(),
                message: error.to_string(),
            })?;
        let record = initial_record(spec, &task_id, initial_status, &output_path, &output);
        self.inner.options.journal.save(record).await?;
        self.inner
            .charge_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(task_id.clone(), charge_source);

        let cancel = grant.cancel.clone();
        let output = Arc::new(Mutex::new(output));
        let slot = Arc::new(TaskSlot {
            cancel: cancel.clone(),
            output: Arc::clone(&output),
            join: Mutex::new(None),
            abort_on_cancel,
        });
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(task_id.clone(), Arc::clone(&slot));

        let context = BackgroundTaskContext {
            task_id: task_id.clone(),
            cancel,
            output: TaskOutputHandle { inner: output },
            acceptance_criteria,
            workdir: acceptance_workdir,
        };
        Ok(PreparedTask {
            task_id,
            output_path,
            slot,
            context,
            live_guard,
            grant_guard,
            grant,
        })
    }
}

fn initial_record(
    spec: BackgroundTaskSpec,
    task_id: &str,
    initial_status: BackgroundTaskStatus,
    output_path: &Path,
    output: &BackgroundTaskOutput,
) -> BackgroundTaskRecord {
    let now = now_millis();
    BackgroundTaskRecord {
        version: 1,
        task_id: task_id.to_string(),
        parent_session_id: spec.parent_session_id,
        parent_turn_id: spec.parent_turn_id,
        tool: spec.tool,
        description: spec.description,
        status: initial_status,
        terminal_seq: 0,
        terminal: None,
        output_path: output_path.to_string_lossy().into_owned(),
        output_bytes: output.written(),
        output_truncated: output.is_truncated(),
        notified: false,
        attempts: 1,
        created_at_ms: now,
        updated_at_ms: now,
        pid: Some(std::process::id()),
        process_start_token: current_process_start_token(),
        work_backed: spec.work_backed,
        work_id: spec.work_id,
        run_id: spec.run_id,
        scope_work_id: spec.scope_work_id,
        scope_work_uid: spec.scope_work_uid,
    }
}
