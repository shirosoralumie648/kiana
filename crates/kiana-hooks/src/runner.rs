//! Hook registry、执行顺序与结果聚合。

use std::collections::HashSet;
use std::fmt;
use std::future::{Future, pending};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kiana_permissions::path_glob::GlobRoots;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::audit::{
    HookAuditOutcome, HookAuditRecord, HookAuditSink, HookHandlerKind, NoopAuditSink,
};
use crate::command::{self, CommandContext, DEFAULT_HOOK_ENV_ALLOWLIST};
use crate::config::{
    CommandHookConfig, HookConfigDiagnostic, HookConfigLoad, HookHandlerConfig, HttpHookConfig,
};
use crate::error::HookError;
use crate::event::{HookDecision, HookEvent, HookSource};
use crate::http::{self, CompiledHttpPolicy, HttpHookPolicy};
use crate::input::{HookInput, POLICY_SETTINGS_SOURCE};
use crate::matcher::HookMatcher;
use crate::output::{HookJsonOutput, ParsedStdout, escape_additional_context, parse_stdout};
use crate::prompt::{
    PromptHookConfig, PromptHookError, PromptHookExecutor, PromptHookRequest, PromptHookStatus,
    parse_response, render_prompt,
};

/// 递归深度环境变量：command hook 子进程里是“当前深度 + 1”。
pub const HOOK_DEPTH_ENV: &str = "KIANA_HOOK_DEPTH";

/// 默认每轮允许的 deny 次数。
pub const DEFAULT_MAX_DENIES_PER_TURN: u32 = 8;
/// 默认递归深度上限。
pub const DEFAULT_MAX_HOOK_DEPTH: u32 = 5;

/// `HookRunner` 配置。
pub struct HookRunnerConfig {
    /// 项目根：command hook 的进程 cwd 与 stdin `cwd` 都固定为它。
    pub project_root: PathBuf,
    /// 传给 command hook 的环境变量白名单。
    pub env_allowlist: Vec<String>,
    /// HTTP hook 全局策略。
    pub http_policy: HttpHookPolicy,
    /// 每轮 deny 上限；`0` 表示不限制。
    pub max_denies_per_turn: u32,
    /// 递归深度上限。
    pub max_depth: u32,
    /// 审计 sink。
    pub audit: Arc<dyn HookAuditSink>,
}

impl HookRunnerConfig {
    /// 用项目根创建默认配置（30s handler 超时、8 次 deny 上限、深度 5）。
    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        Self {
            project_root: project_root.into(),
            env_allowlist: DEFAULT_HOOK_ENV_ALLOWLIST
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            http_policy: HttpHookPolicy::default(),
            max_denies_per_turn: DEFAULT_MAX_DENIES_PER_TURN,
            max_depth: DEFAULT_MAX_HOOK_DEPTH,
            audit: Arc::new(NoopAuditSink),
        }
    }

    /// 替换审计 sink。
    pub fn with_audit(mut self, audit: Arc<dyn HookAuditSink>) -> Self {
        self.audit = audit;
        self
    }

    /// 替换环境变量白名单（会覆盖默认值；需要默认集合请先 clone 默认）。
    pub fn with_env_allowlist(mut self, allowlist: Vec<String>) -> Self {
        self.env_allowlist = allowlist;
        self
    }
}

impl fmt::Debug for HookRunnerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookRunnerConfig")
            .field("project_root", &self.project_root)
            .field("env_allowlist", &self.env_allowlist)
            .field("http_policy", &self.http_policy)
            .field("max_denies_per_turn", &self.max_denies_per_turn)
            .field("max_depth", &self.max_depth)
            .finish_non_exhaustive()
    }
}

/// 已注册的 hook。
#[derive(Debug, Clone)]
struct RegisteredHook {
    source: HookSource,
    event: HookEvent,
    matcher: Option<HookMatcher>,
    handler: HookHandlerConfig,
}

/// Hook 注册表：按来源收集配置，查询时按 `local → project → user → policy` 排序。
#[derive(Debug, Clone, Default)]
pub struct HookRegistry {
    hooks: Vec<RegisteredHook>,
}

impl HookRegistry {
    /// 空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 加入一个来源的配置。
    ///
    /// `trusted` 只对 [`HookSource::requires_trust`] 的来源生效：未受信的
    /// project/local 配置整体丢弃，返回一条诊断。配置自身的解析诊断也会一并返回。
    pub fn add_source(
        &mut self,
        source: HookSource,
        load: HookConfigLoad,
        trusted: bool,
    ) -> Vec<HookConfigDiagnostic> {
        let mut diagnostics = load.diagnostics;
        if source.requires_trust() && !trusted {
            diagnostics.push(
                HookConfigDiagnostic::new(
                    None,
                    format!("{source} hooks were not loaded because the project is not trusted"),
                )
                .with_code("hook_config_untrusted_source"),
            );
            return diagnostics;
        }

        for event in HookEvent::ALL {
            for group in load.config.event_groups(event) {
                for handler in &group.hooks {
                    self.hooks.push(RegisteredHook {
                        source,
                        event,
                        matcher: group.matcher.clone(),
                        handler: handler.clone(),
                    });
                }
            }
        }
        diagnostics
    }

