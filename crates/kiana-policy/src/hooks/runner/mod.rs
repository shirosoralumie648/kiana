//! 定义钩子执行器、配置、回合状态与公开结果类型。
//! 注册匹配、事件执行、后台命令与结果聚合由各子模块实现。

mod async_hooks;
mod audit_merge;
mod command_run;
mod execute;
mod once;
mod prompt;
mod registry;

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::Value;

use crate::hooks::audit::{HookAuditOutcome, HookAuditSink, HookHandlerKind, NoopAuditSink};
use crate::hooks::command::DEFAULT_HOOK_ENV_ALLOWLIST;
use crate::hooks::config::HookHandlerConfig;
use crate::hooks::error::HookError;
use crate::hooks::event::{HookDecision, HookEvent, HookSource};
use crate::hooks::http::{self, CompiledHttpPolicy, HttpHookPolicy};
use crate::hooks::matcher::HookMatcher;
use crate::hooks::output::escape_additional_context;
use crate::hooks::prompt::PromptHookExecutor;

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
    pub(super) enforced_denial: bool,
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
            enforced_denial: false,
        }
    }

    /// 是否被 hook 拒绝。
    pub fn is_denied(&self) -> bool {
        self.decision.is_denied()
    }

    /// 是否因钩子执行失败且配置了失败阻断（`onFailure: "block"`）而拒绝。
    pub fn is_failure_blocked(&self) -> bool {
        self.enforced_denial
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

/// Hook 执行器。
pub struct HookRunner {
    registry: HookRegistry,
    config: HookRunnerConfig,
    client: http::HttpClients,
    policy: CompiledHttpPolicy,
    once_hooks: once::OnceHooks,
    async_jobs: async_hooks::AsyncJobs,
    prompt_executor: OnceLock<Arc<dyn PromptHookExecutor>>,
}

impl fmt::Debug for HookRunner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookRunner")
            .field("registry", &self.registry)
            .field("config", &self.config)
            .field("once_hooks", &self.once_hooks)
            .finish_non_exhaustive()
    }
}

impl HookRunner {
    /// 创建 runner。HTTP URL 白名单编译失败或 HTTP client 构建失败时返回
    /// [`HookError::Config`]。
    pub fn new(registry: HookRegistry, config: HookRunnerConfig) -> Result<Self, HookError> {
        let policy = http::compile_policy(&config.http_policy)?;
        let client = http::build_clients()?;
        Ok(Self {
            registry,
            config,
            client,
            policy,
            once_hooks: once::OnceHooks::default(),
            async_jobs: async_hooks::AsyncJobs::default(),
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
}

#[cfg(test)]
mod tests;
