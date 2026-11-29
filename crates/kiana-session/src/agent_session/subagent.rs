//! 提供子代理上下文、准备、派生和恢复的会话入口。
//! 交互、print、RPC 和 Task 委派通过这些入口运行子代理。

use super::*;

use super::work_lifecycle::{WorkLaunch, work_store_subagent_error};

/// 第 11 周：子代理运行时入口。
///
/// 这些方法只做**快照**，不启动模型循环：调用方拿到 [`SubagentRuntime`] 后自己驱动
/// 模型与工具。这样交互/TUI、print、RPC 三种前端可以复用同一套子代理状态机，而不会
/// 把模型调用方式绑死在会话门面里。
///
/// 父上下文的关键点：
/// - 工具表用 `get_callable_tools()`（已应用激活名单、exposure 与 exclude 过滤）；
/// - 权限策略取当前引擎的 policy，父会话的 `session_allow` 记录**不**复制；
/// - 模型取 `agent.model()`（无模型时为默认模型），子代理的 `model: inherit` 使用它。
impl AgentSession {
    /// 当前 turn 的稳定身份（`<runSequence>:<turnIndex>`），用于 WorkRecord.parentTurnId。
    pub fn current_turn_id(&self) -> String {
        format!(
            "{}:{}",
            self.core.run_sequence.load(Ordering::SeqCst),
            self.core.turn_index.load(Ordering::SeqCst)
        )
    }

