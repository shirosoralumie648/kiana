//! 准备 Work 记录、处理后台结果并驱动 Work 生命周期。
//! 子代理会话入口和分阶段执行使用这里的运行逻辑和辅助函数。

use super::*;

impl AgentSession {
    /// `spawn_subagent_with_work` 与后台入口共用的预检。
    ///
    /// 这里只做“能否开始”的判定与记录构造，不运行任何子代理：执行所有权、store
    /// 回退、id 分配、请求校验、staged 边界都必须在创建后台任务之前同步失败。
    pub(super) async fn prepare_work(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        mut runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<PreparedWork, crate::subagent::SubagentError> {
        use crate::subagent::work::build_work_request;

        // 没有执行所有权时不能开新的 Work：`start_run` 会拒绝，durable 目录也可能
        // 属于另一个存活进程，claim 它会把对方正在使用的存储抢过来。
        if let Some(refusal) = self.execution_refusal() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("Cannot start a run: {refusal}"),
            });
        }
        let prompt = prompt.into();
        let parent_session_id = self.session_id();
        let mut work_options = work_options;
        // `recovery=resume` 的 Work 必须记在与 `resume_work` 默认读取的同一本账上：
        // 否则这里用进程内计数器发号、账本里却根本没有这条记录，后续 `resume_work`
        // 会拿着同一个数字去 durable 账本里恢复另一个 Work。显式注入的 store 仍然
        // 优先；默认 `recovery=fail` 路径保持 Phase 0 行为（没有显式 store 就不落账）。
        if work_options.recovery == crate::subagent::WorkRecovery::Resume
            && work_options.store.is_none()
        {
            work_options.store = self
                .durable_work_store()
                .map(|store| store as std::sync::Arc<dyn crate::subagent::WorkStore>);
            if work_options.store.is_none() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "work resume requires a durable work store".to_string(),
                });
            }
        }
        let mut request_options = work_options.clone();
        if let Some(store) = &work_options.store
            && request_options.work_id.is_none()
        {
            request_options.work_id = Some(
                store
                    .allocate_work_id(&parent_session_id)
                    .await
                    .map_err(work_store_subagent_error)?,
            );
        }
        let request = build_work_request(
            &definition,
            &runtime_options,
            &prompt,
            std::path::Path::new(&self.core.cwd),
            &request_options,
        );
        request
            .validate()
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: error.to_string(),
            })?;
        // P3：Work 声明 Interactive 时才注入 Broker；Headless 保持 Ask→Deny。
        match request.approval {
            crate::subagent::WorkApproval::Interactive => {
                runtime_options.approval = crate::subagent::SubagentApprovalMode::Interactive;
                runtime_options.approval_broker = Some(self.core.approval_broker_handle());
                runtime_options.approval_binding = Some(crate::approval_broker::ApprovalBinding {
                    work_uid: None,
                    work_id: request.work_id.0,
                    run_id: request.run_id.0.clone(),
                    profile_hash: request.profile_hash.clone(),
                });
            }
            crate::subagent::WorkApproval::Headless => {
                runtime_options.approval = crate::subagent::SubagentApprovalMode::Headless;
                runtime_options.approval_broker = None;
                runtime_options.approval_binding = None;
            }
        }
        if request.resumable && runtime_options.session_dir.is_none() {
            return Err(crate::subagent::SubagentError::Agent {
                message: "resumable work requires a persistent subagent session directory"
                    .to_string(),
            });
        }
        // Phase 2 的边界：staged Work 没有单一 transcript，无法把“恢复到第几个
        // stage”表达成一条记录；worktree 会为每个 stage 各建一份工作区，改动无法
        // 跨 stage 累积。这些约束在启动前拒绝，而不是运行到一半才发现。
        if let Some(stages) = &definition.stages {
            // 程序化构造的 `AgentDefinition` 不经过 `DefinitionBuilder::finish`：非法
            // stage 图（consume 未产出、produces 为空、重名）会带进运行。启动前按
            // 同一套规则校验，错误文本与定义加载路径一致。
            if let Err(message) = crate::agent_definition::validate_stages(stages) {
                return Err(crate::subagent::SubagentError::Agent { message });
            }
            if request.resumable {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work is not resumable; use recovery=fail".to_string(),
                });
            }
            let isolation = runtime_options.isolation.unwrap_or(definition.isolation);
            if isolation != crate::subagent::IsolationMode::Shared {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work requires isolation=shared".to_string(),
                });
            }
            if runtime_options.fork {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work does not support fork".to_string(),
                });
            }
            if runtime_options.session_id.is_some() || runtime_options.sidechain_id.is_some() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work creates one session per stage; fixed session ids are not supported"
                        .to_string(),
                });
            }
            if runtime_options.yield_contract.is_some() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work derives yield contracts from stages".to_string(),
                });
            }
        }
        let clock: std::sync::Arc<dyn crate::subagent::WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(crate::subagent::SystemWorkClock));
        // 记录先于生命周期构造：`createdAtMs` 必须与 `begin`、事件共用同一个时钟。
        let mut record = crate::subagent::WorkRecord::new(
            request.clone(),
            parent_session_id,
            Some(self.current_turn_id()),
            Some(std::process::id()),
            clock.now_ms(),
        );
        // 自定义隔离状态目录要在 `begin` 之前记进账本：子会话 header 要等首条消息
        // 才落盘，崩溃在这个窗口时 sweep 只能靠记录本身找到该目录。
        if let Some(state_dir) = &runtime_options.isolation_options.state_dir {
            record = record.with_isolation_state_dir(
                std::path::absolute(state_dir).unwrap_or_else(|_| state_dir.clone()),
            );
        }
        let launch = if definition.stages.is_some() {
            WorkLaunch::Stages {
                definition,
                runtime_options,
            }
        } else {
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            }
        };
        Ok(PreparedWork {
            request,
            record,
            prompt,
            work_options,
            launch,
        })
    }

    /// 把 Work 账本的权威终态映射成后台 attempt 的 `TaskOutcome`。
    ///
    /// 后台 task 记录不是权威状态：它只承载本次 attempt 的输出与通知。映射必须
    /// 覆盖 `WorkTerminal` 的全部变体，`Suspended`/`Skipped` 没有对应的 task 状态，
    /// 按失败上报并保留原因。
    pub(super) fn background_task_outcome(
        result: &crate::subagent::WorkResult,
    ) -> crate::background::TaskOutcome {
        use crate::background::{BackgroundTaskStatus, TaskOutcome, TaskUsage};
        use crate::subagent::WorkTerminal;

        let (status, reason, exit_code) = match &result.terminal {
            WorkTerminal::Success { .. } => (BackgroundTaskStatus::Completed, None, Some(0)),
            // 崩溃恢复落定的 Work 与 `recovery=fail` 共用 `Failed` 变体，靠
            // `stopReason=interrupted` 区分。后台 attempt 应报 Interrupted，而不是
            // 普通 Failed——两者在面板与通知里的恢复语义不同。
            WorkTerminal::Failed {
                stop_reason: Some(reason),
                ..
            } if reason == "interrupted" => (
                BackgroundTaskStatus::Interrupted,
                Some("process_lost".to_string()),
                None,
            ),
            WorkTerminal::Failed { error, .. } => {
                (BackgroundTaskStatus::Failed, Some(error.clone()), None)
            }
            WorkTerminal::Cancelled { reason } => (
                BackgroundTaskStatus::Cancelled,
                Some(reason.clone().unwrap_or_else(|| "cancelled".to_string())),
                None,
            ),
            WorkTerminal::TimedOut { reason } => {
                (BackgroundTaskStatus::TimedOut, reason.clone(), None)
            }
            WorkTerminal::Suspended { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
            WorkTerminal::Skipped { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
        };
        let output = match &result.terminal {
            WorkTerminal::Success {
                output: Some(value),
            } => format!(
                "{}\n",
                kiana_json::stringify(&kiana_json::normalize_numbers(value.clone()))
            ),
            _ => String::new(),
        };
        TaskOutcome {
            status,
            reason,
            exit_code,
            output,
            usage: TaskUsage {
                input_tokens: result.usage.input_tokens,
                output_tokens: result.usage.output_tokens,
                total_tokens: result.usage.total_tokens,
            },
            acceptance: result
                .acceptance
                .as_ref()
                .map(|acceptance| acceptance.report.clone()),
        }
    }

    /// 后台 attempt 已随进程丢失、但 Work 仍可能被显式恢复时写入的 task 终态。
    pub(super) fn background_attempt_never_started() -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("never_started".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            acceptance: None,
        }
    }

    pub(super) fn background_attempt_interrupted() -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("process_lost".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            acceptance: None,
        }
    }

    pub(super) fn work_resume_binding(
        &self,
        definition: &crate::agent_definition::AgentDefinition,
    ) -> kiana_session_core::recovery::ResumeBinding {
        let parent = self.subagent_parent_context();
        let effective = crate::subagent::ToolPermissionSet::resolve(
            &parent.allowed_tools,
            parent.tools.canonical_ids(),
            definition.tools.as_ref(),
        );
        let mut tools = parent
            .tools
            .filter(&effective, &definition.disallowed_tools)
            .all();
        tools.sort_by(|left, right| left.name.cmp(&right.name));
        let schemas: Vec<_> = tools
            .iter()
            .map(|tool| (&tool.name, &tool.parameters, &tool.output_schema))
            .collect();
        kiana_session_core::recovery::ResumeBinding {
            profile_hash: crate::subagent::work::compute_profile_hash(definition),
            tool_schema_hash: crate::approval_broker::args_digest(&serde_json::json!(schemas)),
            binary_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            contract_sha256: None,
        }
    }

    /// Work 生命周期：登记 → `begin`（Running）→ 事件 → 准备运行时 →
    /// `attach_session` → 运行 → `finish`（Terminal）。
    ///
    /// 新建与显式恢复只在“如何得到运行时”上不同；写前记录、超时映射、失败落定与
    /// store 错误上报必须完全一致，因此共用这一条路径。声明式 stage 流水线
    /// （`WorkLaunch::Stages`）在同一生命周期里执行，只是“运行”由多个 stage 组成。
    pub(super) async fn run_work_lifecycle(
        &self,
        request: crate::subagent::WorkRequest,
        mut record: crate::subagent::WorkRecord,
        prompt: String,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
        launch: WorkLaunch,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkEventKind, emit_work_event};
        use crate::subagent::work_store::{WorkBegin, WorkLiveGuard};

        let parent_session_id = record.parent_session_id.clone();
        let started_at_ms = record.created_at_ms;
        let clock: std::sync::Arc<dyn WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(SystemWorkClock));
        let mut seq = 0u64;

        // 先登记活 Work，再写 Running 记录：否则并发的 `recover_work` 可能在 begin
        // 与登记之间看到“pid 属于本进程、登记表却没有”的记录，把它误判为崩溃遗留。
        let _work_live = work_options
            .store
            .as_ref()
            .map(|_| WorkLiveGuard::register(&parent_session_id, request.work_id, &request.run_id));
        record.recovery_binding = Some(self.work_resume_binding(launch.definition()));
        let resumed_from = record.resumed_from;
        if let Some(store) = &work_options.store {
            match store
                .begin(record)
                .await
                .map_err(work_store_subagent_error)?
            {
                WorkBegin::Started(_) => {}
                WorkBegin::Existing(existing) => {
                    return Err(crate::subagent::SubagentError::WorkAlreadyExists {
                        work_id: existing.work_id.0,
                        status: existing.status().to_string(),
                        run_id: existing.run_id.0.clone(),
                    });
                }
                WorkBegin::AlreadyResumed(existing) => {
                    return Err(crate::subagent::SubagentError::WorkAlreadyResumed {
                        resumed_from: resumed_from.map(|work_id| work_id.0).unwrap_or_default(),
                        existing_work_id: existing.work_id.0,
                    });
                }
            }
        }

        emit_work_event(
            &work_options.event_sink,
            &clock,
            &request,
            &mut seq,
            WorkEventKind::Created,
        );
        emit_work_event(
            &work_options.event_sink,
            &clock,
            &request,
            &mut seq,
            WorkEventKind::Started {
                profile: request.profile.clone(),
            },
        );

        // 超时只取消子代理的 `CancellationToken`，不 drop future；这样 run 仍能写出
        // 终态与 transcript，WorkResult 可以把 Cancelled 映射为 TimedOut。
        //
        // 计时从进入生命周期开始：`prepare`（worktree / reflink / transcript 打开）
        // 是不可取消的同步调用，无法被打断，但它的耗时会从剩余预算里扣除，不能让
        // `timeoutSeconds` 被准备阶段绕过。
        let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let child_cancel = cancel.clone().unwrap_or_default().child_token();
        // `timeoutSeconds` 是宿主给的值，可能是任意大的数；`Instant + Duration`
        // 溢出会 panic。溢出时按“没有截止时间”处理并留下诊断，Work 仍会启动。
        let now = std::time::Instant::now();
        let deadline = work_options.timeout_seconds.and_then(|seconds| {
            let deadline = now.checked_add(std::time::Duration::from_secs(seconds));
            if deadline.is_none() {
                self.record_continuity_diagnostic(format!(
                    "work {} timeout {}s exceeds the clock range; running without a deadline",
                    request.work_id.0, seconds
                ));
            }
            deadline
        });

        // 声明式流水线没有单个运行时：每个 stage 自己准备、运行。所有 stage 结束后
        // 统一走 `finish_work_outcome`，终态、事件与 store 错误语义与单运行时一致。
        if let WorkLaunch::Stages {
            definition,
            runtime_options,
        } = launch
        {
            // Work 级超时对 staged 同样有效：它取消 `child_cancel`，stage 的子 token
            // 随之取消。没有这个定时器，未声明 stage 预算的流水线可以无限超期。
            let timer = deadline.map(|deadline| {
                let timed_out = std::sync::Arc::clone(&timed_out);
                let token = child_cancel.clone();
                tokio::spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                    timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                    token.cancel();
                })
            });
            let run = self
                .run_staged_work(
                    &request,
                    definition,
                    runtime_options,
                    prompt,
                    child_cancel.clone(),
                    deadline,
                    &clock,
                    started_at_ms,
                )
                .await;
            if let Some(timer) = timer {
                timer.abort();
            }
            return Self::finish_work_outcome(
                &work_options,
                &request,
                &parent_session_id,
                started_at_ms,
                &clock,
                &mut seq,
                run,
                &timed_out,
                cancel.as_ref(),
                None,
                resumed_from,
            )
            .await;
        }

        let model = match self.resolve_subagent_model(launch.definition()) {
            Ok(model) => model,
            Err(error) => {
                return Self::finish_work_outcome(
                    &work_options,
                    &request,
                    &parent_session_id,
                    started_at_ms,
                    &clock,
                    &mut seq,
                    Err(error),
                    &timed_out,
                    cancel.as_ref(),
                    None,
                    resumed_from,
                )
                .await;
            }
        };
        let runtime = match launch.prepare(self) {
            Ok(runtime) => std::sync::Arc::new(runtime),
            Err(error) => {
                return Self::finish_work_outcome(
                    &work_options,
                    &request,
                    &parent_session_id,
                    started_at_ms,
                    &clock,
                    &mut seq,
                    Err(error),
                    &timed_out,
                    cancel.as_ref(),
                    None,
                    resumed_from,
                )
                .await;
            }
        };
        let timer = deadline.map(|deadline| {
            let timed_out = std::sync::Arc::clone(&timed_out);
            let token = child_cancel.clone();
            tokio::spawn(async move {
                // 截止时间在 `prepare` 之前就已确定；已经过期时立即触发。
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                token.cancel();
            })
        });
        let session_file = runtime.session_file();
        if let (Some(store), Some(file)) = (&work_options.store, session_file.clone())
            && let Err(error) = store
                .attach_session(&parent_session_id, request.work_id, &request.run_id, &file)
                .await
        {
            if let Some(timer) = timer {
                timer.abort();
            }
            let error = crate::subagent::SubagentError::Agent {
                message: format!("work store error: {error}"),
            };
            return Self::finish_work_outcome(
                &work_options,
                &request,
                &parent_session_id,
                started_at_ms,
                &clock,
                &mut seq,
                Err(error),
                &timed_out,
                cancel.as_ref(),
                Some(file),
                resumed_from,
            )
            .await;
        }

        if let Some(sink) = work_options.event_sink.clone() {
            runtime.set_on_agent_ready(std::sync::Arc::new(move |agent| {
                sink.attach_worker_agent(agent);
            }));
        }
        let run = self
            .run_prepared_subagent(runtime, model, prompt, Some(child_cancel))
            .await;
        if let Some(timer) = timer {
            timer.abort();
        }
        Self::finish_work_outcome(
            &work_options,
            &request,
            &parent_session_id,
            started_at_ms,
            &clock,
            &mut seq,
            run,
            &timed_out,
            cancel.as_ref(),
            session_file,
            resumed_from,
        )
        .await
    }
}

