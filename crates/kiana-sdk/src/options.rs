//! Launch options and policy controls for a Kiana SDK session.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kiana_protocol::control::InitializeRequest;
use serde_json::Value;

use crate::tools::{
    RegisteredTool, ToolCallError, ToolCallOutput, ToolCallRequest, ToolCallback, ToolDefinition,
    ToolHandler,
};
use crate::{
    CancellationToken, PermissionCallback, PermissionError, PermissionHandler,
    PermissionPromptOutcome, PermissionPromptRequest,
};

mod capabilities;
mod command;
mod validate;

pub use capabilities::CapabilitiesConfig;
pub(crate) use command::LaunchSpec;

/// 实时订阅子进程 `stderr` 每一行诊断输出的回调。
pub type StderrLineCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// 以非交互方式选择子进程使用的会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionMode {
    /// 继续当前项目最近的会话。
    Continue,
    /// 打开明确指定的会话文件或 ID。
    Resume(String),
    /// 从指定会话文件或 ID 创建独立的新会话。
    Fork(String),
    /// 只在内存中保留会话。
    NoSession,
    /// 只在进程内存中保留会话和凭据。
    Ephemeral,
}

/// 启动时请求的沙箱模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    Auto,
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl SandboxMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

/// 启动时请求的工具权限模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    ReadOnly,
    Workspace,
    Default,
    AcceptEdits,
    BypassPermissions,
}

impl PermissionMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Workspace => "workspace",
            Self::Default => "default",
            Self::AcceptEdits => "accept-edits",
            Self::BypassPermissions => "bypass",
        }
    }
}

/// 启动时请求的模型推理档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingLevel {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ThinkingLevel {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// 启动 Kiana 子进程时使用的选项。
///
/// 安全基线：默认启用 `PermissionMode::ReadOnly`，避免无头程序化调用在未声明意图时
/// 意外滑向写入或危险全放开模式。需要写文件或执行命令时，请显式调用
/// [`Self::capabilities`] 或 [`Self::permission_mode`]。
#[derive(Clone)]
pub struct KianaOptions {
    pub executable: PathBuf,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub json_schema: Option<Value>,
    pub extra_args: Vec<String>,
    pub permission_handler: Option<Arc<dyn PermissionHandler>>,
    /// 注册给会话的宿主自定义工具回调。
    pub custom_tools: Vec<RegisteredTool>,
    pub session: Option<SessionMode>,
    /// 精确会话 ID，可用于新会话或作为分叉后的新 ID。
    pub session_id: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub max_turns: Option<u64>,
    pub max_tokens: Option<u64>,
    pub max_cost_usd: Option<f64>,
    pub max_wall_clock_ms: Option<u64>,
    pub sandbox: Option<SandboxMode>,
    /// 工具权限模式。默认为安全只读基线 `Some(PermissionMode::ReadOnly)`。
    pub permission_mode: Option<PermissionMode>,
    pub permission_allow: Vec<String>,
    pub permission_deny: Vec<String>,
    pub permission_ask: Vec<String>,
    /// 无权限回调时自动批准无头模式的 `Ask` 决策，保留 `Deny` 规则和灾难性命令检查。
    pub auto_approve_ask: bool,
    /// 显式信任或拒绝信任当前项目。`None` 沿用 CLI 的信任策略。
    pub trust_project: Option<bool>,
    /// 追加允许访问的工作区目录（映射 `--add-dir`）。
    pub add_dirs: Vec<PathBuf>,
    /// 工具名称和模式列表，按 CLI 的逗号分隔规则传递。
    pub tools: Option<Vec<String>>,
    pub exclude_tools: Option<Vec<String>>,
    pub no_tools: bool,
    pub no_mcp: bool,
    pub no_extensions: bool,
    pub system_prompt: Option<String>,
    pub append_system_prompt: Vec<String>,
    pub thinking: Option<ThinkingLevel>,
    /// 禁用 CLI 启动期的网络操作。
    pub offline: bool,
    /// 连接期发送显式 `initialize` 协议握手请求（用于支持 v1.0 能力协商的宿主）。
    pub initialize: Option<InitializeRequest>,
    /// 连接期等待启动就绪或握手响应的超时时长。默认为 5 秒。
    pub startup_timeout: Duration,
    /// 请求结束会话后等待子进程自行退出的时间。默认为 5 秒。
    pub graceful_shutdown_timeout: Duration,
    /// Unix 上发送 SIGTERM 后等待子进程退出的时间。默认为 2 秒。
    pub termination_timeout: Duration,
    /// 实时接收子进程 `stderr` 诊断行的回调（配合 64 KiB 尾部缓冲）。
    pub on_stderr_line: Option<StderrLineCallback>,
}

