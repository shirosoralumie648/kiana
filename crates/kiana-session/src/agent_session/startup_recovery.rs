//! 在启动时回收子代理工作区、恢复 Work 并对账后台 Work。
//! 会话启动流程和后台任务取消入口使用这里的恢复逻辑。

use super::*;
use work_lifecycle::record_keeps_resume_anchor;

impl AgentSession {
    /// 启动阶段的子代理工作区回收（在 `recover_work` 之后调用）。
    ///
    /// 先从 Work 账本收集仍可能被恢复引用的进程 pid，交给 sweep 当作“仍在使用”：
    /// 崩溃遗留的可恢复 Work 的 worktree / 分支是 `resume_work` 继续运行的 cwd，
    /// 不能按“死 pid”回收。
    ///
    /// `.kiana/subagents` 工作区按仓库共享，因此扫描**所有会话**的记录，并且只在
    /// 账本完整可读时回收：没有 Work 账本，或某个会话目录被另一个存活进程持有/
    /// 打不开时，keep-set 可能漏掉其它会话仍在引用的工作区，宁可整个跳过。
    pub async fn sweep_subagent_workspaces(&self) {
        let Some(store) = self.durable_work_store() else {
            // 没有账本就无法区分“别的会话仍可恢复的工作区”和垃圾。
            return;
        };
        let (records, skipped) = match store.list_all_sessions().await {
            Ok(result) => result,
            // 账本损坏时不做回收：宁可留着工作区，也不能删掉可恢复的 worktree。
            Err(_) => return,
        };
        if skipped > 0 {
            // 部分扫描不等于完整账本：被别的进程持有的会话里可能仍有可恢复 Work。
            return;
        }
        let keep_pids = Self::sweep_keep_pids(&records);
        let state_dirs = Self::sweep_state_dirs(&records);
        self.core.sweep_subagent_workspaces(&keep_pids, &state_dirs);
    }

    /// 所有已经有过后继的 `(父会话, WorkId)`。出现后继即表示该锚点不再可恢复
    /// （“一个锚点只成功恢复一次”），除非后继又把 `resumedFrom` 还了回去。
    ///
    /// WorkId 由每个父会话的账本计数器独立分配：另一个会话里同一个数字是**另一个
    /// Work**。sweep 扫描所有会话，锚点判定必须按父会话隔离，否则别的会话的终态
    /// 后继会把本会话仍可恢复的记录误判成“已恢复”，工作区随即被当垃圾删掉。
    fn anchored_work_ids(
        records: &[crate::subagent::WorkRecord],
    ) -> std::collections::HashSet<(String, crate::subagent::WorkId)> {
        records
            .iter()
            .filter_map(|record| {
                record
                    .resumed_from
                    .map(|origin| (record.parent_session_id.clone(), origin))
            })
            .collect()
    }

    /// 记录是否仍可能被 `resume_work` 接受。
    ///
    /// Running 记录可以；崩溃落定的 `interrupted` 记录可以（前提是 `resumable`、
    /// 有 `sessionFile`，且还没有后继占用锚点）。这个条件同时给 keep-set 设了上界：
    /// 第一次恢复之后锚点不再被保留，keep 集合不会随会话寿命无限增长。
    fn work_may_be_resumed(
        record: &crate::subagent::WorkRecord,
        anchored: &std::collections::HashSet<(String, crate::subagent::WorkId)>,
    ) -> bool {
        use crate::subagent::WorkTerminal;

        if !record.is_terminal() {
            return true;
        }
        record.request.resumable
            && record.session_file().is_some()
            && !anchored.contains(&(record.parent_session_id.clone(), record.work_id))
            && matches!(
                record.terminal_result().map(|result| &result.terminal),
                Some(WorkTerminal::Failed { stop_reason, .. })
                    if stop_reason.as_deref() == Some("interrupted")
            )
    }

    /// 只读取子会话 JSONL 第一行（session header）里的 cwd。
    fn session_header_cwd(path: &std::path::Path) -> Option<String> {
        use std::io::{BufRead, BufReader, Read};

        const HEADER_LIMIT_BYTES: u64 = 64 * 1024;
        let file = std::fs::File::open(path).ok()?;
        let mut first_line = String::new();
        BufReader::new(file)
            .take(HEADER_LIMIT_BYTES)
            .read_line(&mut first_line)
            .ok()?;
        kiana_session_core::parse_session_entries(&first_line)
            .first()
            .and_then(|entry| entry.as_header())
            .and_then(|header| header.cwd.clone())
    }