/// 一次 Work 运行如何得到运行时：全新准备，或复用已有 transcript。
/// `spawn_subagent_with_work` 与后台入口共用的预检结果。
pub(super) struct PreparedWork {
    pub(super) request: crate::subagent::WorkRequest,
    pub(super) record: crate::subagent::WorkRecord,
    pub(super) prompt: String,
    pub(super) work_options: crate::subagent::WorkOptions,
    pub(super) launch: WorkLaunch,
}

pub(super) enum WorkLaunch {
    /// 新建子代理会话。
    Fresh {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
    },
    /// 复用已有子代理 transcript（显式恢复）。
    Resume {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        session_path: std::path::PathBuf,
    },
    /// 声明式 stage 流水线（Phase 2）。
    Stages {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
    },
}

impl WorkLaunch {
    fn definition(&self) -> &crate::agent_definition::AgentDefinition {
        match self {
            WorkLaunch::Fresh { definition, .. } => definition,
            WorkLaunch::Resume { definition, .. } => definition,
            WorkLaunch::Stages { definition, .. } => definition,
        }
    }

    fn prepare(
        self,
        session: &AgentSession,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        match self {
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            } => session.prepare_subagent(definition, runtime_options),
            WorkLaunch::Resume {
                definition,
                runtime_options,
                session_path,
            } => session.resume_subagent(definition, runtime_options, session_path),
            // staged 启动在生命周期里直接进入 `run_staged_work`，不会走到这里。
            WorkLaunch::Stages { .. } => Err(crate::subagent::SubagentError::Agent {
                message: "staged work cannot prepare a single runtime".to_string(),
            }),
        }
    }
}