    /// 已注册 hook 数。
    pub fn len(&self) -> usize {
        self.hooks.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    fn matching_hooks(&self, input: &HookInput) -> Vec<(usize, &RegisteredHook)> {
        let subject = input.matcher_subject();
        let mut matching: Vec<(usize, &RegisteredHook)> = self
            .hooks
            .iter()
            .enumerate()
            .filter(|(_, hook)| hook.event == input.hook_event_name)
            .filter(|(_, hook)| {
                hook.matcher
                    .as_ref()
                    .map(|matcher| matcher.matches(subject))
                    .unwrap_or(true)
            })
            .collect();
        // 稳定排序：同来源保持声明顺序。
        matching.sort_by_key(|(_, hook)| hook.source.priority());
        matching
    }
}

/// 一轮（turn）内的 hook 状态。
///
/// 调用方每个回合创建一个，并在同一回合的多个事件之间复用（或按产品语义重置
/// `deny_count`）。`depth` 从 [`HOOK_DEPTH_ENV`] 初始化，被 hook 启动的 Kiana
/// 进程因此能续接递归深度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookTurnState {
    /// 本轮已经产生的 deny 数。
    pub deny_count: u32,
    /// 当前递归深度。
    pub depth: u32,
}

impl HookTurnState {
    /// 新回合：`deny_count = 0`，深度来自环境变量。
    pub fn new() -> Self {
        Self {
            deny_count: 0,
            depth: current_hook_depth(),
        }
    }

    /// 指定深度（测试 / 显式控制）。
    pub fn at_depth(depth: u32) -> Self {
        Self {
            deny_count: 0,
            depth,
        }
    }

    /// 重置本回合的 deny 计数（保留深度）。
    pub fn reset_turn(&mut self) {
        self.deny_count = 0;
    }
}

impl Default for HookTurnState {
    fn default() -> Self {
        Self::new()
    }
}

/// 读取当前进程继承的 hook 递归深度。
pub fn current_hook_depth() -> u32 {
    std::env::var(HOOK_DEPTH_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0)
}

/// 单个 hook 的运行记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRunRecord {
    /// 事件。
    pub event: HookEvent,
    /// 来源。
    pub source: HookSource,
    /// handler 类型。
    pub handler: HookHandlerKind,
    /// command 文本、URL 或 prompt 模板。
    pub summary: String,
    /// 运行结果。
    pub outcome: HookAuditOutcome,
    /// 退出码（command）。
    pub exit_code: Option<i32>,
    /// HTTP 状态码。
    pub http_status: Option<u16>,
    /// 保留的 stdout（已截断）。
    pub stdout: String,
    /// 保留的 stderr（已截断）。
    pub stderr: String,
    /// 是否发生输出截断。
    pub output_truncated: bool,
    /// 耗时。
    pub duration: Duration,
    /// 是否 async。
    pub asynchronous: bool,
    /// 执行中的状态文案（配置的 `statusMessage`）。
    pub status_message: Option<String>,
    /// 该次运行产生的警告文本（聚合后写入审计记录）。
    pub warnings: Vec<String>,
}

/// 聚合后的 hook 结果。
#[derive(Debug, Clone, PartialEq)]
pub struct HookOutcome {
    /// 事件。
    pub event: HookEvent,
    /// 合并后的决策。
    pub decision: HookDecision,
    /// deny / ask 的原因（多个 deny 用换行连接）。
    pub reason: Option<String>,
    /// 最终的工具参数（`updatedInput` 顺序替换的结果）。
    pub updated_input: Option<Value>,
    /// 需要注入模型上下文的附加文本（原始、未转义）。
    pub additional_context: Vec<String>,
    /// 展示给用户的消息。
    pub system_messages: Vec<String>,
    /// 模型可见的反馈（非阻塞事件的 exit 2 stderr）。
    pub model_feedback: Vec<String>,
    /// `continue: false` 的停止原因。
    pub stop_reason: Option<String>,
    /// 是否继续执行；`continue: false` 时为 `false`。
    pub continue_execution: bool,
    /// 是否隐藏 stdout。
    pub suppress_output: bool,
    /// `PermissionDenied` 的 `retry`。
    pub retry: Option<bool>,
    /// 非阻塞警告（超时、非零退出、非法 JSON、SSRF 拒绝等）。
    pub warnings: Vec<String>,
    /// 每个 hook 的运行记录（按执行顺序）。
    pub runs: Vec<HookRunRecord>,
    /// 本轮 deny 上限是否被触发（触发后 deny 降级为 ask）。
    pub deny_cap_reached: bool,
}

impl HookOutcome {
    fn new(event: HookEvent) -> Self {
        Self {
            event,
            decision: HookDecision::Passthrough,
            reason: None,
            updated_input: None,
            additional_context: Vec::new(),
            system_messages: Vec::new(),
            model_feedback: Vec::new(),
            stop_reason: None,
            continue_execution: true,
            suppress_output: false,
            retry: None,
            warnings: Vec::new(),
            runs: Vec::new(),
            deny_cap_reached: false,
        }
    }