    /// 记录关联的子会话若在隔离工作区里，返回其 ownership（含当前 pid/state_dir）。
    fn record_workspace_ownership(
        record: &crate::subagent::WorkRecord,
    ) -> Option<crate::subagent::IsolatedWorkspace> {
        let session_file = record.session_file()?;
        let cwd = Self::session_header_cwd(std::path::Path::new(session_file))?;
        crate::subagent::isolation::adopt_workspace(std::path::Path::new(&cwd))
    }

    /// 启动 sweep 的 keep-set：工作区仍可能被运行的或可恢复的 Work 引用。
    pub(super) fn sweep_keep_pids(records: &[crate::subagent::WorkRecord]) -> Vec<u32> {
        let anchored = Self::anchored_work_ids(records);
        // 锚点只在仍有未终态后继时被引用；后继已终态的原记录不会再被恢复，
        // 排除它们，keep 集合才不会随会话寿命无界增长。
        let live_anchors: std::collections::HashSet<(&str, crate::subagent::WorkId)> = records
            .iter()
            .filter(|record| !record.is_terminal())
            .filter_map(|record| {
                record
                    .resumed_from
                    .map(|origin| (record.parent_session_id.as_str(), origin))
            })
            .collect();
        let mut keep = records
            .iter()
            .filter(|record| {
                !record.is_terminal()
                    || live_anchors.contains(&(record.parent_session_id.as_str(), record.work_id))
            })
            .filter_map(|record| record.pid)
            .collect::<Vec<_>>();
        for record in records
            .iter()
            .filter(|record| Self::work_may_be_resumed(record, &anchored))
        {
            if let Some(pid) = record.pid {
                keep.push(pid);
            }
            // 失败的 resume 已把 ownership pid 刷新成另一个（可能已死的）进程；只按
            // Work 记录里的 pid 会漏掉这个工作区。按子会话 header 的 cwd 找到实际
            // ownership 记录，保留它当前的 pid。
            if let Some(pid) = Self::record_workspace_ownership(record)
                .and_then(|workspace| workspace.ownership().pid)
            {
                keep.push(pid);
            }
        }
        keep.sort_unstable();
        keep.dedup();
        keep
    }