/// 只保留属于当前 Work 作用域的读取快照（CTX-02）。
///
/// `ReadStateRegistry` 是会话级/进程级共享表；压缩时直接取最近 N 个快照会把其它
/// Work（甚至其它会话）读过的文件正文带进当前 Work 的恢复附件。这里按 scoped
/// entries 中实际出现过的工具路径过滤，路径先按 cwd 解析并尽量 realpath，和
/// snapshot 的 `real_path` 对齐。无法解析的路径不会获得快照（fail-closed）。
pub(super) fn filter_snapshots_to_entries(
    snapshots: Vec<FileReadSnapshot>,
    entries: &[kiana_session_core::session_manager::SessionEntry],
    include: &std::collections::HashSet<String>,
    cwd: &str,
) -> Vec<FileReadSnapshot> {
    let mut allowed: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for entry in entries {
        if !include.contains(entry.id()) {
            continue;
        }
        let kiana_session_core::session_manager::SessionEntry::Message(message_entry) = entry
        else {
            continue;
        };
        let AgentMessage::Standard(Message::Assistant(assistant)) = &message_entry.message else {
            continue;
        };
        for block in &assistant.content {
            let AssistantContentBlock::ToolCall(call) = block else {
                continue;
            };
            for key in ["path", "file_path", "filePath"] {
                let Some(raw) = call.arguments.get(key).and_then(JsonValue::as_str) else {
                    continue;
                };
                let candidate = if Path::new(raw).is_absolute() {
                    PathBuf::from(raw)
                } else {
                    Path::new(cwd).join(raw)
                };
                let resolved = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                allowed.insert(resolved);
            }
        }
    }
    snapshots
        .into_iter()
        .filter(|snapshot| allowed.contains(&snapshot.path))
        .collect()
}