impl Default for KianaOptions {
    fn default() -> Self {
        Self {
            executable: PathBuf::from("kiana"),
            cwd: None,
            env: Vec::new(),
            provider: None,
            model: None,
            json_schema: None,
            extra_args: Vec::new(),
            permission_handler: None,
            custom_tools: Vec::new(),
            session: None,
            session_id: None,
            session_dir: None,
            max_turns: None,
            max_tokens: None,
            max_cost_usd: None,
            max_wall_clock_ms: None,
            sandbox: None,
            permission_mode: Some(PermissionMode::ReadOnly),
            permission_allow: Vec::new(),
            permission_deny: Vec::new(),
            permission_ask: Vec::new(),
            auto_approve_ask: false,
            trust_project: None,
            add_dirs: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: false,
            no_mcp: false,
            no_extensions: false,
            system_prompt: None,
            append_system_prompt: Vec::new(),
            thinking: None,
            offline: false,
            initialize: None,
            startup_timeout: Duration::from_secs(5),
            graceful_shutdown_timeout: Duration::from_secs(5),
            termination_timeout: Duration::from_secs(2),
            on_stderr_line: None,
        }
    }
}

impl fmt::Debug for KianaOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env: Vec<_> = self
            .env
            .iter()
            .map(|(key, _)| (key, "<redacted>"))
            .collect();
        let custom_tool_names: Vec<&str> = self
            .custom_tools
            .iter()
            .map(|tool| tool.definition.name.as_str())
            .collect();
        f.debug_struct("KianaOptions")
            .field("executable", &self.executable)
            .field("cwd", &self.cwd)
            .field("env", &env)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("has_json_schema", &self.json_schema.is_some())
            .field("extra_arg_count", &self.extra_args.len())
            .field("has_permission_handler", &self.permission_handler.is_some())
            .field("custom_tools", &custom_tool_names)
            .field("session", &self.session)
            .field("session_id", &self.session_id)
            .field("session_dir", &self.session_dir)
            .field("max_turns", &self.max_turns)
            .field("max_tokens", &self.max_tokens)
            .field("max_cost_usd", &self.max_cost_usd)
            .field("max_wall_clock_ms", &self.max_wall_clock_ms)
            .field("sandbox", &self.sandbox)
            .field("permission_mode", &self.permission_mode)
            .field("permission_allow_count", &self.permission_allow.len())
            .field("permission_deny_count", &self.permission_deny.len())
            .field("permission_ask_count", &self.permission_ask.len())
            .field("auto_approve_ask", &self.auto_approve_ask)
            .field("trust_project", &self.trust_project)
            .field("add_dirs", &self.add_dirs)
            .field("tools", &self.tools)
            .field("exclude_tools", &self.exclude_tools)
            .field("no_tools", &self.no_tools)
            .field("no_mcp", &self.no_mcp)
            .field("no_extensions", &self.no_extensions)
            .field("has_system_prompt", &self.system_prompt.is_some())
            .field(
                "appended_system_prompt_count",
                &self.append_system_prompt.len(),
            )
            .field("thinking", &self.thinking)
            .field("offline", &self.offline)
            .field("has_initialize", &self.initialize.is_some())
            .field("startup_timeout", &self.startup_timeout)
            .field("graceful_shutdown_timeout", &self.graceful_shutdown_timeout)
            .field("termination_timeout", &self.termination_timeout)
            .field("has_stderr_callback", &self.on_stderr_line.is_some())
            .finish()
    }
}