    /// 隔离状态目录：记录里声明的自定义 `state_dir`，加上从子会话 header 推导出的
    /// ownership 目录（两者都要 sweep）。
    ///
    /// header 要等首条消息落盘才存在；`begin`/`attach_session` 之后、首条消息之前
    /// 崩溃的 Work 只能靠记录里的 `isolationStateDir` 找到它的自定义目录。
    pub(super) fn sweep_state_dirs(
        records: &[crate::subagent::WorkRecord],
    ) -> Vec<std::path::PathBuf> {
        records
            .iter()
            .flat_map(|record| {
                record
                    .isolation_state_dir
                    .iter()
                    .cloned()
                    .chain(
                        Self::record_workspace_ownership(record)
                            .map(|workspace| workspace.ownership().state_dir.clone()),
                    )
                    .chain(Self::default_isolation_state_dir(record))
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// 隔离工作区默认落在 `<workdir>/.kiana/subagents`。ownership 记录丢失、或崩溃
    /// 发生在子会话 header 落盘前时，`record_workspace_ownership` 找不到 cwd，sweep
    /// 必须还能按记录里声明的工作目录扫到默认状态目录，否则 worktree/clone 会一直
    /// 留在仓库里。Shared 不创建任何资源，不加入扫描集。
    fn default_isolation_state_dir(
        record: &crate::subagent::WorkRecord,
    ) -> Option<std::path::PathBuf> {
        use crate::subagent::IsolationMode;

        if !matches!(
            record.request.isolation,
            Some(IsolationMode::Worktree | IsolationMode::CowClone)
        ) {
            return None;
        }
        record.request.workdir.as_deref().map(|workdir| {
            std::path::Path::new(workdir)
                .join(".kiana")
                .join("subagents")
        })
    }

    /// 启动时 sweep 本会话遗留的 Work。
    ///
    /// - 默认 `recovery=fail`：把崩溃遗留的 Running 记录落定为
    ///   `Failed { stopReason: "interrupted" }`，保留 `sessionFile` 供审计。
    /// - `recovery=resume`：不自动重放，返回 `resumable` 列表并保持 Running；
    ///   由宿主显式决定是否继续（Phase 1b 的 `resume_work`）。
    /// - pid 仍存活或进程内活任务登记表命中的记录跳过。
    pub async fn recover_work(
        &self,
    ) -> Result<Option<crate::subagent::WorkRecoveryReport>, crate::subagent::WorkStoreError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkResult, WorkStore as _};
        use crate::subagent::work_store::work_is_live;

        let Some(store) = self.durable_work_store() else {
            return Ok(None);
        };
        let parent_session_id = self.session_id();
        let records = store.list_recoverable(&parent_session_id).await?;
        let now = SystemWorkClock.now_ms();
        // P3：审批事实先于 RecoveryPlan 的终态化。未决审批保留非终态；已拒绝/过期
        // 让同一个 Run 落定；已批准未执行的保持 `awaiting_approval` 可见，不自动重放。
        let approvals = crate::approval_broker::fold_approvals(&self.core.branch(), now);
        let mut report = crate::subagent::WorkRecoveryReport::default();
        for record in records {
            // 能读到账本就证明本进程持有该会话的目录租约，另一个存活进程没有在写；
            // 因此只有本进程的活登记才算“仍在运行”。用 `kill(pid, 0)` 会因 pid 复用
            // 把崩溃的 Work 永久当成活的。
            let alive = record.pid == Some(std::process::id())
                && work_is_live(&parent_session_id, record.work_id, &record.run_id);
            if alive {
                report.skipped_live.push(record.work_id);
                continue;
            }
            if let Some(view) = approvals.iter().find(|view| {
                view.record.work_id == record.work_id.0 && view.record.run_id == record.run_id.0
            }) {
                match view.status {
                    crate::approval_broker::ApprovalStatus::Pending
                    | crate::approval_broker::ApprovalStatus::ApprovedPendingExecution => {
                        if view.status
                            == crate::approval_broker::ApprovalStatus::ApprovedPendingExecution
                        {
                            let executions = crate::approval_broker::fold_executions(
                                &self.core.branch(),
                            );
                            if let Some(facts) =
                                executions.get(&view.record.approval_id)
                            {
                                let unresolved = (facts.dispatched && !facts.result_recorded)
                                    || facts.result_recorded;
                                if unresolved && !facts.outcome_unknown {
                                    // APR-02：已批准且执行阶段事实不完整。禁止自动重放：
                                    // 写 outcome_unknown，把 Work 置为需要人工对账。
                                    let recorded = self.core.record_approval_execution(
                                        &view.record.approval_id,
                                        "outcome_unknown",
                                        serde_json::json!({
                                            "reason": "process lost around approval execution",
                                            "toolCallId": view.record.tool_call_id,
                                            "dispatched": facts.dispatched,
                                            "resultRecorded": facts.result_recorded,
                                        }),
                                    );
                                    if recorded.is_ok()
                                        && store
                                            .set_work_state(
                                                &parent_session_id,
                                                record.work_id,
                                                &[
                                                    crate::subagent::work_store::WorkLifecycle::AwaitingApproval,
                                                    crate::subagent::work_store::WorkLifecycle::Running,
                                                ],
                                                crate::subagent::work_store::WorkLifecycle::NeedsManualReconciliation,
                                            )
                                            .await
                                            .is_ok()
                                    {
                                        self.core.invalidate_work_scope();
                                        report.needs_reconciliation.push(record.work_id);
                                        continue;
                                    }
                                }
                            }
                        }
                        report.awaiting_approval.push(record.work_id);
                        continue;
                    }
                    crate::approval_broker::ApprovalStatus::Denied
                    | crate::approval_broker::ApprovalStatus::Expired => {
                        // 纯派生的过期（尚无 decision 事实）先补写 expired 决定；
                        // 已有决定（拒绝或另一进程的过期）直接对账 Run 终态。
                        if view.decision.is_none()
                            && self
                                .core
                                .expire_approval(&view.record.approval_id)
                                .await
                                .is_ok()
                        {
                            report.terminalized.push(record.work_id);
                            continue;
                        }
                        let stop_reason =
                            if view.status == crate::approval_broker::ApprovalStatus::Expired {
                                "approval_expired"
                            } else {
                                "approval_denied"
                            };
                        let result = crate::subagent::WorkResult {
                            protocol: crate::subagent::WORK_PROTOCOL_VERSION,
                            work_id: record.work_id,
                            run_id: Some(record.run_id.clone()),
                            terminal: crate::subagent::WorkTerminal::Failed {
                                error: format!(
                                    "work {} run {} failed: {stop_reason}",
                                    record.work_id.0, record.run_id.0
                                ),
                                stop_reason: Some(stop_reason.to_string()),
                            },
                            usage: crate::subagent::WorkUsage::default(),
                            acceptance: None,
                            evidence: Vec::new(),
                            session_file: record.session_file().map(str::to_string),
                            isolation: None,
                            review_gate: None,
                            started_at_ms: record.created_at_ms,
                            finished_at_ms: now,
                        };
                        if store.finish(&parent_session_id, &result).await.is_ok() {
                            report.terminalized.push(record.work_id);
                        }
                        continue;
                    }
                }
            }
            match record.request.recovery {
                crate::subagent::WorkRecovery::Fail => {
                    let result = WorkResult::interrupted(
                        &record.request,
                        "work interrupted: process lost",
                        record.session_file().map(str::to_string),
                        record.created_at_ms,
                        now,
                    );
                    if Self::terminalize_recovered_work(&store, &parent_session_id, &record, result)
                        .await?
                    {
                        report.terminalized.push(record.work_id);
                    }
                }
                crate::subagent::WorkRecovery::Resume => {
                    // Phase 1b 的显式恢复要求 `sessionFile` 存在。崩溃发生在
                    // `attach_session` 之前的记录没有 transcript，永远无法 resume；
                    // 留在账本里只会让宿主反复拿到不可执行的 id，按中断落定。
                    if record.request.resumable && record.session_file().is_some() {
                        report.resumable.push(record.work_id);
                    } else {
                        let result = WorkResult::interrupted(
                            &record.request,
                            "work interrupted: process lost and no resumable session file",
                            record.session_file().map(str::to_string),
                            record.created_at_ms,
                            now,
                        );
                        if Self::terminalize_recovered_work(
                            &store,
                            &parent_session_id,
                            &record,
                            result,
                        )
                        .await?
                        {
                            report.terminalized.push(record.work_id);
                        }
                    }
                }
            }
        }
        // 修补“finish 已提交、release_resume 尚未提交”之间崩溃留下的后继。释放放在
        // 落定 Running 记录之后：本轮刚被落定的 tip 也要能在同一轮里逐层归还整条
        // 死链，而不是等下一次启动。每一轮重新读取账本，直到没有记录可再释放。
        // `release_resume` 还会在事务内复查该记录是否仍被后继占用，并发 `begin`
        // 无法从两轮之间插入新的占用。
        //
        // 只有 `Success` 与“仍可恢复的 interrupted tip”保留锚点（见
        // `record_keeps_resume_anchor`）：前者是“一个锚点只成功恢复一次”，后者保证
        // 同一 lineage 只有一个可恢复记录。其余终态都必须归还，否则原记录永久不可
        // 重试。
        loop {
            let all_records = store.list_for_session(&parent_session_id).await?;
            let mut released_any = false;
            for record in &all_records {
                if !record.is_terminal()
                    || record.resumed_from.is_none()
                    || record_keeps_resume_anchor(record)
                {
                    continue;
                }
                if store
                    .release_resume(&parent_session_id, record.work_id, &record.run_id)
                    .await?
                {
                    released_any = true;
                }
            }
            if !released_any {
                break;
            }
        }
        // 后台 Work 的两条账在这里对齐：Work 记录是权威状态，task 记录只是本次
        // attempt 的输出/通知载体。对账必须在 background sweep 之前，否则 sweep 会
        // 把“Work 已成功、task 记录尚未 finish”的崩溃窗口误报成 interrupted。
        self.reconcile_background_work(&store, &parent_session_id)
            .await;
        Ok(Some(report))
    }

    /// 启动恢复的后台对账：把 Work 账本的权威终态写回对应的后台 attempt。
    ///
    /// 正常路径在 Work terminal 提交之后才调用 `finish_task`；进程在两次提交之间
    /// 崩溃时 task 记录会停在 Running，而 Work 记录已经是终态。这里按 Work 结果补齐
    /// （`finish_task` 幂等，task 已终态时是 no-op）。
    ///
    /// 仍在运行的记录（本进程活登记命中）不碰。`recovery=resume` 留下的可恢复
    /// Running 记录没有执行者：本次 attempt 以 `process_lost` 关闭，宿主之后仍可用
    /// `resume_work` 开一个新的前台 Work。
    async fn reconcile_background_work(
        &self,
        store: &crate::subagent::DurableWorkStore,
        parent_session_id: &str,
    ) {
        use crate::subagent::work::WorkStore as _;

        let Some(manager) = self.background_task_manager() else {
            return;
        };
        let records = match store.list_for_session(parent_session_id).await {
            Ok(records) => records,
            Err(error) => {
                self.record_continuity_diagnostic(format!(
                    "work background reconciliation failed: {error}"
                ));
                return;
            }
        };
        for record in records {
            let Some(task_id) = record.background_task_id.as_deref() else {
                continue;
            };
            let alive = record.pid == Some(std::process::id())
                && crate::subagent::work_store::work_is_live(
                    parent_session_id,
                    record.work_id,
                    &record.run_id,
                );
            if alive {
                continue;
            }
            let outcome = match record.terminal_result() {
                Some(result) => Self::background_task_outcome(result),
                None => Self::background_attempt_interrupted(),
            };
            if let Err(error) = manager.finish_task(task_id, outcome).await {
                self.record_continuity_diagnostic(format!(
                    "background task `{task_id}` reconciliation failed: {error}"
                ));
            }
        }

        // 反向对账：journal 已有 workBacked attempt，但 Work 账本没有对应的
        // `backgroundTaskId`（崩溃发生在 journal Running 之后、begin/attach 之前）。
        // 只处理 Running 且已无执行者的记录。
        let attempts = match manager.list(parent_session_id).await {
            Ok(records) => records,
            Err(error) => {
                self.record_continuity_diagnostic(format!(
                    "background attempt reconciliation failed: {error}"
                ));
                return;
            }
        };
        for attempt in attempts {
            if attempt.is_terminal() || !attempt.work_backed {
                continue;
            }
            if crate::background::record_is_live(&attempt) {
                continue;
            }
            // 旧记录没有 workId 字段：从 `work:<id>` 的 turn id 兜底解析；runId
            // 缺失时按 workId 配对（升级前写入的 attempt 只能这样恢复）。
            let parsed_work_id = attempt
                .work_id
                .or_else(|| attempt.parent_turn_id.strip_prefix("work:")?.parse().ok());
            let Some(work_id) = parsed_work_id else {
                continue;
            };
            let run_id = attempt.run_id.as_deref();
            let work = match store
                .load(parent_session_id, crate::subagent::WorkId(work_id))
                .await
            {
                Ok(work) => work,
                Err(error) => {
                    self.record_continuity_diagnostic(format!(
                        "background attempt `{}` reconciliation failed: {error}",
                        attempt.task_id
                    ));
                    continue;
                }
            };
            let outcome = match work {
                Some(work) if run_id.is_none_or(|run_id| work.run_id.0 == run_id) => {
                    if work.background_task_id.as_deref() == Some(attempt.task_id.as_str()) {
                        // 已由 Work→task 方向处理。
                        continue;
                    }
                    match work.terminal_result() {
                        Some(result) => Self::background_task_outcome(result),
                        None => {
                            let alive = work.pid == Some(std::process::id())
                                && crate::subagent::work_store::work_is_live(
                                    parent_session_id,
                                    work.work_id,
                                    &work.run_id,
                                );
                            if alive {
                                continue;
                            }
                            Self::background_attempt_interrupted()
                        }
                    }
                }
                // Work 从未 begin，或该 id 已被另一个 run 占用：这个 attempt 不会
                // 再有权威终态。Queued 与会话重开后仍无 Work 的记录标记
                // `never_started`，与执行中丢失区分，避免宿主误以为有副作用发生。
                _ if attempt.status == crate::background::BackgroundTaskStatus::Queued => {
                    Self::background_attempt_never_started()
                }
                _ => Self::background_attempt_interrupted(),
            };
            if let Err(error) = manager.finish_task(&attempt.task_id, outcome).await {
                self.record_continuity_diagnostic(format!(
                    "background attempt `{}` reconciliation failed: {error}",
                    attempt.task_id
                ));
            }
        }
    }

    /// 取消后台任务。
    pub async fn cancel_background_task(
        &self,
        task_id: &str,
    ) -> Result<bool, crate::background::BackgroundTaskError> {
        match self.background_task_manager() {
            Some(manager) => manager.cancel(task_id).await,
            None => Err(crate::background::BackgroundTaskError::TaskNotFound(
                task_id.to_string(),
            )),
        }
    }
}