/// 压缩恢复输入只能来自当前 Work 的 scoped entries；无 Work 作用域时保持完整历史。
pub(super) fn scoped_recovery_entries(
    entries: &[kiana_session_core::session_manager::SessionEntry],
    include: Option<&std::collections::HashSet<String>>,
) -> Vec<kiana_session_core::session_manager::SessionEntry> {
    match include {
        Some(include) => entries
            .iter()
            .filter(|entry| include.contains(entry.id()))
            .cloned()
            .collect(),
        None => entries.to_vec(),
    }
}

/// 实际工作区的 revision：`git:<sha>`，有未提交改动时追加 `+dirty`。
/// 无法读取 git（非仓库、git 不可用）时返回 `None`；调用方据此拒绝 Accepted。
pub(super) fn git_workspace_revision(workdir: &Path) -> Option<String> {
    let head = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !head.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if commit.is_empty() {
        return None;
    }
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    let dirty = status.status.success() && !status.stdout.is_empty();
    Some(if dirty {
        format!("git:{commit}+dirty")
    } else {
        format!("git:{commit}")
    })
}

/// 把已复核的持久化证据转成验收执行记录。
///
/// 只使用原始参数与原始输出都在、且 digest 已复核的条目；缺失的条目不会被“估算”。
pub(super) fn evidence_as_execution(
    evidence: &crate::subagent::WorkEvidence,
) -> Option<crate::acceptance::ExecutionRecord> {
    let arguments = evidence.arguments.clone()?;
    let output = evidence.output.as_ref()?;
    let output_text = match output {
        kiana_ai::types::JsonValue::String(text) => text.clone(),
        other => kiana_json::stringify(other),
    };
    let status = if evidence.status == "succeeded" {
        crate::subagent::result::ReceiptStatus::Succeeded
    } else {
        crate::subagent::result::ReceiptStatus::Failed
    };
    Some(crate::acceptance::ExecutionRecord::record(
        &evidence.tool,
        arguments,
        output_text,
        status,
        evidence.seq,
    ))
}

