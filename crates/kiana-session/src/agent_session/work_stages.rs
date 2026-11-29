//! 执行声明式 Work 阶段，管理阶段预算并收尾。
//! Work 生命周期和会话恢复入口使用这里的执行与收尾方法。

use super::*;

use super::work_lifecycle::terminal_keeps_resume_anchor;

impl AgentSession {
    /// 顺序执行声明式 stage 流水线。
    ///
    /// 每个 stage 都是一次独立子代理运行（owner 定义、独立会话），共享父 cwd；
    /// artifact 通过提示词传递，`yield` 契约由 `stages` 派生。最后一个 stage 的
    /// transcript 与全部 usage/receipt/执行记录汇总成 Work 的 outcome。
    ///
    /// 所有失败路径都**合成**终态返回而不是抛错：已完成 stage 的 usage、receipt、
    /// 执行记录与 transcript 必须保留，Work 级 acceptance 也必须在每条路径上用
    /// 宿主声明的 criteria 判定（stage 自己的 exit-criteria 报告不能进 WorkResult）。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_staged_work(
        &self,
        request: &crate::subagent::WorkRequest,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: String,
        cancel: tokio_util::sync::CancellationToken,
        deadline: Option<std::time::Instant>,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        started_at_ms: u64,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        use crate::agent_definition::StageArtifact;
        use crate::subagent::{SubagentTerminal, SubagentTerminalState, SubagentUsage};

