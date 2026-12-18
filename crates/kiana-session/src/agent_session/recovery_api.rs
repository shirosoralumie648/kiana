//! 提供会话恢复分类、连续性、验收、checkpoint 和后台任务接口。
//! 会话调用方在这里查询恢复状态、后台任务和 Work 账本视图。

use super::*;
use crate::background::DEFAULT_BACKGROUND_RETENTION_MS;

impl AgentSession {
    /// Run the same recovery protocol used during startup after reconnect or resume.
    pub async fn run_work_recovery(
        &self,
        trigger: recovery_protocol::RecoveryTrigger,
        cancel: &CancellationToken,
    ) -> Result<recovery_protocol::RecoveryReport, recovery_protocol::RecoveryError> {
        let outcome = recovery_protocol::RecoveryEngine::new(self)
            .run_session(trigger, cancel)
            .await?;
        self.record_work_recovery(Ok(outcome.work));
        Ok(outcome.report)
    }

    pub async fn preview_work_recovery(
        &self,
        trigger: recovery_protocol::RecoveryTrigger,
    ) -> Result<recovery_protocol::WorkRecoveryPlan, recovery_protocol::RecoveryError> {
        recovery_protocol::RecoveryEngine::new(self)
            .preview_session(trigger)
            .await
    }

    pub async fn decide_recovery_proposal(
        &self,
        decision: recovery_protocol::RecoveryDecision,
    ) -> Result<recovery_protocol::ProposalState, recovery_protocol::RecoveryError> {
        recovery_protocol::RecoveryEngine::new(self)
            .decide(decision)
            .await
    }

    pub async fn clear_recovery_dead_letter(
        &self,
        work_uid: &str,
        decider: recovery_protocol::Decider,
    ) -> Result<bool, recovery_protocol::RecoveryError> {
        recovery_protocol::RecoveryEngine::new(self)
            .clear_dead_letter(work_uid, decider)
            .await
    }

    /// The latest redacted, structured report for status and context consumers.
    pub fn latest_recovery_report(&self) -> Option<recovery_protocol::RecoveryReport> {
        lock(&self.core.recovery_report).clone()
    }

    // -- 第 11 周后半：恢复 / 连续性 ----------------------------------------

    /// 会话打开时的恢复分类（`None` 表示没有可用的分类结果）。
    pub fn recovery_classification(&self) -> Option<RecoveryClass> {
        lock(&self.core.initial_recovery)
            .as_ref()
            .map(|plan| plan.classification.class)
    }

    /// 会话打开时的完整恢复计划（只读快照）。
    pub fn recovery_plan(&self) -> Option<RecoveryPlan> {
        lock(&self.core.initial_recovery).clone()
    }

    /// 取走恢复 continuation（`InterruptedPrompt` 的尾部 user 重放 / `InterruptedTurn`
    /// 的合成结果）。
    ///
    /// `InterruptedTurn` 的合成结果已经写进 canonical transcript；`InterruptedPrompt`
    /// 的 `ReplayUser` 由宿主负责用 `entry_id` 去重后发送一次。本方法只交付一次。
    pub fn take_recovery_continuation(&self) -> Option<RecoveryContinuation> {
        lock(&self.core.pending_recovery).take()
    }

    /// 消费恢复 continuation 并在会话内执行一次（SDK/CLI 启动路径调用）。
    ///
    /// - `InterruptedPrompt::ReplayUser`：按 `entry_id` 去重（canonical 里的
    ///   `kiana.recovery-replay` 标记），用原 user 消息启动一次 run，不新增 user entry；
    /// - `InterruptedTurn::SyntheticToolResults`：合成结果已经由恢复引擎写进
    ///   canonical，下一次正常 prompt 会带上它们，因此这里返回 `Ok(false)`（不额外发请求）。
    ///
    /// 返回 `true` 表示确实重放了一次。continuation 只交付一次：调用后
    /// [`Self::take_recovery_continuation`] 为 `None`。
    pub async fn resume_recovery_continuation(&self) -> Result<bool, AgentSessionError> {
        // I-02：执行权被拒（另一个 writer/执行者）时不得重放；否则会在别人的会话上
        // 追加 canonical 条目。
        if self.execution_refusal().is_some() {
            return Ok(false);
        }
        let Some(continuation) = self.take_recovery_continuation() else {
            return Ok(false);
        };
        match continuation {
            RecoveryContinuation::ReplayUser { entry_id, message } => {
                if self.core.recovery_replay_recorded(&entry_id) {
                    return Ok(false);
                }
                // 两阶段：先写 intent（计划重放），成功启动并完成后再写 dispatched。
                // 若 `start_run` 失败，只剩 intent；下次启动仍可重试，不会被永久抑制。
                // 反过来，若进程在 run 中途被杀，canonical 里的 assistant/tool_call 会让
                // 分类变成 InterruptedTurn，走合成结果而不是再次重放 user。
                if !self.core.recovery_replay_intent_recorded(&entry_id) {
                    self.core.record_recovery_replay_intent(&entry_id)?;
                }
                self.core
                    .start_recovery_replay(message, entry_id.clone())
                    .await?;
                self.core.record_recovery_replay(&entry_id)?;
                Ok(true)
            }
            RecoveryContinuation::SyntheticToolResults { .. } => Ok(false),
        }
    }