    /// 是否被 hook 拒绝。
    pub fn is_denied(&self) -> bool {
        self.decision.is_denied()
    }

    /// 是否要求询问用户。
    pub fn is_asking(&self) -> bool {
        self.decision == HookDecision::Ask
    }

    /// deny 的原因（模型可见错误只应出现一次）。
    pub fn blocking_error(&self) -> Option<&str> {
        if self.is_denied() {
            self.reason.as_deref().or(Some("Blocked by hook"))
        } else {
            None
        }
    }

    /// 拼接并 XML 转义 `additionalContext`；没有内容时返回 `None`。
    ///
    /// 会话层应把返回值放进自己的 XML 标签里（例如 `<hook-context>...</hook-context>`），
    /// 不要直接使用 `additional_context` 原始值。
    pub fn additional_context_xml(&self) -> Option<String> {
        if self.additional_context.is_empty() {
            None
        } else {
            Some(escape_additional_context(
                &self.additional_context.join("\n"),
            ))
        }
    }
}

type AsyncHookJob = Pin<Box<dyn Future<Output = ()> + Send>>;
type AsyncHookJobs = Mutex<Option<mpsc::UnboundedSender<AsyncHookJob>>>;

/// Hook 执行器。
pub struct HookRunner {
    registry: HookRegistry,
    config: HookRunnerConfig,
    client: reqwest::Client,
    policy: CompiledHttpPolicy,
    /// 已消费的 `once` hook 注册索引；只在一次成功运行之后写入。
    consumed_once: Mutex<HashSet<usize>>,
    async_jobs: Arc<AsyncHookJobs>,
    async_shutdown: watch::Sender<()>,
    prompt_executor: OnceLock<Arc<dyn PromptHookExecutor>>,
}

impl fmt::Debug for HookRunner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookRunner")
            .field("registry", &self.registry)
            .field("config", &self.config)
            .field("consumed_once", &self.consumed_once)
            .finish_non_exhaustive()
    }
}

impl HookRunner {
    /// 创建 runner。HTTP URL 白名单编译失败或 HTTP client 构建失败时返回
    /// [`HookError::Config`]。
    pub fn new(registry: HookRegistry, config: HookRunnerConfig) -> Result<Self, HookError> {
        let policy = http::compile_policy(&config.http_policy)?;
        let client = http::build_client()?;
        Ok(Self {
            registry,
            config,
            client,
            policy,
            consumed_once: Mutex::new(HashSet::new()),
            async_jobs: Arc::default(),
            async_shutdown: watch::channel(()).0,
            prompt_executor: OnceLock::new(),
        })
    }

    /// 给 runner 绑定宿主模型执行器。后续调用保留首次绑定的执行器。
    pub fn set_prompt_executor(&self, executor: &Arc<dyn PromptHookExecutor>) {
        self.prompt_executor.get_or_init(|| Arc::clone(executor));
    }

    /// 注册表引用。
    pub fn registry(&self) -> &HookRegistry {
        &self.registry
    }

    /// 配置引用。
    pub fn config(&self) -> &HookRunnerConfig {
        &self.config
    }

    /// 用新回合状态执行一个事件。
    pub async fn run_event(&self, input: &HookInput) -> Result<HookOutcome, HookError> {
        let mut state = HookTurnState::new();
        self.run_event_with_state(input, &mut state).await
    }

    /// 用调用方提供的回合状态执行一个事件。
    pub async fn run_event_with_state(
        &self,
        input: &HookInput,
        state: &mut HookTurnState,
    ) -> Result<HookOutcome, HookError> {
        self.run_event_with_async_completion(input, state, pending, |_, _| {})
            .await
    }

    /// 后台完成时回投运行记录。只有 `asyncRewake` 退出 2 时才附带唤醒键
    /// （工具调用 ID、hook 标识）。调用方提供当前取消域，并选择处理回投的执行器。
    pub async fn run_event_with_async_completion<F>(
        &self,
        input: &HookInput,
        state: &mut HookTurnState,
        cancelled: impl Fn() -> F + Send + Sync,
        completed: impl Fn(HookRunRecord, Option<(Option<String>, u64)>) + Clone + Send + Sync + 'static,
    ) -> Result<HookOutcome, HookError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.validate_input(input)?;
        if state.depth > self.config.max_depth {
            return Err(HookError::RecursionLimit {
                depth: state.depth,
                limit: self.config.max_depth,
            });
        }

        let mut outcome = HookOutcome::new(input.hook_event_name);
        let mut current_input = input.tool_input.clone();
        let mut updated_input: Option<Value> = None;