impl KianaOptions {
    /// 使用安全只读基线构造默认选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 按声明式能力集配置权限与沙箱边界。永不隐式开启 `BypassPermissions`。
    pub fn capabilities(mut self, capabilities: CapabilitiesConfig) -> Self {
        self.permission_mode = Some(capabilities.resolved_permission_mode());
        self.sandbox = Some(capabilities.resolved_sandbox_mode());
        if !capabilities.network
            && !self
                .permission_deny
                .iter()
                .any(|rule| rule == "tool:web_fetch")
        {
            self.permission_deny.push("tool:web_fetch".into());
        }
        self
    }

    /// 清除 SDK 默认的 `--permission-mode read-only` 覆盖，沿用 CLI 与项目设置。
    pub fn inherit_cli_permission_mode(mut self) -> Self {
        self.permission_mode = None;
        self
    }

    /// Sets the path or name of the Kiana executable.
    pub fn executable(mut self, executable: impl Into<PathBuf>) -> Self {
        self.executable = executable.into();
        self
    }

    /// Sets the working directory of the Kiana child process.
    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// 为子进程设置一个环境变量。
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Selects the model provider for the session.
    pub fn provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    /// Selects the model for the session.
    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Sets the default schema for structured output.
    pub fn json_schema(mut self, schema: Value) -> Self {
        self.json_schema = Some(schema);
        self
    }

    /// 在生成的 CLI 参数之后附加一个参数。
    pub fn extra_arg(mut self, argument: impl Into<String>) -> Self {
        self.extra_args.push(argument.into());
        self
    }

    /// 安装可由多个会话共享的权限回调。
    pub fn permission_handler(mut self, handler: Arc<dyn PermissionHandler>) -> Self {
        self.permission_handler = Some(handler);
        self
    }