pub(super) fn work_store_subagent_error(
    error: crate::subagent::WorkStoreError,
) -> crate::subagent::SubagentError {
    crate::subagent::SubagentError::Agent {
        message: format!("work store error: {error}"),
    }
}

/// 把 `finish` 的结果映射成需要上报的 store 错误。
///
/// 只有真正写入终态（`Finished`）才算成功：`NotApplied`（记录已终态或 run 不匹配）
/// 与 `Missing` 都意味着本次终态没有落账，必须像 `Err` 一样上报，否则失败路径会
/// 把“没有写进去”当成成功。
pub(super) fn work_finish_store_error(
    outcome: Result<crate::subagent::WorkFinish, crate::subagent::WorkStoreError>,
) -> Option<crate::subagent::WorkStoreError> {
    use crate::subagent::WorkFinish;
    match outcome {
        Ok(WorkFinish::Finished(_)) => None,
        Ok(WorkFinish::NotApplied(existing)) => {
            Some(crate::subagent::WorkStoreError::new(format!(
                "work finish was not applied; record is {}",
                existing.status()
            )))
        }
        Ok(WorkFinish::Missing) => Some(crate::subagent::WorkStoreError::new(
            "work record missing during finish",
        )),
        Err(error) => Some(error),
    }
}

/// 终态后继是否继续占用恢复锚点。
///
/// 只有两类记录保留占用：
/// - `Success`：一个锚点只成功恢复一次；
/// - 仍可被 `resume_work` 接受的 interrupted 记录（`resumable` 且有 `sessionFile`）：
///   它是 lineage 的 tip。保留占用才能保证同一时刻只有一个记录可恢复；否则原记录
///   与后继会同时可恢复，两个 runtime 会追加同一个 child JSONL。
///
/// 其它终态（`Cancelled` / `TimedOut` / 非 interrupted 的 `Failed` / 不可恢复的
/// interrupted）都不能作为下一次恢复目标，必须归还锚点，否则 lineage 永久不可重试。
pub(super) fn terminal_keeps_resume_anchor(
    terminal: &crate::subagent::WorkTerminal,
    resumable: bool,
    session_file: Option<&str>,
) -> bool {
    use crate::subagent::WorkTerminal;

    match terminal {
        WorkTerminal::Success { .. } => true,
        WorkTerminal::Failed { stop_reason, .. }
            if stop_reason.as_deref() == Some("interrupted") =>
        {
            resumable && session_file.is_some()
        }
        _ => false,
    }
}