    /// 连续性接线是否启用。
    pub fn continuity_enabled(&self) -> bool {
        self.core.continuity.is_some()
    }

    /// 连续性接线的诊断（执行所有权拒绝、checkpoint/ledger 失败）。
    pub fn continuity_diagnostics(&self) -> Vec<String> {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| {
                let mut diagnostics = self.core.config_diagnostics();
                diagnostics.extend(continuity.diagnostics());
                diagnostics
            })
            .unwrap_or_default()
    }

    /// 当前采集的验收执行记录。
    pub fn acceptance_records(&self) -> Vec<crate::acceptance::ExecutionRecord> {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| continuity.execution_records())
            .unwrap_or_default()
    }

    /// 用当前采集的执行记录判定 acceptance criteria。
    ///
    /// 未启用连续性接线时返回一个空上下文：所有 criteria 都是 `Unverified`（绝不静默
    /// 通过）。
    pub fn evaluate_acceptance(&self, criteria: &[String]) -> crate::acceptance::AcceptanceReport {
        let workdir = PathBuf::from(&self.core.cwd);
        match &self.core.continuity {
            Some(continuity) => continuity.evaluate(criteria, &workdir),
            None => crate::acceptance::evaluate_acceptance(
                criteria,
                &crate::acceptance::AcceptanceContext::new(&workdir, &[]),
            ),
        }
    }

    /// checkpoint manager（restore / prune 入口）；连续性关闭或 checkpoint 未启用时
    /// 返回 `None`。
    pub fn checkpoint_manager(&self) -> Option<&crate::checkpoint::CheckpointManager> {
        if self.core.side_active() {
            return None;
        }
        self.core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.checkpoint_manager())
    }

    /// 恢复最新 checkpoint。只还原“当前内容 == agent 最后一次写入”的文件；用户手改
    /// 过的文件进入 `skipped_user_edits`（调用方必须展示）。
    pub fn restore_checkpoint(
        &self,
    ) -> Result<Option<crate::checkpoint::RestoreReport>, crate::checkpoint::CheckpointError> {
        let Some(manager) = self.checkpoint_manager() else {
            return Ok(None);
        };
        let workdir = Path::new(&self.core.cwd);
        let ledger = manager.ledger(workdir)?;
        manager.restore(workdir, None, &ledger).map(Some)
    }

    /// List the workspace's checkpoints, subject to the configured display limit.
    pub fn list_checkpoints(
        &self,
    ) -> Result<Vec<crate::checkpoint::CheckpointListEntry>, crate::checkpoint::CheckpointError>
    {
        let Some(manager) = self.checkpoint_manager() else {
            return Ok(Vec::new());
        };
        let limit = self.core.continuity.as_ref().map(|runtime| {
            runtime
                .options()
                .checkpoint_retention
                .max_checkpoints_per_session
        });
        manager.list_checkpoints(&self.core.cwd, limit)
    }

    /// Restore a particular checkpoint by its full SHA or an unambiguous prefix.
    pub fn restore_checkpoint_at(
        &self,
        prefix: &str,
    ) -> Result<Option<crate::checkpoint::RestoreReport>, rewind::RewindError> {
        self.check_rewind_ready()?;
        let Some(manager) = self.checkpoint_manager() else {
            return Ok(None);
        };
        let workdir = Path::new(&self.core.cwd);
        let checkpoint = manager.resolve_checkpoint(workdir, prefix)?;
        let ledger = manager.ledger(workdir)?;
        let mut report = manager.restore(workdir, Some(&checkpoint.commit_sha), &ledger)?;
        report.checkpoint.commit = checkpoint.commit_sha;
        report.checkpoint.tree = checkpoint.tree_sha;
        report.checkpoint.last_touch_ms = checkpoint.created_at_ms;
        report.checkpoint.snapshots = checkpoint.snapshots;
        Ok(Some(report))
    }

    /// 后台任务管理器；连续性关闭或后台任务未启用时返回 `None`。
    pub fn background_task_manager(
        &self,
    ) -> Option<&Arc<crate::background::BackgroundTaskManager>> {
        self.core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
    }

    /// 启动一次后台任务；立即返回 task id，任务在 manager 拥有的 tokio task 中继续。
    ///
    /// 工作闭包必须是 `Send + 'static`（tokio::spawn 的约束）；会话本身是 `!Send`，
    /// 因此这个入口面向外部命令/网络工作，而不是递归驱动同一个 AgentSession。
    pub async fn start_background_task<F, Fut>(
        &self,
        mut spec: crate::background::BackgroundTaskSpec,
        work: F,
    ) -> Result<crate::background::BackgroundTaskHandle, crate::background::BackgroundTaskError>
    where
        F: FnOnce(crate::background::BackgroundTaskContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = crate::background::TaskOutcome> + Send + 'static,
    {
        let Some(manager) = self.background_task_manager() else {
            return Err(crate::background::BackgroundTaskError::NoRuntime);
        };
        if spec.scope_work_id.is_none() && spec.scope_work_uid.is_none() {
            let (active_work_id, active_work_uid) = self.core.active_notification_scope();
            if active_work_id.is_some() || active_work_uid.is_some() {
                spec.scope_work_id = active_work_id;
                spec.scope_work_uid = active_work_uid;
            } else if let Some(work_id) = spec.work_id {
                spec.scope_work_id = Some(work_id);
                spec.scope_work_uid = self.core.known_work_uid(crate::subagent::WorkId(work_id));
            }
        } else if let Some(work_id) = spec.scope_work_id
            && spec.scope_work_uid.is_none()
        {
            spec.scope_work_uid = self.core.known_work_uid(crate::subagent::WorkId(work_id));
        }
        manager.start(spec, work).await
    }

    /// 当前待投递的后台任务 terminal 通知数量（下一轮 run 开始时自动注入）。
    pub fn pending_background_notifications(&self) -> usize {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| continuity.pending_background_notifications())
            .unwrap_or(0)
    }

    /// 启动时先恢复后台任务，再清理已投递且超过保留期的终态输出。
    pub async fn sweep_background_tasks(
        &self,
    ) -> Result<Option<crate::background::SweepReport>, crate::background::BackgroundTaskError>
    {
        match self.background_task_manager() {
            Some(manager) => {
                let retention_ms = self
                    .core
                    .continuity
                    .as_ref()
                    .and_then(|continuity| continuity.options().background_retention_ms)
                    .unwrap_or(DEFAULT_BACKGROUND_RETENTION_MS);
                manager
                    .sweep_and_prune(Some(self.session_id().as_str()), retention_ms)
                    .await
                    .map(|(sweep, _prune)| Some(sweep))
            }
            None => Ok(None),
        }
    }

    /// 执行所有权拒绝原因（另一个存活进程持有本会话的执行 claim）。
    ///
    /// `Some` 时本会话不能执行 run，也不应该接管 durable 目录：另一个进程可能仍在
    /// 使用这些存储，`sweep`/`recover` 连目录租约都不该拿。
    pub fn execution_refusal(&self) -> Option<&str> {
        self.core.execution_refusal.as_deref()
    }

    /// 启动阶段 `recover_work` 的结果（由 `sdk::create_agent_session` 写入）。
    ///
    /// `None` 表示没有 durable Work 账本或尚未执行恢复；`Some(Ok(report))` 是成功
    /// （空报告表示没有遗留 Work）；`Some(Err(_))` 是恢复失败。
    pub fn work_recovery(
        &self,
    ) -> Option<Result<Option<crate::subagent::WorkRecoveryReport>, String>> {
        lock(&self.core.work_recovery).clone()
    }

    /// 记录启动恢复结果（`sdk` 启动阶段使用）。
    pub(crate) fn record_work_recovery(
        &self,
        outcome: Result<Option<crate::subagent::WorkRecoveryReport>, String>,
    ) {
        *lock(&self.core.work_recovery) = Some(outcome);
    }

    /// 追加一条连续性诊断（启动 sweep 失败等），与 `continuity_diagnostics()` 同源。
    pub(crate) fn record_continuity_diagnostic(&self, message: String) {
        if let Some(continuity) = &self.core.continuity {
            continuity.push_diagnostic(message);
        }
    }

    /// 会话级 Work 账本；连续性或 `continuity.work` 关闭时返回 `None`。
    pub fn durable_work_store(&self) -> Option<Arc<crate::subagent::DurableWorkStore>> {
        let store = self
            .core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.work_store().cloned())?;
        // 编排层 telemetry：每次取账本时把会话的 context 注入 store。span 是诊断，
        // 失败不影响账本提交；重复设置只是覆盖同一个 Arc。
        store.set_telemetry(self.core.telemetry.context());
        Some(store)
    }

    /// 当前会话的 Work 图视图；没有 durable 账本时返回 `None`。
    ///
    /// 视图不缓存状态：`refresh()` 从权威账本重建，事件流只是 best-effort 投影。
    pub fn work_graph_view(&self) -> Option<crate::subagent::WorkGraphView> {
        self.durable_work_store()
            .map(|store| crate::subagent::WorkGraphView::for_session(store, self.session_id()))
    }

    /// 所有可读会话的 Work 图集合视图；`skipped_sessions` 非零表示图不完整。
    pub fn work_graph_set_view(&self) -> Option<crate::subagent::WorkGraphView> {
        self.durable_work_store()
            .map(crate::subagent::WorkGraphView::all_sessions)
    }
}