        let home = ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|path| path.is_absolute());
        let roots = GlobRoots {
            workspace_root: Some(self.config.project_root.as_path()),
            home: home.as_deref(),
        };
        let consumed = self
            .consumed_once
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut consumed_now = Vec::new();

        for (index, hook) in self
            .registry
            .matching_hooks(input)
            .into_iter()
            .filter(|(index, _)| !consumed.contains(index))
        {
            if let Some(condition) = hook.handler.if_condition() {
                let matches = input.tool_name.as_deref().is_some_and(|tool_name| {
                    condition.matches_with_roots(
                        tool_name,
                        current_input.as_ref().unwrap_or(&Value::Null),
                        &roots,
                    )
                });
                if !matches {
                    continue;
                }
            }
            let mut hook_input = input.clone();
            // cwd 固定项目根，不允许调用方/Hook 配置改写。
            hook_input.cwd = self.config.project_root.to_string_lossy().into_owned();
            hook_input.tool_input = current_input.clone();
            let input_json = hook_input.to_json_string();

            let record = match &hook.handler {
                HookHandlerConfig::Command(command) => {
                    if command.is_async || command.async_rewake {
                        let rewake_key = command.async_rewake.then(|| {
                            let mut identity = DefaultHasher::new();
                            hook.source.hash(&mut identity);
                            hook.matcher
                                .as_ref()
                                .map(HookMatcher::pattern)
                                .hash(&mut identity);
                            command.command.hash(&mut identity);
                            command
                                .if_condition
                                .as_ref()
                                .map(|condition| (condition.tool_name(), condition.content()))
                                .hash(&mut identity);
                            (input.tool_use_id.clone(), identity.finish())
                        });
                        let completed_callback = completed.clone();
                        let record = self.start_async_command(
                            hook.source,
                            input.hook_event_name,
                            command,
                            state.depth,
                            &input_json,
                            cancelled(),
                            move |record| {
                                let key = (record.outcome == HookAuditOutcome::Blocked)
                                    .then_some(rewake_key)
                                    .flatten();
                                completed_callback(record, key);
                            },
                        );
                        if hook.handler.once()
                            && matches!(
                                record.outcome,
                                HookAuditOutcome::Success | HookAuditOutcome::AsyncStarted
                            )
                        {
                            consumed_now.push(index);
                        }
                        outcome.runs.push(record);
                        continue;
                    }
                    let context = CommandContext {
                        project_root: self.config.project_root.clone(),
                        env_allowlist: self.config.env_allowlist.clone(),
                        depth: state.depth,
                        event: input.hook_event_name,
                        source: hook.source,
                    };
                    let run = command::run_command(
                        &command.command,
                        command.timeout,
                        &input_json,
                        &context,
                        pending(),
                    )
                    .await;
                    self.apply_command_run(
                        &mut outcome,
                        state,
                        hook.source,
                        command,
                        run,
                        &mut current_input,
                        &mut updated_input,
                    )
                }
                HookHandlerConfig::Http(http_config) => {
                    let run =
                        http::run_http(&self.client, http_config, &self.policy, &input_json).await;
                    self.apply_http_run(
                        &mut outcome,
                        state,
                        hook.source,
                        http_config,
                        run,
                        &mut current_input,
                        &mut updated_input,
                    )
                }
                HookHandlerConfig::Prompt(prompt) => {
                    self.run_prompt(
                        &mut outcome,
                        state,
                        hook.source,
                        prompt,
                        &input_json,
                        cancelled(),
                    )
                    .await
                }
            };
            if hook.handler.once()
                && matches!(
                    record.outcome,
                    HookAuditOutcome::Success | HookAuditOutcome::AsyncStarted
                )
            {
                consumed_now.push(index);
            }
            outcome.runs.push(record);
        }

        if !consumed_now.is_empty() {
            self.consumed_once
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend(consumed_now);
        }

        // `updatedInput` 是顺序替换后的最终参数；即使最终 deny，也保留最后一次改写，
        // 由调用方决定是否使用（deny 时不应使用）。没有任何 hook 改写时为 `None`。
        outcome.updated_input = updated_input;
        self.downgrade_policy_config_change(input, &mut outcome);
        Ok(outcome)
    }

    fn downgrade_policy_config_change(&self, input: &HookInput, outcome: &mut HookOutcome) {
        if outcome.event != HookEvent::ConfigChange
            || input.source.as_deref() != Some(POLICY_SETTINGS_SOURCE)
            || outcome.decision == HookDecision::Passthrough
        {
            return;
        }
        outcome.decision = HookDecision::Passthrough;
        outcome.reason = None;
        outcome.warnings.push(
            "policy settings hooks cannot block config changes; decision downgraded to passthrough"
                .to_string(),
        );
    }

    fn validate_input(&self, input: &HookInput) -> Result<(), HookError> {
        if input.hook_event_name.requires_tool_name()
            && input
                .tool_name
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(HookError::InvalidInput(format!(
                "{} requires a non-empty tool_name",
                input.hook_event_name
            )));
        }
        Ok(())
    }

    async fn run_prompt(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        hook: &PromptHookConfig,
        input_json: &str,
        cancelled: impl Future<Output = ()>,
    ) -> HookRunRecord {
        let started = Instant::now();
        let event = outcome.event;
        let mut model = hook.model.clone();
        let executor = self.prompt_executor.get().map(Arc::as_ref);
        let _lifecycle = executor.map(|executor| {
            executor.status(
                event,
                PromptHookStatus::Started(hook.status_message.as_deref()),
            );
            PromptLifecycle { executor, event }
        });
        let response = tokio::select! {
            biased;
            () = cancelled => Err(PromptHookError::Request("cancelled".to_owned())),
            result = tokio::time::timeout(hook.timeout, async {
                let executor = executor.ok_or_else(|| {
                    PromptHookError::Request("no prompt hook executor is configured".to_owned())
                })?;
                let (selected_model, request) = executor.execute(PromptHookRequest {
                    prompt: render_prompt(&hook.prompt, input_json),
                    model: hook.model.clone(),
                })?;
                model = Some(selected_model);
                let response = request.await?;
                model = Some(response.model);
                parse_response(&response.text)
            }) => result.unwrap_or_else(|_| Err(PromptHookError::Request(format!(
                "timed out after {}s", hook.timeout.as_secs_f32()
            )))),
        };

        let warnings_start = outcome.warnings.len();
        let result = match response {
            Ok((true, _)) => {
                if event != HookEvent::Notification {
                    self.apply_decision(outcome, state, source, HookDecision::Allow, None);
                }
                HookAuditOutcome::Success
            }
            Ok((false, reason)) if event != HookEvent::Notification => {
                self.apply_decision(outcome, state, source, HookDecision::Deny, reason);
                HookAuditOutcome::Blocked
            }
            Ok((false, reason)) => {
                let reason = reason.as_deref().unwrap_or("condition was not met");
                outcome.warnings.push(format!(
                    "{source} prompt hook returned a denial for Notification: {reason}"
                ));
                HookAuditOutcome::Warning
            }
            Err(error) => {
                if let PromptHookError::Provider { model: actual, .. } = &error {
                    model = Some(actual.clone());
                }
                outcome
                    .warnings
                    .push(format!("{source} prompt hook: {error}"));
                HookAuditOutcome::Warning
            }
        };
        let mut record = HookRunRecord {
            event,
            source,
            handler: HookHandlerKind::Prompt(model),
            summary: hook.prompt.clone(),
            outcome: result,
            exit_code: None,
            http_status: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            duration: started.elapsed(),
            asynchronous: false,
            status_message: hook.status_message.clone(),
            warnings: Vec::new(),
        };
        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_command_run(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        command: &CommandHookConfig,
        run: command::CommandRun,
        current_input: &mut Option<Value>,
        updated_input_out: &mut Option<Value>,
    ) -> HookRunRecord {
        let mut record = HookRunRecord {
            event: outcome.event,
            source,
            handler: HookHandlerKind::Command,
            summary: command.command.clone(),
            outcome: HookAuditOutcome::Success,
            exit_code: run.exit_code,
            http_status: None,
            stdout: run.stdout.text.clone(),
            stderr: run.stderr.text.clone(),
            output_truncated: run.stdout.truncated || run.stderr.truncated,
            duration: run.duration,
            asynchronous: false,
            status_message: command.status_message.clone(),
            warnings: Vec::new(),
        };
        let warnings_start = outcome.warnings.len();

        if let Some(error) = run.spawn_error {
            record.outcome = HookAuditOutcome::SpawnError;
            outcome.warnings.push(format!(
                "{source} command hook `{}` failed to start: {error}",
                command.command
            ));
            self.finish_run_record(&mut record, outcome, warnings_start);
            return record;
        }

        if run.timed_out {
            record.outcome = HookAuditOutcome::Timeout;
            outcome.warnings.push(format!(
                "{source} command hook `{}` timed out after {}s and its process group was killed",
                command.command,
                command.timeout.as_secs_f32()
            ));
            self.finish_run_record(&mut record, outcome, warnings_start);
            return record;
        }

        match run.exit_code {
            Some(0) => match parse_stdout(&run.stdout.text) {
                ParsedStdout::Empty => {}
                ParsedStdout::Plain(text) => {
                    if outcome.event.plain_stdout_is_context() {
                        outcome.additional_context.push(text);
                    }
                }
                ParsedStdout::Json(json) => {
                    if let Some(updated) = self.apply_json_output(
                        outcome,
                        state,
                        source,
                        &json,
                        Some(&mut record.outcome),
                    ) {
                        *current_input = Some(updated.clone());
                        *updated_input_out = Some(updated);
                    }
                }
                ParsedStdout::InvalidJson { error, .. } => {
                    record.outcome = HookAuditOutcome::InvalidOutput;
                    outcome.warnings.push(format!(
                        "{source} command hook `{}` produced invalid output: {error}",
                        command.command
                    ));
                }
            },
            Some(2) if outcome.event == HookEvent::Notification => {
                record.outcome = HookAuditOutcome::Warning;
                outcome.warnings.push(notification_exit_two_warning(
                    source,
                    &command.command,
                    &run.stderr.text,
                ));
            }
            Some(2) => {
                record.outcome = HookAuditOutcome::Blocked;
                let mut reason = run.stderr.text.trim().to_string();
                // 退出码 2 时 stdout 仍可能是 JSON；应用其中的 systemMessage /
                // updatedInput 等字段，但最终决策固定为 deny（exit 2 优先）。
                if let ParsedStdout::Json(json) = parse_stdout(&run.stdout.text) {
                    if reason.is_empty() {
                        reason = json
                            .hook_specific_output
                            .as_ref()
                            .and_then(|specific| {
                                if outcome.event == HookEvent::PermissionRequest {
                                    return specific
                                        .permission_request_decision()
                                        .filter(|_| specific.matches_event(outcome.event))
                                        .and_then(|(_, _, message)| message.map(str::to_owned));
                                }
                                specific.permission_decision_reason.clone()
                            })
                            .or_else(|| json.reason.clone())
                            .unwrap_or_default();
                    }
                    // 只应用 non-decision 字段（systemMessage / updatedInput /
                    // additionalContext）；决策由下面的 exit-2 强制 deny 决定，
                    // 避免同一个 hook 的 deny 被计数两次。
                    if let Some(updated) =
                        self.apply_json_output(outcome, state, source, &json, None)
                    {
                        *current_input = Some(updated.clone());
                        *updated_input_out = Some(updated);
                    }
                }
                if reason.is_empty() {
                    reason = "Blocked by hook".to_string();
                }
                if outcome.event.blocks_on_exit_two() {
                    self.apply_decision(outcome, state, source, HookDecision::Deny, Some(reason));
                } else if outcome.event.feedback_on_exit_two() {
                    outcome.model_feedback.push(reason);
                } else {
                    outcome.warnings.push(format!(
                        "{source} command hook `{}` returned exit code 2, which is not blocking for {}; ignored",
                        command.command, outcome.event
                    ));
                }
            }
            Some(code) => {
                record.outcome = HookAuditOutcome::Warning;
                let stderr = run.stderr.text.trim();
                outcome.warnings.push(format!(
                    "{source} command hook `{}` exited with status {code}{}",
                    command.command,
                    if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(": {stderr}")
                    }
                ));
            }
            None => {
                record.outcome = HookAuditOutcome::Warning;
                outcome.warnings.push(format!(
                    "{source} command hook `{}` was terminated by a signal",
                    command.command
                ));
            }
        }

        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_http_run(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        hook: &HttpHookConfig,
        run: http::HttpRun,
        current_input: &mut Option<Value>,
        updated_input_out: &mut Option<Value>,
    ) -> HookRunRecord {
        let mut record = HookRunRecord {
            event: outcome.event,
            source,
            handler: HookHandlerKind::Http,
            summary: hook.url.clone(),
            outcome: HookAuditOutcome::Success,
            exit_code: None,
            http_status: run.status,
            stdout: run.body.text.clone(),
            stderr: String::new(),
            output_truncated: run.body.truncated,
            duration: run.duration,
            asynchronous: false,
            status_message: None,
            warnings: Vec::new(),
        };
        let warnings_start = outcome.warnings.len();

        for warning in &run.warnings {
            outcome
                .warnings
                .push(format!("{source} HTTP hook `{}`: {warning}", hook.url));
        }

        if run.timed_out {
            record.outcome = HookAuditOutcome::Timeout;
            outcome.warnings.push(format!(
                "{source} HTTP hook `{}` timed out after {}s",
                hook.url,
                hook.timeout.as_secs_f32()
            ));
        } else if let Some(error) = run.error {
            record.outcome = HookAuditOutcome::SpawnError;
            outcome
                .warnings
                .push(format!("{source} HTTP hook `{}` failed: {error}", hook.url));
        } else if !matches!(run.status, Some(200..=299)) {
            record.outcome = HookAuditOutcome::Warning;
        } else if let Some(json) = run.json {
            if let Some(updated) =
                self.apply_json_output(outcome, state, source, &json, Some(&mut record.outcome))
            {
                *current_input = Some(updated.clone());
                *updated_input_out = Some(updated);
            }
        } else if !run.body.text.trim().is_empty() {
            record.outcome = HookAuditOutcome::InvalidOutput;
        }

        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }

    /// 应用 JSON 输出；提供审计结果时同时处理决策。返回有效的 `updatedInput`。
    fn apply_json_output(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        json: &HookJsonOutput,
        audit_outcome: Option<&mut HookAuditOutcome>,
    ) -> Option<Value> {
        if json.suppress_output == Some(true) {
            outcome.suppress_output = true;
        }
        if let Some(message) = &json.system_message {
            outcome.system_messages.push(message.clone());
        }
        if outcome.event == HookEvent::Notification {
            return None;
        }
        if json.continue_execution == Some(false) {
            outcome.continue_execution = false;
            if let Some(reason) = &json.stop_reason {
                outcome.stop_reason = Some(reason.clone());
            }
        }

        let mut decision: Option<HookDecision> = None;
        let mut reason = json.reason.clone();
        match json.decision.as_deref() {
            Some("approve" | "allow") => {
                if outcome.event == HookEvent::PreToolUse {
                    decision = Some(HookDecision::Allow);
                }
            }
            Some("ask") => decision = Some(HookDecision::Ask),
            Some("block" | "deny") => decision = Some(HookDecision::Deny),
            Some(other) => outcome.warnings.push(format!(
                "{source} hook returned unknown decision {other:?}; ignored"
            )),
            None => {}
        }

        let mut updated_input = None;
        if let Some(specific) = &json.hook_specific_output {
            if !specific.matches_event(outcome.event) {
                outcome.warnings.push(format!(
                    "{source} hook returned hookSpecificOutput for {:?}, expected {:?}; event-specific fields ignored",
                    specific.hook_event_name.as_deref().unwrap_or(""),
                    outcome.event.as_str()
                ));
            } else {
                if let Some(permission) = &specific.permission_decision {
                    if outcome.event == HookEvent::PreToolUse {
                        match permission.as_str() {
                            "allow" => decision = Some(HookDecision::Allow),
                            "ask" => decision = Some(HookDecision::Ask),
                            "deny" => decision = Some(HookDecision::Deny),
                            other => outcome.warnings.push(format!(
                                "{source} hook returned unknown permissionDecision {other:?}; ignored"
                            )),
                        }
                        if let Some(permission_reason) = &specific.permission_decision_reason {
                            reason = Some(permission_reason.clone());
                        }
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set permissionDecision on {}; only PreToolUse uses it",
                            outcome.event
                        ));
                    }
                }

                if let Some(context) = &specific.additional_context {
                    if outcome.event.accepts_additional_context() {
                        outcome.additional_context.push(context.clone());
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set additionalContext on {}; event does not accept it",
                            outcome.event
                        ));
                    }
                }

                let rewrite = if outcome.event == HookEvent::PermissionRequest {
                    if let Some((behavior, input, message)) = specific.permission_request_decision()
                    {
                        match behavior {
                            "allow" => {
                                decision = Some(HookDecision::Allow);
                                // 退出码 2 的拒绝优先，且不向后续 hook 传递改写。
                                input.filter(|_| audit_outcome.is_some())
                            }
                            "deny" => {
                                decision = Some(HookDecision::Deny);
                                reason = message.map(str::to_owned).or(reason);
                                None
                            }
                            other => {
                                outcome.warnings.push(format!(
                                    "{source} hook returned unknown permission request behavior {other:?}; ignored"
                                ));
                                None
                            }
                        }
                    } else {
                        None
                    }
                } else if outcome.event == HookEvent::PreToolUse {
                    specific.updated_input.as_ref()
                } else {
                    if specific.updated_input.is_some() {
                        outcome.warnings.push(format!(
                            "{source} hook set updatedInput on {}; only PreToolUse and PermissionRequest can rewrite tool input",
                            outcome.event
                        ));
                    }
                    None
                };
                if let Some(input) = rewrite {
                    if input.is_object() {
                        updated_input = Some(input.clone());
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook returned non-object updatedInput; ignored"
                        ));
                    }
                }

                if let Some(retry) = specific.retry {
                    if outcome.event == HookEvent::PermissionDenied {
                        outcome.retry = Some(retry);
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set retry on {}; only PermissionDenied uses it",
                            outcome.event
                        ));
                    }
                }
            }
        }

        if let (Some(audit_outcome), Some(decision)) = (audit_outcome, decision) {
            if decision == HookDecision::Deny {
                *audit_outcome = HookAuditOutcome::Blocked;
            }
            self.apply_decision(outcome, state, source, decision, reason);
        }

        updated_input
    }

    fn apply_decision(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        decision: HookDecision,
        reason: Option<String>,
    ) {
        let mut decision = decision;
        if decision == HookDecision::Deny
            && self.config.max_denies_per_turn > 0
            && state.deny_count >= self.config.max_denies_per_turn
        {
            outcome.deny_cap_reached = true;
            outcome.warnings.push(format!(
                "{source} hook deny downgraded to ask: the per-turn deny cap ({}) was reached",
                self.config.max_denies_per_turn
            ));
            decision = HookDecision::Ask;
        } else if decision == HookDecision::Deny {
            state.deny_count = state.deny_count.saturating_add(1);
        }

        outcome.decision = outcome.decision.merge(decision);
        if matches!(decision, HookDecision::Deny | HookDecision::Ask)
            && let Some(reason) = reason.filter(|reason| !reason.trim().is_empty())
        {
            match &mut outcome.reason {
                Some(existing) => {
                    existing.push('\n');
                    existing.push_str(&reason);
                }
                None => outcome.reason = Some(reason),
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "异步启动需要同时传入来源、事件、命令配置、深度、输入、取消与完成回调"
    )]
    fn start_async_command(
        &self,
        source: HookSource,
        event: HookEvent,
        command: &CommandHookConfig,
        depth: u32,
        input_json: &str,
        cancelled: impl Future<Output = ()> + Send + 'static,
        completed: impl FnOnce(HookRunRecord) + Send + 'static,
    ) -> HookRunRecord {
        let record = HookRunRecord {
            event,
            source,
            handler: HookHandlerKind::Command,
            summary: command.command.clone(),
            outcome: HookAuditOutcome::AsyncStarted,
            exit_code: None,
            http_status: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            duration: Duration::ZERO,
            asynchronous: true,
            status_message: command.status_message.clone(),
            warnings: Vec::new(),
        };
        self.audit(&record);

        let audit = Arc::clone(&self.config.audit);
        let context = CommandContext {
            project_root: self.config.project_root.clone(),
            env_allowlist: self.config.env_allowlist.clone(),
            depth,
            event,
            source,
        };
        let timeout = command.timeout;
        let input = input_json.to_owned();
        let mut finished = record.clone();
        let mut shutdown = self.async_shutdown.subscribe();
        self.schedule_async_command(async move {
            let cancelled = async {
                tokio::select! {
                    _ = shutdown.changed() => {},
                    () = cancelled => {},
                }
            };
            let run =
                command::run_command(&finished.summary, timeout, &input, &context, cancelled).await;
            if run.cancelled {
                return;
            }

            finished.exit_code = run.exit_code;
            finished.duration = run.duration;
            finished.stdout = run.stdout.text;
            finished.stderr = run.stderr.text;
            finished.output_truncated = run.stdout.truncated || run.stderr.truncated;
            let summary = &finished.summary;
            let (outcome, warning) = if run.timed_out {
                (
                    HookAuditOutcome::Timeout,
                    Some(format!(
                        "{source} async command hook `{summary}` timed out after {}s",
                        timeout.as_secs_f32()
                    )),
                )
            } else if let Some(error) = run.spawn_error {
                (HookAuditOutcome::SpawnError, Some(error))
            } else {
                match finished.exit_code {
                    Some(0) => (HookAuditOutcome::Success, None),
                    Some(2) if event == HookEvent::Notification => (
                        HookAuditOutcome::Warning,
                        Some(notification_exit_two_warning(
                            source,
                            summary,
                            &finished.stderr,
                        )),
                    ),
                    Some(2) => (HookAuditOutcome::Blocked, None),
                    code => {
                        let status = code.map_or_else(
                            || "without an exit code".to_owned(),
                            |code| format!("with status {code}"),
                        );
                        let stderr = finished.stderr.trim();
                        let detail = if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        };
                        (
                            HookAuditOutcome::Warning,
                            Some(format!(
                                "{source} async command hook `{summary}` exited {status}{detail}"
                            )),
                        )
                    }
                }
            };
            finished.outcome = outcome;
            finished.warnings.extend(warning);
            audit.record(finished.audit_record());
            completed(finished);
        });

        record
    }

    fn schedule_async_command(&self, job: impl Future<Output = ()> + Send + 'static) {
        let mut sender = self
            .async_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if sender
            .as_ref()
            .is_some_and(mpsc::UnboundedSender::is_closed)
        {
            sender.take();
        }
        let sender = sender.get_or_insert_with(|| {
            let (sender, mut jobs) = mpsc::unbounded_channel::<AsyncHookJob>();
            let active = Arc::clone(&self.async_jobs);
            tokio::spawn(async move {
                loop {
                    let next = {
                        let mut sender = active
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let next = jobs.try_recv().ok();
                        // 与提交方在同一把锁下交接。队列清空后让 worker 退出。
                        if next.is_none() {
                            sender.take();
                        }
                        next
                    };
                    let Some(job) = next else { break };
                    job.await;
                }
            });
            sender
        });
        let _ = sender.send(Box::pin(job));
    }

    /// 把本次 handler 产生的警告写进运行记录，再写审计。
    fn finish_run_record(
        &self,
        record: &mut HookRunRecord,
        outcome: &HookOutcome,
        warnings_start: usize,
    ) {
        record.warnings = outcome.warnings[warnings_start..].to_vec();
        self.audit(record);
    }

    fn audit(&self, record: &HookRunRecord) {
        self.config.audit.record(record.audit_record());
    }
}

struct PromptLifecycle<'a> {
    executor: &'a dyn PromptHookExecutor,
    event: HookEvent,
}

impl Drop for PromptLifecycle<'_> {
    fn drop(&mut self) {
        self.executor.status(self.event, PromptHookStatus::Finished);
    }
}

fn notification_exit_two_warning(source: HookSource, command: &str, stderr: &str) -> String {
    let mut warning =
        format!("{source} command hook `{command}` returned exit code 2 for Notification");
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        warning.push_str(": ");
        warning.push_str(stderr);
    }
    warning
}

impl HookRunRecord {
    fn audit_record(&self) -> HookAuditRecord {
        HookAuditRecord {
            event: self.event,
            source: self.source,
            handler: self.handler.clone(),
            summary: self.summary.clone(),
            outcome: self.outcome,
            exit_code: self.exit_code,
            http_status: self.http_status,
            duration: self.duration,
            asynchronous: self.asynchronous,
            status_message: self.status_message.clone(),
            warnings: self.warnings.clone(),
        }
    }
}