    /// 使用异步闭包处理权限请求。取消令牌随当前请求撤销而触发。
    pub fn on_permission<F, Fut>(self, callback: F) -> Self
    where
        F: Fn(PermissionPromptRequest, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<PermissionPromptOutcome, PermissionError>> + Send + 'static,
    {
        self.permission_handler(Arc::new(PermissionCallback::from_async_fn(callback)))
    }

    /// 使用同步闭包处理权限请求，适用于可以立即返回的决策。
    pub fn on_permission_sync<F>(self, callback: F) -> Self
    where
        F: Fn(
                PermissionPromptRequest,
                CancellationToken,
            ) -> Result<PermissionPromptOutcome, PermissionError>
            + Send
            + Sync
            + 'static,
    {
        self.permission_handler(Arc::new(PermissionCallback::from_fn(callback)))
    }

    /// 注册一个自定义宿主工具定义及其处理器。
    pub fn custom_tool(
        mut self,
        definition: ToolDefinition,
        handler: Arc<dyn ToolHandler>,
    ) -> Self {
        self.custom_tools
            .push(RegisteredTool::new(definition, handler));
        self
    }

    /// 使用异步闭包注册一个宿主自定义工具回调。
    pub fn on_tool<F, Fut>(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        callback: F,
    ) -> Self
    where
        F: Fn(ToolCallRequest, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolCallOutput, ToolCallError>> + Send + 'static,
    {
        self.custom_tool(
            ToolDefinition::new(name, description, input_schema),
            Arc::new(ToolCallback::from_async_fn(callback)),
        )
    }

    /// 使用同步闭包注册一个宿主自定义工具回调。
    pub fn on_tool_sync<F>(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        callback: F,
    ) -> Self
    where
        F: Fn(ToolCallRequest, CancellationToken) -> Result<ToolCallOutput, ToolCallError>
            + Send
            + Sync
            + 'static,
    {
        self.custom_tool(
            ToolDefinition::new(name, description, input_schema),
            Arc::new(ToolCallback::from_fn(callback)),
        )
    }

    /// Selects how the child process opens or creates a session.
    pub fn session(mut self, session: SessionMode) -> Self {
        self.session = Some(session);
        self
    }

    /// Sets the identifier passed to the child process.
    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Sets the directory used for persistent session data.
    pub fn session_dir(mut self, session_dir: impl Into<PathBuf>) -> Self {
        self.session_dir = Some(session_dir.into());
        self
    }

    /// Sets the maximum number of turns for the run.
    pub fn max_turns(mut self, max_turns: u64) -> Self {
        self.max_turns = Some(max_turns);
        self
    }

    /// Sets the token budget for the run.
    pub fn max_tokens(mut self, max_tokens: u64) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    /// Sets the run cost limit in US dollars.
    pub fn max_cost_usd(mut self, max_cost_usd: f64) -> Self {
        self.max_cost_usd = Some(max_cost_usd);
        self
    }

    /// 设置 CLI 墙钟预算，正时长向上舍入到整毫秒。
    pub fn max_wall_clock(mut self, budget: Duration) -> Self {
        let millis = budget.as_nanos().div_ceil(1_000_000);
        self.max_wall_clock_ms = Some(u64::try_from(millis).unwrap_or(u64::MAX));
        self
    }

    /// Selects the child process sandbox preset.
    pub fn sandbox(mut self, sandbox: SandboxMode) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    /// Selects the default tool approval policy.
    pub fn permission_mode(mut self, mode: PermissionMode) -> Self {
        self.permission_mode = Some(mode);
        self
    }

    /// Adds a rule allowing matching tool calls.
    pub fn allow(mut self, rule: impl Into<String>) -> Self {
        self.permission_allow.push(rule.into());
        self
    }

    /// Adds a rule denying matching tool calls.
    pub fn deny(mut self, rule: impl Into<String>) -> Self {
        self.permission_deny.push(rule.into());
        self
    }

    /// Adds a rule requesting approval for matching tool calls.
    pub fn ask(mut self, rule: impl Into<String>) -> Self {
        self.permission_ask.push(rule.into());
        self
    }

    /// 通过 `--yes` 自动批准无头模式的 `Ask` 决策。权限回调和拒绝规则仍然优先。
    pub fn auto_approve_ask(mut self, enabled: bool) -> Self {
        self.auto_approve_ask = enabled;
        self
    }

    /// 为本次启动显式设置项目的信任状态，分别传递 `--approve` 或 `--no-approve`。
    pub fn trust_project(mut self, trusted: bool) -> Self {
        self.trust_project = Some(trusted);
        self
    }

    /// 追加可访问的工作区目录（映射 `--add-dir`）。
    pub fn add_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.add_dirs.push(dir.into());
        self
    }

    /// Replaces the list of enabled built-in tools.
    pub fn tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Replaces the list of built-in tools to hide.
    pub fn exclude_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.exclude_tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Controls whether the child process disables built-in tools.
    pub fn no_tools(mut self, disabled: bool) -> Self {
        self.no_tools = disabled;
        self
    }

    /// Controls whether the child process disables MCP.
    pub fn no_mcp(mut self, disabled: bool) -> Self {
        self.no_mcp = disabled;
        self
    }

    /// Controls whether the child process disables extensions.
    pub fn no_extensions(mut self, disabled: bool) -> Self {
        self.no_extensions = disabled;
        self
    }

    /// Supplies replacement text for the default system prompt.
    pub fn system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Adds text after the effective system prompt.
    pub fn append_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.append_system_prompt.push(prompt.into());
        self
    }

    /// Sets the requested reasoning effort.
    pub fn thinking(mut self, level: ThinkingLevel) -> Self {
        self.thinking = Some(level);
        self
    }

    /// Enables or disables the CLI offline option.
    pub fn offline(mut self, enabled: bool) -> Self {
        self.offline = enabled;
        self
    }

    /// 在 `connect()` 建立连接后立即执行协议 `initialize` 版本与能力握手。
    pub fn initialize(mut self, request: InitializeRequest) -> Self {
        self.initialize = Some(request);
        self
    }

    /// Sets how long to wait for the process initialization handshake.
    pub fn startup_timeout(mut self, timeout: Duration) -> Self {
        self.startup_timeout = timeout;
        self
    }

    /// Sets how long to wait for the process to exit after graceful shutdown begins.
    pub fn graceful_shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.graceful_shutdown_timeout = timeout;
        self
    }

    /// Sets the deadline for reaping the process after termination.
    pub fn termination_timeout(mut self, timeout: Duration) -> Self {
        self.termination_timeout = timeout;
        self
    }

    /// 订阅子进程写往 `stderr` 的每一行诊断输出，便于透传未受信项目告警等信息。
    pub fn on_stderr_line(mut self, callback: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_stderr_line = Some(Arc::new(callback));
        self
    }
}

#[cfg(test)]
mod tests;