    /// 构造子代理父上下文快照。
    pub fn subagent_parent_context(&self) -> crate::subagent::SubagentParentContext {
        let (session_id, transcript_path) = {
            let manager = lock(&self.core.session_manager);
            (
                manager.get_session_id().to_owned(),
                manager.get_session_file().map(str::to_owned),
            )
        };
        // ADR-007：子代理不能再次调用 task，否则会把父会话当成新的委派根。
        let callable: Vec<kiana_agent_core::types::AgentTool> = self
            .core
            .get_callable_tools()
            .into_iter()
            .filter(|tool| !crate::subagent::task_tool::is_delegation_tool_name(&tool.name))
            .collect();
        let tools = crate::subagent::ToolPool::new(callable);
        let policy = lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.policy());
        let permission_mode = policy
            .as_ref()
            .map(|policy| policy.mode)
            .unwrap_or(PermissionMode::Default);
        let files = self.resource_loader().get_agents_files().agents_files;
        let project_context = (!files.is_empty())
            .then(|| kiana_resources::system_prompt::render_project_context(&files));
        let mut context =
            crate::subagent::SubagentParentContext::new(session_id, self.core.cwd.clone(), tools)
                .with_project_context(project_context);
        let hook_runtime = Arc::clone(&self.core.hook_runtime);
        let listeners = Arc::clone(&self.core.event_listeners);
        let notify_warning = Arc::new(move |event: HookEvent, message| {
            dispatch_session_event(
                &listeners,
                AgentSessionEvent::HookNotification {
                    message,
                    level: "warning".to_owned(),
                    hook_event: event.as_str().to_owned(),
                },
            );
        });
        context.notify_hook_warning = Some(notify_warning.clone());
        context.hook_transcript_path = transcript_path;
        // HookRuntime 的可见范围在会话模块内，回调保留同一 Arc 与回合状态。
        context.run_hook = Some(Arc::new(move |input| {
            let hook_runtime = Arc::clone(&hook_runtime);
            let notify_warning = Arc::clone(&notify_warning);
            Box::pin(async move {
                let result = hook_runtime.run_event(&input).await;
                if let Err(error) = &result {
                    notify_warning(
                        input.hook_event_name,
                        format!("Hook evaluation failed: {error}"),
                    );
                }
                result
            })
        }));
        context.allowed_tools = crate::subagent::ToolPermissionSet::all();
        context.permission_policy = policy;
        context.permission_mode = permission_mode;
        context.model = Some(self.core.agent.model());
        context.get_api_key = self.core.agent.get_api_key();
        context.custom_tools = lock(&self.core.custom_tool_names).iter().cloned().collect();
        context.shell_command_prefix = self.settings_manager().get_shell_command_prefix();
        // MCP annotations 是权限决策的一部分：子代理走自己的权限上下文，必须拿到
        // 同一份 hints，否则 destructive/openWorld 工具会绕过强制确认。
        self.core.flush_pending_tool_refresh();
        context.mcp_annotations = lock(&self.core.tool_definitions)
            .iter()
            .filter_map(|(name, entry)| {
                entry
                    .definition
                    .annotations
                    .clone()
                    .map(|annotations| (name.clone(), annotations))
            })
            .collect();
        context
    }

    /// 准备一个子代理（独立 tool pool / system prompt / permission context /
    /// token budget / transcript）。
    pub fn prepare_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        options: crate::subagent::SubagentRuntimeOptions,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        // 低层 prepare+run 协议没有 Work 身份，不能执行声明式 stages。
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; run it with `spawn_subagent_with_work`",
                    definition.name
                ),
            });
        }
        self.core
            .register_isolation_state_dir(options.isolation_options.state_dir.as_deref());
        crate::subagent::SubagentRuntime::prepare(
            definition,
            self.subagent_parent_context(),
            options,
        )
    }

    /// 恢复已有子代理会话；transcript 复用，工具与权限按当前父上下文重建。
    pub fn resume_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        options: crate::subagent::SubagentRuntimeOptions,
        session_path: impl AsRef<std::path::Path>,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; staged work is not resumable",
                    definition.name
                ),
            });
        }
        self.core
            .register_isolation_state_dir(options.isolation_options.state_dir.as_deref());
        crate::subagent::SubagentRuntime::resume(
            definition,
            self.subagent_parent_context(),
            options,
            session_path,
        )
    }

    /// 解析子代理定义里的 `model:`。
    ///
    /// `inherit` 使用父会话当前模型；具名模型在运行时注册表里按 `id`、
    /// `provider/id` 或显示名查找，找不到时显式报错（不静默回退到父模型，避免用户以为
    /// 子代理用了指定模型）。
    pub fn resolve_subagent_model(
        &self,
        definition: &crate::agent_definition::AgentDefinition,
    ) -> Result<Model, crate::subagent::SubagentError> {
        use crate::agent_definition::AgentModel;
        match &definition.model {
            AgentModel::Inherit => Ok(self.model().unwrap_or_else(|| self.core.agent.model())),
            AgentModel::Named(name) => {
                let models = self.model_runtime().get_models(None);
                models
                    .into_iter()
                    .find(|model| {
                        model.id == *name
                            || format!("{}/{}", model.provider, model.id) == *name
                            || model.name == *name
                    })
                    .ok_or_else(|| crate::subagent::SubagentError::Agent {
                        message: format!(
                            "unknown model `{name}` for subagent `{}`",
                            definition.name
                        ),
                    })
            }
        }
    }

    /// 启动并驱动一个子代理直到终态（生产入口）。
    ///
    /// 这是第 11 周运行时缺失的模型循环门面：加载/传入的定义 → `prepare_subagent`
    /// 建运行时 → `run_subagent` 跑 agent loop。终态、usage、receipts、yield 输出和
    /// 会话文件都会返回；调用方不需要自己拼 `Agent` 或处理事件。
    ///
    /// 隔离工作区（`worktree` / `cow-clone`）的收尾与参照实现一致：**有改动就保留**
    /// （ownership 记录标记 `retained`，路径写进 `outcome.isolation`，可继续
    /// `resume_subagent` 或由调用方合并），**无改动才清理**。不把 delta 自动 apply
    /// 回父仓库：父工作区的未提交改动、cow-clone 的脏拷贝与嵌套仓库都无法可靠地
    /// 表示为一条可重放补丁，自动 apply 会在这些场景下失败或重复应用。
    pub async fn spawn_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        // 声明式 stage 需要 Work 身份（写前记录、review.json 命名空间与事件）；
        // 普通路径不能静默只跑第一阶段。
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; run it with `spawn_subagent_with_work`",
                    definition.name
                ),
            });
        }
        let model = self.resolve_subagent_model(&definition)?;
        let runtime = std::sync::Arc::new(self.prepare_subagent(definition, runtime_options)?);
        self.run_prepared_subagent(runtime, model, prompt.into(), cancel)
            .await
    }

    /// 运行一个已准备的子代理。
    ///
    /// 隔离收尾与 acceptance 判定在 `run_subagent` 内部完成（工作区必须先于
    /// `Drop` 清理被读取），这里只负责注入生产环境的 stream 函数。
    pub(super) async fn run_prepared_subagent(
        &self,
        runtime: std::sync::Arc<crate::subagent::SubagentRuntime>,
        model: Model,
        prompt: String,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        crate::subagent::run_subagent(
            runtime,
            crate::subagent::SubagentRunOptions {
                model,
                stream_fn: Some(self.core.attested_subagent_stream_fn()),
                prompt,
                cancel,
                session_id: None,
            },
        )
        .await
    }

    /// 按名字从默认 agent 目录加载定义；名字不存在时列出可用名字。
    /// 项目目录仅在项目受信时加载。
    pub(super) fn load_subagent_definition(
        &self,
        name: &str,
    ) -> Result<crate::agent_definition::AgentDefinition, crate::subagent::SubagentError> {
        let loader = crate::agent_definition::AgentDefinitionLoader::with_configured_roots(
            std::path::Path::new(&self.core.cwd),
            &self.settings_manager().agent_dir(),
            self.settings_manager().is_project_trusted(),
        )
        .with_cli_definitions(self.cli_agent_definitions());
        let report = loader.load();
        report.get(name).cloned().ok_or_else(|| {
            let available = report
                .definitions
                .iter()
                .map(|definition| definition.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            crate::subagent::SubagentError::Agent {
                message: format!("unknown subagent `{name}`; available: {available}"),
            }
        })
    }

    /// 按名字从默认 agent 目录（用户/项目/策略）加载定义并启动子代理。
    /// 项目目录仅在项目受信时加载。
    ///
    /// 名字不存在时错误里列出可用名字（内置 `general-purpose` / `explore` 始终存在）。
    pub async fn spawn_named_subagent(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent(definition, runtime_options, prompt, cancel)
            .await
    }

    /// 启动一个带 Work envelope 的子代理（宿主 opt-in 入口）。
    ///
    /// 默认 `spawn_subagent` 路径完全不变；只有本方法会生成 `WorkId` / `RunId`、发出
    /// 库内 `WorkEvent`、可选地持久化 `WorkResult`。注入 `WorkStore` 时采用写前记录：
    /// `begin` → `attach_session` → 运行 → `finish`，让崩溃后的 sweep 能识别遗留 Work。
    pub async fn spawn_subagent_with_work(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        let prepared = self
            .prepare_work(definition, runtime_options, prompt, work_options)
            .await?;
        self.run_work_lifecycle(
            prepared.request,
            prepared.record,
            prepared.prompt,
            cancel,
            prepared.work_options,
            prepared.launch,
        )
        .await
    }

    /// 后台执行一个带 Work envelope 的子代理；立即返回 task 与 Work 身份。
    ///
    /// 这是 Phase 1c 的后台入口：工作 future 通过
    /// [`BackgroundTaskManager::start_local`](crate::background::BackgroundTaskManager::start_local)
    /// 运行在调用方的单线程 `LocalSet` 上，因此可以安全地驱动 `!Send` 的
    /// `AgentSession` / 运行时。预检（执行所有权、store 选择、id 分配、请求校验、
    /// staged 边界）同步完成：非法请求在创建后台任务之前就返回错误。
    ///
    /// 取消是协作式的：`AgentSession::cancel_background_task(task_id)` 只取消 token，
    /// 不 abort Work 生命周期、也不抢写后台记录终态；Work 账本写出自己的终态后，
    /// 后台记录由该终态映射而来。宿主传入的 `cancel` token 也会转发到后台任务。
    ///
    /// 跨进程恢复由两条记录协作完成：`WorkRecord` 是权威状态，后台 task 记录是本次
    /// attempt 的输出/通知载体。启动时 [`Self::recover_work`] 先落定 Work，再把权威
    /// 终态对账回后台记录。后台 attempt 在 journal 里带有 `workBacked` 标记，通用
    /// background sweep 不替它判定终态（否则会在所属会话对账前误写 `process_lost`）。
    /// `recovery=resume` 的后台 Work 崩溃后不会被自动重放，宿主仍通过显式
    /// [`Self::resume_work`] 恢复（恢复是新的前台 Work）。
    ///
    /// 后台 Work 必须落在 durable Work 账本上：对账的输入就是账本记录，没有账本就
    /// 没有可恢复的权威终态。未显式提供 `store` 时会注入会话的 durable store；
    /// 会话没有 durable work 存储时直接拒绝。
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_subagent_with_work_in_background(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::BackgroundWorkHandle, crate::subagent::SubagentError> {
        let Some(manager) = self.background_task_manager().cloned() else {
            return Err(crate::subagent::SubagentError::Agent {
                message: "background work requires continuity.background".to_string(),
            });
        };
        let Some(durable_store) = self.durable_work_store() else {
            return Err(crate::subagent::SubagentError::Agent {
                message: "background work requires a durable work store".to_string(),
            });
        };
        let mut work_options = work_options;
        // 恢复只读会话的 durable 账本：begin 写进别的 store 会让 Work 在崩溃后
        // 既不能被 recover_work 终态化，也不能被 reconcile 对账。
        if let Some(injected) = &work_options.store {
            let injected = std::sync::Arc::as_ptr(injected) as *const ();
            let session_store = std::sync::Arc::as_ptr(&durable_store) as *const ();
            if injected != session_store {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "background work requires the session's durable work store; remove the injected WorkOptions.store".to_string(),
                });
            }
        }
        let store: std::sync::Arc<dyn crate::subagent::WorkStore> = durable_store;
        work_options.store = Some(store);
        let prepared = self
            .prepare_work(definition, runtime_options, prompt, work_options)
            .await?;
        let work_id = prepared.request.work_id;
        let run_id = prepared.request.run_id.clone();
        let parent_session_id = prepared.record.parent_session_id.clone();
        // begin 在后台任务里异步执行；常见冲突（同一 WorkId 已被占用）在创建任务
        // 之前同步返回，避免 handle 先宣告一个不会开始的 Work。并发窗口里的冲突仍
        // 由生命周期里的 `begin` 兜底。
        if let Some(store) = &prepared.work_options.store
            && let Some(existing) = store
                .load(&parent_session_id, work_id)
                .await
                .map_err(work_store_subagent_error)?
            && !existing.is_terminal()
        {
            // 终态的 Work 可以追加新 Run（多 Run 委派）；仍在运行的同一 Work
            // 不能并发追加（activeRunId 唯一）。
            return Err(crate::subagent::SubagentError::WorkAlreadyExists {
                work_id: existing.work_id.0,
                status: existing.status().to_string(),
                run_id: existing.run_id.0.clone(),
            });
        }
        let description = prepared
            .request
            .prompt
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let description = if description.is_empty() {
            prepared.request.profile.clone()
        } else {
            description
        };
        let spec = crate::background::BackgroundTaskSpec::new(
            parent_session_id.clone(),
            format!("work:{}", work_id.0),
            "agent",
        )
        .with_description(description)
        // Work 驱动的 attempt：通用 sweep 不得替 Work 账本宣告终态。
        .with_work_backed(true)
        // 崩溃可能发生在 journal Running 之后、begin 之前：对账需要 Work 身份。
        .with_work_identity(work_id.0, run_id.0.clone());

        let session = self.clone();
        let handle = manager
            .start_local(spec, move |context| async move {
                // `begin` 前把 task id 写进 Work 记录：崩溃后启动恢复才能把两条账对齐。
                let mut prepared = prepared;
                prepared.record = prepared
                    .record
                    .with_background_task_id(context.task_id.clone());
                // `store_error` 意味着 Work 终态可能没有落账。映射前重新读一次账本，
                // 只有账本里确实是本 run 的终态时才发布它；否则 task 记录不能宣称
                // Completed（那会让两条账永久分叉，终态 CAS 也无法再被修正）。
                let store = prepared.work_options.store.clone();
                let work_id = prepared.request.work_id;
                let run_id = prepared.request.run_id.clone();
                let parent_session_id = prepared.record.parent_session_id.clone();
                // 宿主 token 可能在启动前就已取消：先同步置位，避免 Work 已经开始跑
                // 第一条消息后才观察到取消。
                if cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                    context.cancel.cancel();
                }
                let forwarder = cancel.map(|host| {
                    let target = context.cancel.clone();
                    tokio::task::spawn_local(async move {
                        host.cancelled().await;
                        target.cancel();
                    })
                });
                let run = session
                    .run_work_lifecycle(
                        prepared.request,
                        prepared.record,
                        prepared.prompt,
                        Some(context.cancel.clone()),
                        prepared.work_options,
                        prepared.launch,
                    )
                    .await;
                if let Some(forwarder) = forwarder {
                    forwarder.abort();
                }
                match run {
                    Ok(outcome) => match &outcome.store_error {
                        None => Self::background_task_outcome(&outcome.result),
                        Some(store_error) => {
                            let persisted = match &store {
                                Some(store) => store
                                    .load(&parent_session_id, work_id)
                                    .await
                                    .ok()
                                    .flatten()
                                    .filter(|record| record.run_id == run_id)
                                    .and_then(|record| record.terminal_result().cloned()),
                                None => None,
                            };
                            match persisted {
                                Some(result) => Self::background_task_outcome(&result),
                                None => {
                                    session.record_continuity_diagnostic(format!(
                                        "background work terminal was not persisted: {store_error}"
                                    ));
                                    crate::background::TaskOutcome::failed(format!(
                                        "work terminal was not persisted: {store_error}"
                                    ))
                                }
                            }
                        }
                    },
                    Err(error) => crate::background::TaskOutcome::failed(error.to_string()),
                }
            })
            .await
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: format!("cannot start background work: {error}"),
            })?;
        Ok(crate::subagent::BackgroundWorkHandle {
            task_id: handle.task_id,
            work_id,
            run_id,
            output_path: handle.output_path,
        })
    }

    /// 按名字加载定义并启动带 Work envelope 的子代理。
    pub async fn spawn_named_subagent_with_work(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent_with_work(definition, runtime_options, prompt, cancel, work_options)
            .await
    }

    /// 按名字加载定义并在后台启动带 Work envelope 的子代理。
    ///
    /// 与 [`Self::spawn_named_subagent_with_work`] 相同，只是立即返回 task/Work 身份；
    /// 预检（定义加载、执行所有权、请求校验、staged 边界）仍在创建后台任务之前完成。
    pub async fn spawn_named_subagent_with_work_in_background(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::BackgroundWorkHandle, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent_with_work_in_background(
            definition,
            runtime_options,
            prompt,
            cancel,
            work_options,
        )
        .await
    }

    /// 显式恢复一个中断的 Work。
    ///
    /// 不自动恢复：工具调用可能有副作用，必须由宿主确认。要求原记录
    /// `request.resumable == true` 且有 `sessionFile`，并且没有仍存活的执行者。
    /// 崩溃遗留的 Running 记录先以 CAS 落定为 `interrupted`（并发恢复的输家会在这里
    /// 失败），然后创建一条新记录（新 `workId` / `runId`，`resumedFrom` 指向原记录，
    /// `attempts + 1`），复用原 transcript 继续运行。
    pub async fn resume_work(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        self.resume_work_with_options(
            work_id,
            continuation_prompt,
            cancel,
            crate::subagent::WorkOptions::default(),
        )
        .await
    }

    /// 与 [`Self::resume_work`] 相同，但允许宿主提供事件接收器与时钟。
    ///
    /// 恢复**复用原 `WorkId`**，只追加新的 Run；没有 `event_sink` 时宿主收不到任何
    /// `WorkEvent`，因此需要事件流的宿主应使用本方法。请求快照、`timeoutSeconds`
    /// 与审批语义以原记录为准，`work_options` 的同名字段被忽略。
    pub async fn resume_work_with_options(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkResult, new_run_id};
        use crate::subagent::work_store::{WorkFinish, WorkRecord, WorkState};

        if let Some(refusal) = self.execution_refusal() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("Cannot start a run: {refusal}"),
            });
        }
        // 与 `spawn_subagent_with_work` 一致：宿主显式注入的 store 优先，没有时才回退
        // 到会话的 durable 账本。读取锚点、占用与整条生命周期必须用同一个 store。
        let store: std::sync::Arc<dyn crate::subagent::WorkStore> = match work_options.store.clone()
        {
            Some(store) => store,
            None => match self.durable_work_store() {
                Some(store) => store as std::sync::Arc<dyn crate::subagent::WorkStore>,
                None => {
                    return Err(crate::subagent::SubagentError::Agent {
                        message: "work resume requires a durable work store".to_string(),
                    });
                }
            },
        };
        let parent_session_id = self.session_id();
        let mut original = store
            .load(&parent_session_id, work_id)
            .await
            .map_err(work_store_subagent_error)?
            .ok_or_else(|| crate::subagent::SubagentError::Agent {
                message: format!("work {} does not exist", work_id.0),
            })?;
        if work_options.store.is_none()
            && let Some(durable) = self.durable_work_store()
            && let Some(header) = durable
                .load_work(&parent_session_id, work_id)
                .await
                .map_err(work_store_subagent_error)?
        {
            let token = cancel.clone().unwrap_or_default();
            self.run_work_recovery(
                recovery_protocol::RecoveryTrigger::UserResume {
                    work_uid: header.work_uid,
                },
                &token,
            )
            .await
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: error.to_string(),
            })?;
            let header = durable
                .load_work(&parent_session_id, work_id)
                .await
                .map_err(work_store_subagent_error)?
                .ok_or_else(|| crate::subagent::SubagentError::Agent {
                    message: "Work disappeared during recovery".into(),
                })?;
            if matches!(
                header.state,
                crate::subagent::work_store::WorkLifecycle::NeedsManualReconciliation
                    | crate::subagent::work_store::WorkLifecycle::Closed
                    | crate::subagent::work_store::WorkLifecycle::Archived
            ) {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!("work {} is {}", work_id.0, header.state.as_str()),
                });
            }
            original =
                header
                    .tip_run()
                    .cloned()
                    .ok_or_else(|| crate::subagent::SubagentError::Agent {
                        message: format!("work {} has no Run to resume", work_id.0),
                    })?;
        }
        // P3：审批未决的活跃 Run 不能通过 resume 绕过决定（否则会终结原 Run 并新建
        // continuation Run，违反“同一 Run”不变量）。已终结的 Run（例如经过人工对账
        // MarkNotExecutedAndRetry）允许创建新的 continuation Run。
        if !original.is_terminal() {
            let now_approval = crate::approval_broker::now_ms();
            let branch = self.core.branch();
            let executions = crate::approval_broker::fold_executions(&branch);
            if let Some(view) = crate::approval_broker::fold_approvals(&branch, now_approval)
                .into_iter()
                .find(|view| {
                    view.record.work_id == work_id.0
                        && view.record.run_id == original.run_id.0
                        && !executions
                            .get(&view.record.approval_id)
                            .is_some_and(|execution| {
                                execution.result_recorded && !execution.outcome_unknown
                            })
                        && matches!(
                            view.status,
                            crate::approval_broker::ApprovalStatus::Pending
                                | crate::approval_broker::ApprovalStatus::ApprovedPendingExecution
                        )
                })
            {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} run {} is awaiting approval ({}); approve or deny it before resuming",
                        work_id.0, original.run_id.0, view.record.approval_id
                    ),
                });
            }
        }
        if !original.request.resumable {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} is not resumable", work_id.0),
            });
        }
        let Some(session_file) = original.session_file().map(str::to_string) else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} has no session file to resume", work_id.0),
            });
        };
        // 仍在运行的 Work 不能恢复：两个执行者会并发写同一 transcript。能否打开本会话
        // 的 durable 目录已经证明“另一个进程没有持有目录租约”，所以只有本进程的登记表
        // 命中才算活的。
        let alive = original.pid == Some(std::process::id())
            && crate::subagent::work_store::work_is_live(
                &parent_session_id,
                original.work_id,
                &original.run_id,
            );
        if alive {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} is still running", work_id.0),
            });
        }
        // 定义在恢复时重新加载；如果它现在声明了 stages，旧 transcript 无法表达
        // “从第几个 stage 继续”，在改动账本之前拒绝。
        let definition = self.load_subagent_definition(&original.request.profile)?;
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "work {} cannot be resumed: agent `{}` declares stages",
                    work_id.0, original.request.profile
                ),
            });
        }

        // ADR-006：profile 行为字段变化后不能把旧 transcript 当作同一位 Worker 续跑。
        // 旧记录没有 hash 时允许恢复（兼容已发出的 Work 账本）。
        if let Some(expected) = &original.request.profile_hash {
            let actual = crate::subagent::work::compute_profile_hash(&definition);
            if &actual != expected {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} cannot be resumed: agent profile `{}` changed since the work was created",
                        work_id.0, original.request.profile
                    ),
                });
            }
        }

        if let Some(recorded) = original.recovery_binding.as_ref() {
            let current = self.work_resume_binding(&definition);
            if &current != recorded {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} cannot be resumed with a changed tool schema or binary",
                        work_id.0
                    ),
                });
            }
        }
        // 先校验宿主给出的续跑输入，再改动账本：空 prompt 不该让原记录先被落定。
        let mut request = original.request.clone();
        request.prompt = continuation_prompt.into();
        request
            .validate()
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: error.to_string(),
            })?;

        let clock: std::sync::Arc<dyn WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(SystemWorkClock));
        let now = clock.now_ms();
        match &original.state {
            WorkState::Running { .. } => {
                // 宿主已确认恢复：先把崩溃遗留的 Running 落定为 interrupted，闭合原记录
                // 的生命周期，也把“谁有权恢复”交给 CAS 的赢家。
                let interrupted = WorkResult::interrupted(
                    &original.request,
                    "work interrupted: resumed by host",
                    Some(session_file.clone()),
                    original.created_at_ms,
                    now,
                );
                match store
                    .finish(&parent_session_id, &interrupted)
                    .await
                    .map_err(work_store_subagent_error)?
                {
                    WorkFinish::Finished(_) => {}
                    WorkFinish::NotApplied(existing) => {
                        return Err(crate::subagent::SubagentError::Agent {
                            message: format!(
                                "work {} is no longer resumable (status {})",
                                work_id.0,
                                existing.status()
                            ),
                        });
                    }
                    WorkFinish::Missing => {
                        return Err(crate::subagent::SubagentError::Agent {
                            message: format!("work {} disappeared during resume", work_id.0),
                        });
                    }
                }
            }
            WorkState::Terminal { result, .. } => {
                let interrupted = matches!(
                    &result.terminal,
                    crate::subagent::WorkTerminal::Failed { stop_reason, .. }
                        if matches!(stop_reason.as_deref(), Some("interrupted" | "interrupted_network"))
                );
                if !interrupted {
                    return Err(crate::subagent::SubagentError::Agent {
                        message: format!(
                            "work {} is not interrupted (status {}); refusing to resume",
                            work_id.0,
                            result.terminal.status()
                        ),
                    });
                }
            }
        }

        // v2：WorkId 在恢复时保持不变，只追加 Run（WORK-DOMAIN-MODEL §1/§3）。
        request.work_id = original.work_id;
        request.run_id = new_run_id();
        let mut record = WorkRecord::new(
            request.clone(),
            parent_session_id,
            original.parent_turn_id.clone(),
            Some(std::process::id()),
            now,
        )
        .with_resumed_from(original.work_id);
        record.attempts = original.attempts.saturating_add(1);

        let session_path = std::path::PathBuf::from(&session_file);
        let mut runtime_options = crate::subagent::SubagentRuntimeOptions {
            // resume 只按 `session_path` 打开 transcript；`session_dir` 保持与记录一致，
            // 供运行时的会话文件链接使用。
            session_dir: session_path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(std::path::Path::to_path_buf),
            depth: request.depth,
            token_budget: request.token_budget,
            isolation: request.isolation,
            acceptance_criteria: request.acceptance_criteria.clone(),
            ..Default::default()
        };
        // P3：恢复的 Work 仍按原审批模式；Interactive 继续走 Broker。
        if request.approval == crate::subagent::WorkApproval::Interactive {
            runtime_options.approval = crate::subagent::SubagentApprovalMode::Interactive;
            runtime_options.approval_broker = Some(self.core.approval_broker_handle());
            runtime_options.approval_binding = Some(crate::approval_broker::ApprovalBinding {
                work_uid: None,
                work_id: request.work_id.0,
                run_id: request.run_id.0.clone(),
                profile_hash: request.profile_hash.clone(),
            });
        }
        // `attach_session` 在 `prepare` 之后立刻把路径写进账本，但子会话文件要等首条
        // 消息落盘才真正创建。崩溃在这个窗口里时记录指向一个不存在的文件：没有历史
        // 可复用，按新建运行时继续（`resume` 打开空文件会因缺少 link 条目失败）。
        let launch = if session_path.exists() {
            WorkLaunch::Resume {
                definition,
                runtime_options,
                session_path,
            }
        } else {
            self.record_continuity_diagnostic(format!(
                "work {} resume: session file {} is missing; starting a fresh session",
                work_id.0, session_file
            ));
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            }
        };
        let prompt = request.prompt.clone();
        // 保留宿主传入的事件接收器：恢复出来的新 WorkId 也要发 WorkEvent。
        let mut lifecycle_options = work_options;
        lifecycle_options.work_id = Some(request.work_id);
        lifecycle_options.run_id = Some(request.run_id.clone());
        lifecycle_options.timeout_seconds = request.timeout_seconds;
        lifecycle_options.store = Some(store);
        lifecycle_options.clock = Some(clock);
        self.run_work_lifecycle(request, record, prompt, cancel, lifecycle_options, launch)
            .await
    }

    /// 恢复一个子代理会话并继续运行（transcript 复用，不重复初始 prompt）。
    pub async fn resume_and_run_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        session_path: impl AsRef<std::path::Path>,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; staged work is not resumable",
                    definition.name
                ),
            });
        }
        let model = self.resolve_subagent_model(&definition)?;
        let runtime =
            std::sync::Arc::new(self.resume_subagent(definition, runtime_options, session_path)?);
        self.run_prepared_subagent(runtime, model, prompt.into(), cancel)
            .await
    }
}