        let Some(stages) = definition
            .stages
            .clone()
            .filter(|stages| !stages.is_empty())
        else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("agent `{}` has no stages", definition.name),
            });
        };
        let total = stages.len();
        let mut artifacts: std::collections::BTreeMap<StageArtifact, kiana_ai::types::JsonValue> =
            std::collections::BTreeMap::new();
        let mut usage = SubagentUsage::default();
        let mut receipts: Vec<crate::subagent::ToolReceipt> = Vec::new();
        let mut executions: Vec<crate::acceptance::ExecutionRecord> = Vec::new();
        // 每个 stage runtime 的 receipt.seq 都从 1 开始；直接串联会让 `tests_passed`
        // 的“最新一次匹配”选中前一个 stage 的旧执行。跨 stage 重新编号成单调序列。
        let mut next_execution_seq = 1u64;
        // 证据（receipts）与执行记录是两套独立视图，同样必须跨 stage 单调。
        let mut next_receipt_seq = 1u64;
        // Work 级 token 预算跨 stage 共享；记录前面 stage 已消耗的可计费 token。
        let mut work_budget_used = 0u64;
        let mut last_outcome: Option<crate::subagent::SubagentRunOutcome> = None;
        let mut last_session_file: Option<String> = None;
        // staged review 的严重度门禁（ADR-009）：跨 stage 累积，收尾时统一应用。
        let mut review_gate = crate::subagent::stages::ReviewGateSummary::default();

        for (index, stage) in stages.iter().enumerate() {
            // 取消/超时后不再为后续 stage 解析 owner、准备运行时。准备失败会被合成
            // 为 Failed，把已经发生的取消/超时改写成失败终态；这里直接按取消收尾，
            // 由 `finish_work_outcome` 决定最终是 Cancelled 还是 TimedOut。
            if cancel.is_cancelled() {
                let terminal =
                    SubagentTerminalState::with_terminal(SubagentTerminal::Cancelled, None);
                return Ok(self.finalize_staged_outcome(
                    request,
                    last_outcome.take(),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            // owner 定义不递归执行自己的 `stages`；owner 名不存在时由加载器报错。
            // 未显式指定 owner 的 review stage 缺省使用只读内建 reviewer（ADR-009），
            // 不能落回可能带写/执行工具的声明者。
            let owner_name = stage
                .owner
                .as_deref()
                .or_else(|| crate::subagent::stages::default_stage_owner(stage));
            let mut owner = match match owner_name {
                Some(owner) if owner != definition.name => self.load_subagent_definition(owner),
                _ => Ok(definition.clone()),
            } {
                Ok(owner) => owner,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            owner.stages = None;
            // 与启动前预检使用同一个有效隔离值：运行时 override 优先于 owner 声明。
            // staged 流水线无法为单个 stage 建工作区，因此有效值必须是 shared；只看
            // `owner.isolation` 会让 `isolation=worktree` 的定义 + 运行时 shared
            // override 通过预检后在第一个 stage 才失败。
            let effective_isolation = runtime_options.isolation.unwrap_or(owner.isolation);
            if effective_isolation != crate::subagent::IsolationMode::Shared {
                let terminal = SubagentTerminalState::failed(format!(
                    "stage `{}` owner `{}` requires isolation={}; staged workflows require shared isolation",
                    stage.name, owner.name, effective_isolation
                ));
                return Ok(self.finalize_staged_outcome(
                    request,
                    last_outcome.take(),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            if let Some(max_turns) = stage.budget.max_turns {
                owner.max_turns = Some(max_turns);
            }
            let model = match self.resolve_subagent_model(&owner) {
                Ok(model) => model,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            let mut options = runtime_options.clone();
            // 每个 stage 独立会话；调用方固定的 id 会在 stage 之间冲突。
            options.session_id = None;
            options.sidechain_id = None;
            // stage 共享父 cwd（owner 的隔离声明已在上方校验为 shared）。
            options.isolation = Some(crate::subagent::IsolationMode::Shared);
            options.token_budget = Self::staged_stage_token_budget(
                stage.budget.token_budget,
                runtime_options.token_budget,
                work_budget_used,
            );
            options.acceptance_criteria = stage.exit_criteria.clone();
            options.yield_contract = Some(crate::subagent::stages::stage_yield_contract(stage));
            let runtime = match self.prepare_subagent(owner, options) {
                Ok(runtime) => std::sync::Arc::new(runtime),
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            let execution_runtime = std::sync::Arc::clone(&runtime);
            let stage_cancel = cancel.child_token();
            let stage_timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stage_timer = match stage.budget.timeout_seconds {
                Some(seconds) => {
                    let now = std::time::Instant::now();
                    match now.checked_add(std::time::Duration::from_secs(seconds)) {
                        // 只有严格早于 Work 截止时间的 stage deadline 才单独 arm：
                        // 两个定时器落在同一 Instant 时，谁先被调度谁就把终态改写成
                        // 自己的 reason/预算归属。Work 截止时间不晚于 stage 时，超时
                        // 归 Work 级，由 `finish_work_outcome` 统一映射。
                        Some(stage_deadline)
                            if Self::stage_deadline_precedes_work(stage_deadline, deadline) =>
                        {
                            let timed_out = std::sync::Arc::clone(&stage_timed_out);
                            let token = stage_cancel.clone();
                            Some(tokio::spawn(async move {
                                tokio::time::sleep_until(tokio::time::Instant::from_std(
                                    stage_deadline,
                                ))
                                .await;
                                timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                                token.cancel();
                            }))
                        }
                        Some(_) => None,
                        None => {
                            self.record_continuity_diagnostic(format!(
                                "stage `{}` timeout {}s exceeds the clock range; \
                                 running without a stage deadline",
                                stage.name, seconds
                            ));
                            None
                        }
                    }
                }
                None => None,
            };
            let stage_prompt = crate::subagent::stages::build_stage_prompt(
                &prompt, stage, index, total, &artifacts,
            );
            let run = self
                .run_prepared_subagent(runtime, model, stage_prompt, Some(stage_cancel))
                .await;
            if let Some(timer) = stage_timer {
                timer.abort();
            }
            let mut outcome = match run {
                Ok(outcome) => outcome,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            work_budget_used = work_budget_used.saturating_add(
                outcome
                    .usage
                    .input_tokens
                    .saturating_add(outcome.usage.output_tokens)
                    .saturating_add(outcome.usage.cache_read_tokens)
                    .saturating_add(outcome.usage.cache_write_tokens),
            );
            usage.add_snapshot(&outcome.usage);
            // 每个 stage 的 receipt.seq 也从 1 开始；直接拼接会让 Work evidence 出现
            // 重复序号，审计无法排序/去重。与 execution seq 一样跨 stage 重新编号。
            for receipt in &mut outcome.receipts {
                receipt.seq = next_receipt_seq;
                next_receipt_seq = next_receipt_seq.saturating_add(1);
                receipts.push(receipt.clone());
            }
            let mut stage_executions = execution_runtime.execution_records();
            for execution in &mut stage_executions {
                execution.receipt.seq = next_execution_seq;
                next_execution_seq = next_execution_seq.saturating_add(1);
            }
            executions.extend(stage_executions);
            if let Some(file) = outcome.session_file.clone() {
                last_session_file = Some(file);
            }

            // Review gate：产出即持久化，不等 stage 终态或 exit-criteria 判定。stage
            // 已经 yield 的 findings 不能因为自身随后失败、取消或超时而丢失；写入后
            // 严格回读，缺失/非法/陈旧都按 reject。
            match crate::subagent::stages::review_findings_from_output(
                stage,
                outcome.output.as_ref(),
            ) {
                Ok(None) => {}
                Ok(Some(findings)) => {
                    // 即使随后 persist 失败，finding 也已经进入门禁汇总：Work 本来
                    // 就会因 persist 失败而失败，汇总保证审计视图不丢。
                    review_gate.observe(&findings);
                    if let Err(message) = crate::subagent::stages::persist_review(
                        std::path::Path::new(&self.core.cwd),
                        &self.session_id(),
                        request.work_id,
                        &request.run_id,
                        stage,
                        &findings,
                        started_at_ms,
                        clock.now_ms(),
                    ) {
                        outcome.output =
                            Some(crate::subagent::stages::artifacts_to_json(&artifacts));
                        let terminal =
                            SubagentTerminalState::failed(format!("review rejected: {message}"));
                        return Ok(self.finalize_staged_outcome(
                            request,
                            Some(outcome),
                            Some(terminal),
                            usage,
                            receipts,
                            &executions,
                            last_session_file,
                            &review_gate,
                        ));
                    }
                }
                Err(message) => {
                    let terminal = SubagentTerminalState::failed(message);
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            }

            // stage 预算超时：把这次运行标成 TimedOut（Work 级取消/超时保持原终态）。
            if Self::stage_deadline_won(
                stage_timed_out.load(std::sync::atomic::Ordering::SeqCst),
                cancel.is_cancelled(),
                outcome.terminal.terminal,
            ) {
                let terminal = SubagentTerminalState::with_terminal(
                    SubagentTerminal::TimedOut,
                    Some(format!(
                        "stage `{}` timed out after {}s",
                        stage.name,
                        stage.budget.timeout_seconds.unwrap_or_default()
                    )),
                );
                return Ok(self.finalize_staged_outcome(
                    request,
                    Some(outcome),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            match outcome.terminal.terminal {
                SubagentTerminal::Cancelled
                | SubagentTerminal::TimedOut
                | SubagentTerminal::PollingTimedOut => {
                    // Work 级取消或超时：保留原始终态，后续 stage 不再执行。
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        None,
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
                SubagentTerminal::Failed => {
                    let error = outcome
                        .terminal
                        .error
                        .clone()
                        .unwrap_or_else(|| "subagent failed".to_string());
                    outcome.terminal.error = Some(format!("stage `{}`: {error}", stage.name));
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        None,
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
                SubagentTerminal::Completed => {}
            }
            // exit criteria 是硬门禁：声明了 criteria 时 `Passed` 才算通过；`Unverified`
            // 表示无法确定性判定，不能静默放行。
            if !stage.exit_criteria.is_empty() {
                let status = outcome.acceptance.as_ref().map(|report| report.status);
                if status != Some(crate::acceptance::AcceptanceStatus::Passed) {
                    let (label, details) = match (status, outcome.acceptance.as_ref()) {
                        (Some(crate::acceptance::AcceptanceStatus::Failed), Some(report)) => (
                            "failed",
                            report
                                .leaves
                                .iter()
                                .filter(|leaf| leaf.checked && !leaf.holds)
                                .map(|leaf| leaf.criterion.clone())
                                .collect::<Vec<_>>(),
                        ),
                        (Some(_), Some(report)) => ("unverified", report.unchecked.clone()),
                        _ => ("unverified", stage.exit_criteria.clone()),
                    };
                    let terminal = SubagentTerminalState::failed(format!(
                        "stage `{}` exit criteria {label}: {}",
                        stage.name,
                        if details.is_empty() {
                            "no criterion could be evaluated".to_string()
                        } else {
                            details.join("; ")
                        }
                    ));
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            }
            let produced = match crate::subagent::stages::collect_stage_artifacts(
                stage,
                outcome.output.as_ref(),
            ) {
                Ok(produced) => produced,
                Err(message) => {
                    let terminal = SubagentTerminalState::failed(message);
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            for (artifact, value) in produced {
                artifacts.insert(artifact, value);
            }
            // review.json 已在 stage 收尾时持久化（见上面的产出即持久化）。
            last_outcome = Some(outcome);
        }

        let Some(outcome) = last_outcome else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("agent `{}` has no stages", definition.name),
            });
        };
        let mut outcome = self.finalize_staged_outcome(
            request,
            Some(outcome),
            None,
            usage,
            receipts,
            &executions,
            last_session_file,
            &review_gate,
        );
        outcome.output = Some(crate::subagent::stages::artifacts_to_json(&artifacts));
        Ok(outcome)
    }

    /// stage 循环的早退收尾：保留已累积的 usage / receipt / 执行记录与最后一个
    /// stage 的 transcript，并用 Work 级 criteria 重新判定 acceptance。
    ///
    /// `terminal` 为 `Some` 时替换终态；为 `None` 时保留 outcome 原终态（取消/超时/
    /// stage 自身失败）。stage 自己的 exit-criteria 报告不能进 WorkResult：宿主没有
    /// 声明那些 criteria。
    #[allow(clippy::too_many_arguments)]
    fn finalize_staged_outcome(
        &self,
        request: &crate::subagent::WorkRequest,
        outcome: Option<crate::subagent::SubagentRunOutcome>,
        terminal: Option<crate::subagent::SubagentTerminalState>,
        usage: crate::subagent::SubagentUsage,
        receipts: Vec<crate::subagent::ToolReceipt>,
        executions: &[crate::acceptance::ExecutionRecord],
        session_file: Option<String>,
        review_gate: &crate::subagent::stages::ReviewGateSummary,
    ) -> crate::subagent::SubagentRunOutcome {
        let acceptance = crate::acceptance::evaluate_acceptance(
            &request.acceptance_criteria,
            &crate::acceptance::AcceptanceContext::new(
                std::path::Path::new(&self.core.cwd),
                executions,
            ),
        );
        let mut outcome = outcome.unwrap_or_else(|| crate::subagent::SubagentRunOutcome {
            terminal: crate::subagent::SubagentTerminalState::failed("staged workflow failed"),
            messages: Vec::new(),
            usage,
            receipts: Vec::new(),
            output: None,
            acceptance: None,
            session_file: None,
            isolation: None,
            link: crate::subagent::SubagentLink::new(
                self.session_id(),
                format!("work:{}", request.work_id.0),
                format!("work:{}-sidechain", request.work_id.0),
                request.profile.clone(),
                request.depth,
            ),
            review_gate: None,
        });
        match terminal {
            Some(terminal) => outcome.terminal = terminal.with_usage(usage),
            None => outcome.terminal.usage = usage,
        }
        outcome.usage = usage;
        outcome.receipts = receipts;
        outcome.acceptance = Some(acceptance);
        outcome.session_file = session_file;
        outcome.review_gate = (!review_gate.is_empty()).then(|| review_gate.clone());
        // ADR-009：review 的 error finding 是阻断级。Cancelled / TimedOut / Failed
        // 是更高优先级的运行事实，只有“本来成功”的 Work 会被改写成 Failed。
        if review_gate.blocks()
            && outcome.terminal.terminal == crate::subagent::SubagentTerminal::Completed
        {
            let usage = outcome.terminal.usage;
            outcome.terminal =
                crate::subagent::SubagentTerminalState::failed(review_gate.blocking_message())
                    .with_usage(usage);
        }
        outcome
    }

    /// Work 运行的统一收尾：成功映射为 `WorkResult` 并落定；失败先归还恢复锚点，
    /// 再落一条失败记录。新建、恢复与 staged 流水线共用这条路径。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_work_outcome(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        started_at_ms: u64,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        seq: &mut u64,
        run: Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError>,
        timed_out: &std::sync::atomic::AtomicBool,
        cancel: Option<&tokio_util::sync::CancellationToken>,
        session_file: Option<String>,
        resumed_from: Option<crate::subagent::WorkId>,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{WorkEventKind, WorkResult, emit_work_event};

        let outcome = match run {
            Ok(outcome) => outcome,
            Err(error) => {
                // 先落定终态、再归还锚点。反过来会出现“Running 且已经没有锚点”
                // 的记录：它在 recovery=resume 下与原记录同时可恢复，两个 runtime
                // 会追加同一个 child JSONL。落定失败时保留锚点（交给启动恢复），
                // 终态写成功后才释放；释放失败会留下一个非 Success 终态，
                // `recover_work` 的修复会按同一策略再次归还。
                let finish_error = Self::finish_failed_work(
                    work_options,
                    request,
                    parent_session_id,
                    started_at_ms,
                    clock,
                    seq,
                    error.to_string(),
                    session_file,
                )
                .await;
                if finish_error.is_some() {
                    return Err(attach_work_store_error(error, finish_error));
                }
                let release_error = Self::release_resume_claim(
                    work_options,
                    request,
                    parent_session_id,
                    resumed_from,
                )
                .await;
                return Err(attach_work_store_error(error, release_error));
            }
        };
        let finished_at_ms = clock.now_ms();
        let mut result = WorkResult::from_outcome(request, &outcome, started_at_ms, finished_at_ms);
        // 外部取消优先于超时：两者同时触发时保留 Cancelled，不能把调用方
        // 主动取消伪装成超时。
        let parent_cancelled = cancel.is_some_and(|token| token.is_cancelled());
        result.terminal = apply_work_timeout(
            result.terminal,
            timed_out.load(std::sync::atomic::Ordering::SeqCst),
            parent_cancelled,
        );
        if work_options.store.is_some()
            && let Some(path) = result.session_file.as_deref()
            && std::path::Path::new(path).is_file()
        {
            let recorded = (|| -> Result<(), String> {
                let mut manager =
                    SessionManager::open(path, None, None).map_err(|error| error.to_string())?;
                let data = serde_json::to_value(&result).map_err(|error| error.to_string())?;
                manager
                    .append_custom_entry(recovery_protocol::RECOVERY_RUN_COMPLETION, Some(data))
                    .map_err(|error| error.to_string())?;
                Ok(())
            })();
            if let Err(message) = recorded {
                return Err(crate::subagent::SubagentError::Agent { message });
            }
        }
        // 事件是提交的投影（Phase 3）：先做终态 CAS，只有真的写入（或没有账本）
        // 才投影 Acceptance/Terminal。CAS 失败时 Work 仍是 Running，投影 Terminal
        // 会让事件流与权威记录分叉。
        let (finish_error, release_error) = match &work_options.store {
            Some(store) => {
                let finish_error =
                    work_finish_store_error(store.finish(parent_session_id, &result).await);
                // Success 与“仍可恢复的 interrupted tip”保留锚点；其余终态归还，
                // 否则 `recovery=resume` 的后继失败/取消/超时后原记录永久不可重试。
                let release_error = if finish_error.is_none()
                    && resumed_from.is_some()
                    && !terminal_keeps_resume_anchor(
                        &result.terminal,
                        request.resumable,
                        result.session_file.as_deref(),
                    ) {
                    store
                        .release_resume(parent_session_id, request.work_id, &request.run_id)
                        .await
                        .err()
                } else {
                    None
                };
                (finish_error, release_error)
            }
            None => (None, None),
        };
        if finish_error.is_none() {
            emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                WorkEventKind::AcceptanceEvaluated {
                    status: result
                        .acceptance
                        .as_ref()
                        .map(|acceptance| acceptance.report.status.as_str().to_string())
                        .unwrap_or_else(|| "unverified".to_string()),
                },
            );
            emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                WorkEventKind::Terminal {
                    status: result.terminal.status().to_string(),
                },
            );
        }
        let store_error = match (finish_error.map(|error| error.to_string()), release_error) {
            (None, None) => None,
            (Some(finish), None) => Some(finish),
            (None, Some(release)) => Some(release.to_string()),
            (Some(finish), Some(release)) => Some(format!("{finish}; {release}")),
        };
        Ok(crate::subagent::WorkRunOutcome {
            request: request.clone(),
            result,
            outcome,
            store_error,
        })
    }

    /// 给准备阶段的错误加上 stage 前缀（成功运行的失败走合成终态，不经过这里）。
    fn stage_run_error(
        stage: &str,
        error: crate::subagent::SubagentError,
    ) -> crate::subagent::SubagentError {
        crate::subagent::SubagentError::Agent {
            message: format!("stage `{stage}`: {error}"),
        }
    }

    /// stage 实际可用的 token 预算。
    ///
    /// 调用方声明的 Work 级预算跨 stage 共享：每个 stage 只能拿到扣除前面 stage
    /// 已消耗后的余额；stage 自己的预算只能进一步收紧，不能放大。
    pub(super) fn staged_stage_token_budget(
        stage_budget: Option<u64>,
        work_budget: Option<u64>,
        work_budget_used: u64,
    ) -> Option<u64> {
        let remaining = work_budget.map(|limit| limit.saturating_sub(work_budget_used));
        match (stage_budget, remaining) {
            (Some(stage), Some(remaining)) => Some(stage.min(remaining)),
            (Some(stage), None) => Some(stage),
            (None, Some(remaining)) => Some(remaining),
            (None, None) => None,
        }
    }

    /// stage 预算定时器是否真的决定了终态。
    ///
    /// stage 定时器只为**严格早于** Work 截止时间的预算 arm（见 `run_staged_work`），
    /// 因此两个定时器落在同一 Instant 时不会互相改写终态归属。定时器取消与 stage
    /// 收尾仍会竞争：已经 `Completed` 的运行（取消生效前已收尾）与 Work 级取消
    /// （host cancel / Work deadline）都优先于 stage 超时，否则会把成功结果或宿主
    /// 主动取消改写成 `TimedOut`，并丢掉已产出的 artifact。
    pub(super) fn stage_deadline_won(
        stage_timed_out: bool,
        work_cancelled: bool,
        terminal: crate::subagent::SubagentTerminal,
    ) -> bool {
        stage_timed_out
            && !work_cancelled
            && terminal != crate::subagent::SubagentTerminal::Completed
    }

    /// stage 预算是否严格早于 Work 截止时间（没有 Work 截止时间时总是由 stage 决定）。
    ///
    /// 相等也不行：两个定时器在同一 Instant 到期时谁先被调度取决于运行时，stage
    /// 先跑会把 Work 级超时改写成 stage 的 reason 与预算归属。
    pub(super) fn stage_deadline_precedes_work(
        stage_deadline: std::time::Instant,
        work_deadline: Option<std::time::Instant>,
    ) -> bool {
        work_deadline.is_none_or(|work| stage_deadline < work)
    }

    /// 后继在真正开始运行前失败时，把 `begin` 占用的恢复锚点还回去。
    ///
    /// `begin` 先于 `prepare` 是为了在账本事务里原子占用锚点（并发恢复只有一个
    /// 赢家）；但打开 transcript / 准备隔离工作区失败时这次后继从未执行，锚点若继续
    /// 被它占着，宿主就永远无法重试同一个原记录。
    async fn release_resume_claim(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        resumed_from: Option<crate::subagent::WorkId>,
    ) -> Option<crate::subagent::WorkStoreError> {
        resumed_from?;
        work_options
            .store
            .as_ref()?
            .release_resume(parent_session_id, request.work_id, &request.run_id)
            .await
            .err()
    }

    /// 在运行前失败时落定 Work 记录并发 Terminal 事件。
    #[allow(clippy::too_many_arguments)]
    async fn finish_failed_work(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        started_at_ms: u64,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        seq: &mut u64,
        message: String,
        session_file: Option<String>,
    ) -> Option<crate::subagent::WorkStoreError> {
        let mut result =
            crate::subagent::WorkResult::failure(request, message, started_at_ms, clock.now_ms());
        result.session_file = session_file;
        let finish_error = match &work_options.store {
            Some(store) => work_finish_store_error(store.finish(parent_session_id, &result).await),
            None => None,
        };
        // 与成功路径一致：只有终态 CAS 成功（或没有账本）才投影 Terminal。
        if finish_error.is_none() {
            crate::subagent::work::emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                crate::subagent::WorkEventKind::Terminal {
                    status: result.terminal.status().to_string(),
                },
            );
        }
        finish_error
    }
}