/// 记录是否应保留它的锚点占用；非终态记录不参与归还。
pub(super) fn record_keeps_resume_anchor(record: &crate::subagent::WorkRecord) -> bool {
    let Some(result) = record.terminal_result() else {
        return true;
    };
    terminal_keeps_resume_anchor(
        &result.terminal,
        record.request.resumable,
        record.session_file(),
    )
}

/// 把失败落定时的 store 错误并入返回给宿主的原始错误，而不是静默丢弃。
pub(super) fn attach_work_store_error(
    error: crate::subagent::SubagentError,
    store_error: Option<crate::subagent::WorkStoreError>,
) -> crate::subagent::SubagentError {
    match store_error {
        Some(store_error) => crate::subagent::SubagentError::Agent {
            message: format!("{error}; work store error: {store_error}"),
        },
        None => error,
    }
}

/// 超时只在没有外部取消时改写 Cancelled；外部取消优先。
pub(super) fn apply_work_timeout(
    terminal: crate::subagent::WorkTerminal,
    timed_out: bool,
    parent_cancelled: bool,
) -> crate::subagent::WorkTerminal {
    if timed_out
        && !parent_cancelled
        && matches!(terminal, crate::subagent::WorkTerminal::Cancelled { .. })
    {
        crate::subagent::WorkTerminal::TimedOut {
            reason: Some("work timeout".to_string()),
        }
    } else {
        terminal
    }
}
