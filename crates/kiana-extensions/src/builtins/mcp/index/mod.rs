//! 内建 MCP 扩展的公开入口、扩展选项和共享状态，对应 `extensions/mcp/index.ts`。
//! 会话先登记连接并在后台启动，首个提示按运行模式等待服务器连接（`-p`/JSON 等全部，TUI/RPC 等 direct 前缀）。
//! 连接回调通过通道交给本地任务注册工具和更新界面，连接尝试标识用于丢弃过期事件。
//! 子模块分别负责连接、会话生命周期、工具与提示注册，以及 `/mcp` 命令和管理器。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, MutexGuard};

use futures::future::Shared;
use indexmap::IndexMap;
use kiana_config::mcp_governance::McpGovernanceDecision;
use kiana_config::{McpGovernance, McpServerDecision, McpServerDecisionReason};
use kiana_core::mcp_servers::McpServerConfig;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{ExtensionApi, ExtensionContextApi};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::builtins::mcp::approval::ProjectApprovalStatus;
use crate::builtins::mcp::config::{
    LoadedMcpConfig, McpExposure, McpServerConfigPatch, McpServerEntry, McpServerScope,
};
use crate::builtins::mcp::modern::McpRequests;
use crate::builtins::mcp::oauth::McpOAuthCredentialStore;
use crate::builtins::mcp::runtime::{McpServerConnection, McpServerLog};

use server_section::is_enabled_entry;

mod command;
mod connection;
mod connection_auth;
mod effect_entrypoints;
mod install;
mod lifecycle;
mod login_ui;
mod manager;
#[cfg(feature = "tui")]
mod manager_menu;
pub mod panel;
mod project_review;
mod prompt_updates;
mod prompts;
mod resource_registration;
mod server_actions;
mod server_section;
mod server_status;
mod state_helpers;
mod text;
mod tool_catalog;
mod tool_definition;
mod tool_registration;

pub use crate::builtins::mcp::modern::{McpSamplingError, McpSamplingFn};
pub use crate::builtins::mcp::runtime::McpTransportFactory;
pub use install::create_mcp_extension;
pub use prompts::{
    build_mcp_prompt_content, escape_mcp_prompt_text, mcp_prompt_command_name,
    parse_prompt_arguments,
};
pub use server_section::{MAX_SERVERS_SECTION_CHARS, MCP_SERVERS_SECTION, render_servers_section};

/// 读取配置的回调（TS `loadConfig`）。
pub type McpLoadConfigFn = Arc<dyn Fn(&dyn ExtensionContextApi) -> LoadedMcpConfig + Send + Sync>;
/// 保存配置的回调（TS `updateConfig`）。`Err` 是 `error.message`。
pub type McpUpdateConfigFn =
    Arc<dyn Fn(&McpServerEntry, &McpServerConfigPatch) -> Result<(), String> + Send + Sync>;
/// 打开 URL 的回调（TS `openUrl`）。
pub type OpenUrlFn = Arc<dyn Fn(&str) + Send + Sync>;

/// Supplies the current session governance snapshot.
pub type McpPolicyProvider = Arc<dyn Fn() -> Arc<McpGovernance> + Send + Sync>;

/// 扩展选项。TS: `McpExtensionOptions`。
#[derive(Clone, Default)]
pub struct McpExtensionOptions {
    /// 读取配置；缺省从 agent 目录与受信任项目读取 `mcp.json`。
    pub load_config: Option<McpLoadConfigFn>,
    /// 传输工厂；缺省用服务器配置构造 stdio / streamable HTTP 传输。
    pub create_transport: Option<McpTransportFactory>,
    /// Override the model request performed after a user approves server sampling.
    pub sampling: Option<McpSamplingFn>,
    /// 凭据存储；缺省用 agent 目录的 `mcp-auth.json`。
    pub credentials: Option<Arc<McpOAuthCredentialStore>>,
    /// 服务器日志文件；缺省 `<agentDir>/mcp.log`。
    pub log_path: Option<PathBuf>,
    /// 打开 OAuth 授权 URL；缺省用平台浏览器。
    pub open_url: Option<OpenUrlFn>,
    /// 保存 `/mcp` 的改动（`override` 优先，否则 `source`）。缺省编辑该 `mcp.json`。
    pub update_config: Option<McpUpdateConfigFn>,
    /// 首个 prompt 等待服务器启动连接的毫秒数。缺省 10000。
    ///
    /// `Print`/`Json` 等待全部可用服务器；`Tui`/`Rpc` 等待到最后一个 direct 服务器为止。
    pub startup_wait_ms: Option<u64>,
    /// 注入会话策略快照；缺省在会话启动时读取标准设置层。
    pub policy: Option<Arc<McpGovernance>>,
    /// 提供当前策略快照，优先于 `policy`，在启动及每次工具调用时查询。
    pub policy_provider: Option<McpPolicyProvider>,
    /// stdio 子进程沙箱。`None` 时依次回退到进程级默认 manager（宿主通过
    /// [`crate::builtins::install_default_mcp_sandbox`] 安装）与 `KIANA_SANDBOX_POLICY`
    /// （与 bash/powershell 的 env 入口一致；两者都没有则直接 spawn）。
    ///
    /// 显式传入 `SandboxManager` 后，`create_default_transport` 会对每个 stdio 服务器
    /// 先做 `ExecutionPolicy::resolve("mcp", McpProcess)`，再在沙箱中 spawn；后端不可用
    /// 时连接失败，不会静默回退到无沙箱。
    pub sandbox: Option<Arc<kiana_sandbox::SandboxManager>>,
}

pub(super) fn governance_decision(
    governance: &McpGovernance,
    entry: &McpServerEntry,
) -> McpGovernanceDecision {
    match &entry.config {
        McpServerConfig::Stdio(config) => {
            let command: Vec<_> = std::iter::once(config.command.clone())
                .chain(config.args.iter().flatten().cloned())
                .collect();
            governance.decision(&entry.name, Some(&command), None)
        }
        McpServerConfig::Http(config) => governance.decision(&entry.name, None, Some(&config.url)),
    }
}

pub(super) fn blocked_by_policy(reason: &str) -> String {
    format!("blocked by policy: {reason}")
}

type PolicySnapshot = Result<Option<Arc<McpGovernance>>, String>;

fn policy_block_reason(policy: &PolicySnapshot, entry: &McpServerEntry) -> Option<String> {
    match policy {
        Ok(Some(governance)) => {
            let decision = governance_decision(governance, entry);
            (decision.policy == McpServerDecision::Denied)
                .then(|| policy_reason_label(decision.reason.as_ref()).to_owned())
        }
        Ok(None) => None,
        Err(_) => Some("governance settings unavailable".to_string()),
    }
}

pub(super) fn policy_reason_label(reason: Option<&McpServerDecisionReason>) -> &str {
    reason.map_or("denied", McpServerDecisionReason::as_blocked_by)
}

/// `mcp_servers` section 需要的一个服务器。TS: `McpServerListing`。
#[derive(Debug, Clone)]
pub struct McpServerListing {
    /// 配置条目。
    pub entry: McpServerEntry,
    /// 连接信息（连接前没有）。
    pub connection: Option<McpServerConnectionInfo>,
}

/// `McpServerListing.connection`：目前只有服务器 instructions。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerConnectionInfo {
    /// 服务器 `initialize` 返回的 instructions。
    pub instructions: Option<String>,
}

/// 一个配置好的服务器。TS: `interface McpServer`（内部）。
///
/// # 生命周期字段
///
/// - `attempt`：每次 `start_connection`（首次启动或重新启用时）分配一个新值；`reconnect`
///   沿用当前 attempt 并复用 `start_is_current` 的判定。异步步骤用它判断自己是否已被更新的
///   尝试取代（见 `start_is_current`）；`None` 表示没有进行中的尝试（禁用或会话尚未启动）。
/// - `ready`：本次尝试的 `(id, 接收端)`。`start_connection` 在返回 future 之前同步登记，
///   因此调用方紧接着就能等到它；`closing` 也用同样的 `(id, 接收端)` 形式表示“旧连接正在
///   关闭”，让紧随其后的启用可以先等关闭完成。
/// - `connection`：当前持有的连接。禁用时被取出（`take`），随后由 `closing` 跟踪关闭进度。
/// - `message`：最近一次 `/mcp` 动作的结果；管理器菜单把它放在 `error` 里显示。
#[derive(Clone)]
struct McpServer {
    entry: McpServerEntry,
    project_approval: Option<ProjectApprovalStatus>,
    paused: bool,
    blocked_by: Option<String>,
    connection: Option<Arc<McpServerConnection>>,
    /// 扩展注册的服务器：注册时的配置 JSON，用于检测重新注册。
    registered_config: Option<String>,
    /// 最近一次 `/mcp` 动作的失败结果。
    #[cfg(feature = "tui")]
    message: Option<String>,
    /// 当前连接尝试的标识。
    attempt: Option<u64>,
    /// 本次尝试结束（连接或失败）的信号。
    ready: Option<(u64, watch::Receiver<bool>)>,
    /// 已分离连接的清理信号；替换连接前等待它。
    #[cfg(any(test, feature = "tui"))]
    closing: Option<(u64, watch::Receiver<bool>)>,
}

impl McpServer {
    fn new(entry: McpServerEntry) -> Self {
        McpServer {
            paused: false,
            project_approval: (entry.scope == Some(McpServerScope::Project))
                .then_some(ProjectApprovalStatus::GovernanceUnavailable),
            entry,
            blocked_by: None,
            connection: None,
            registered_config: None,
            #[cfg(feature = "tui")]
            message: None,
            attempt: None,
            ready: None,
            #[cfg(any(test, feature = "tui"))]
            closing: None,
        }
    }

    fn governance_status_text(&self) -> Option<String> {
        if let Some(reason) = &self.blocked_by {
            return Some(blocked_by_policy(reason));
        }
        self.project_approval
            .as_ref()?
            .describe_state()
            .map(str::to_owned)
    }

    fn is_available(&self) -> bool {
        !self.paused
            && self.blocked_by.is_none()
            && matches!(
                self.project_approval,
                None | Some(ProjectApprovalStatus::Approved)
            )
            && is_enabled_entry(&self.entry)
    }
}

/// 扩展的共享状态（`Send + Sync`：`Send + Sync` 的工具回调与连接回调会读取它）。
struct State {
    /// 当前会话的服务器：配置文件条目在前、扩展注册的在后（`session_start` 决定顺序）。
    servers: Vec<McpServer>,
    policy: PolicySnapshot,
    policy_provider: Option<McpPolicyProvider>,
    /// `mcp.json` 读到的条目快照；`registered_servers` 用它判断扩展注册是否被配置覆盖。
    configured_entries: Vec<McpServerEntry>,
    /// 配置读取/校验错误（逐字），由 `/mcp` 与 `report_problems` 展示。
    config_errors: Vec<String>,
    manifest_errors: Vec<String>,
    /// 受信任项目的 `mcp.json`（`/mcp` 把全局服务器的改动写在这里）。
    project_config: Option<String>,
    /// 被 `mcp.json` 覆盖的已注册服务器说明。
    overridden: Vec<String>,
    /// `mcp.json` 的 `autoEnableCodemode`，缺省 `true`（只影响 codemode，不影响 tool_search）。
    auto_enable_codemode: bool,
    /// 本会话是否已发出过“codemode 工具不可达”的警告。
    warned_unreachable: bool,
    /// 本会话是否已有 prompt 等待过启动连接。
    waited_for_startup: bool,
    /// 会话工作目录（stdio 服务器用）。
    session_cwd: PathBuf,
    /// 由会话解析的 stdio 子进程环境覆盖。
    settings_env: Arc<IndexMap<String, String>>,
    /// 会话的模型注册表（解析 `auth.provider` token）。
    model_registry: Option<kiana_config::models::registry::ModelRegistry>,
    /// 注入的凭据存储；`None` 时由 `credentials_for` 首次使用时按默认路径创建。
    credentials: Option<Arc<McpOAuthCredentialStore>>,
    /// `options.log_path`（未解析时用 `<agentDir>/mcp.log`）。
    log_path: Option<PathBuf>,
    /// 整个扩展共享的服务器日志（TS 的 `serverLog ??= new McpServerLog(...)`）。
    ///
    /// 一个实例内缓存文件大小，多个连接写同一文件时轮转阈值才准确。
    server_log: Option<Arc<McpServerLog>>,
    /// 当前会话的取消令牌；`session_start` 换新，`session_shutdown` 取消。
    session: CancellationToken,
    requests: Option<McpRequests>,
    /// Host tool name → original server and wire name. Retired names stay reserved.
    tool_owners: HashMap<String, (String, String)>,
    effect_trackers: HashMap<String, super::tools::effects::Effects>,
    /// 当前会话的写合同读取回执与指标（只在内存，不落盘）。
    write_receipts: super::tools::write_contract::WriteReceipts,
    mcp_recovery_command_registered: bool,
    /// Latest published catalog in normalized server/tool order.
    registered_tools: IndexMap<String, tool_registration::RegisteredTool>,
    /// 资源工具最后一次注册的 exposure；没有带资源的服务器前是 `None`。
    resource_tools_exposure: Option<McpExposure>,
    /// 等待登录的服务器：`(attempt, connection, 登录时的 token 快照)`。
    tokens_at_sign_in: Vec<(u64, McpServerConnection, String)>,
}

impl State {
    fn reset_request_session(
        &mut self,
        context: &Arc<dyn ExtensionContextApi>,
        options: &McpExtensionOptions,
        lifetime: &CancellationToken,
    ) {
        self.session.cancel();
        self.session = lifetime.child_token();
        self.requests = McpRequests::start(
            context,
            context.has_ui(),
            options.sampling.clone(),
            self.session.clone(),
        );
    }

    /// 空状态：`session` 一开始就是已取消的（TS 的 `new AbortController(); session.abort()`），
    /// 因此 `session_start` 之前任何 `start_is_current` 都为假。
    fn new() -> Self {
        let session = CancellationToken::new();
        session.cancel();
        State {
            servers: Vec::new(),
            policy: Ok(None),
            policy_provider: None,
            configured_entries: Vec::new(),
            config_errors: Vec::new(),
            manifest_errors: Vec::new(),
            project_config: None,
            overridden: Vec::new(),
            auto_enable_codemode: true,
            warned_unreachable: false,
            waited_for_startup: false,
            session_cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            settings_env: Arc::default(),
            model_registry: None,
            credentials: None,
            log_path: None,
            server_log: None,
            session,
            requests: None,
            tool_owners: HashMap::new(),
            effect_trackers: HashMap::new(),
            write_receipts: super::tools::write_contract::WriteReceipts::default(),
            mcp_recovery_command_registered: false,
            registered_tools: IndexMap::new(),
            resource_tools_exposure: None,
            tokens_at_sign_in: Vec::new(),
        }
    }

    /// 安装时的状态：把 `credentials`/`logPath` 两个注入点带进状态。
    ///
    /// TS 在 `createMcpExtension` 里直接捕获 `options.credentials`/`options.logPath`
    /// （`getCredentials`/`getServerLog` 惰性使用），其余字段与会话状态同 [`State::new`]。
    fn from_options(options: &McpExtensionOptions) -> Self {
        State {
            credentials: options.credentials.clone(),
            policy_provider: options.policy_provider.clone(),
            log_path: options.log_path.clone(),
            ..State::new()
        }
    }
}

/// 共享状态的类型别名。
type SharedState = Arc<Mutex<State>>;

fn current_policy(state: &SharedState) -> PolicySnapshot {
    let (provider, snapshot) = {
        let guard = lock(state);
        (guard.policy_provider.clone(), guard.policy.clone())
    };
    match provider {
        Some(provider) => Ok(Some(provider())),
        None => snapshot,
    }
}

/// `Shared` 的非 `Send` future 别名（本地任务用）。
type SharedLocal<T> = Shared<LocalBoxFuture<'static, T>>;

/// 监听器（`subscribe` 的回调）。
type Listener = Rc<dyn Fn()>;

/// 连接回调转发给本地线程的事件。
enum ConnectionEvent {
    /// `onTools`: 工具列表已更新。
    Tools {
        connection: Box<McpServerConnection>,
        attempt: u64,
        server: String,
    },
    /// `onChange`: 状态变化（状态已由回调线程同步写入；这里只通知监听器重绘）。
    Change,
}

/// 只能在扩展线程（`LocalSet`）上使用的状态。
///
/// `kiana` 是 `!Send`；监听器、pending 与后台动作都是 Promise 的本地等价物。
struct LocalOnly {
    panel: RefCell<Option<panel::Binding>>,
    announced_instructions: RefCell<HashMap<String, String>>,
    /// 上次 prompt 告知模型的服务器连接与工具状态，用于生成后续变化通知。
    announced_servers: RefCell<Option<HashMap<String, prompt_updates::ServerStatusSnapshot>>>,
    /// 线程本地表里的标识（[`show_mcp_manager`] 的 `Send` 闭包用它取回本值）。
    token: u64,
    /// 扩展 API；`!Send`，因此只能在本线程使用。
    kiana: std::sync::Weak<dyn ExtensionApi>,
    lifetime: CancellationToken,
    /// 连接回调（可能在其它线程或任务上，不保证是扩展的 `LocalSet` 线程）向本地桥任务
    /// 发送的事件队列；有界，满时 `Change` 合并丢弃、`Tools` 落到 `queued_tools`。
    sender: mpsc::Sender<ConnectionEvent>,
    /// 通道满时按服务器保存的最新 `Tools` 事件，由桥任务在下一轮先取走。
    queued_tools: Arc<Mutex<HashMap<String, ConnectionEvent>>>,
    /// 通道满时唤醒桥任务去取 `queued_tools`。
    wake: Arc<tokio::sync::Notify>,
    /// `subscribe` 的监听器；`emit_change` 按插入顺序调用它们（管理器菜单据此重建）。
    listeners: RefCell<Vec<Listener>>,
    /// `session_start` 的启动 future；非 TUI 的 `/mcp` 状态展示与带子命令的 `/mcp` 分派
    /// 会先 `await` 它（TUI 管理器路径不等）。
    pending: RefCell<Option<SharedLocal<()>>>,
    /// `track` 登记的后台动作；`session_shutdown` 会等它们全部完成再清空。
    background_actions: RefCell<Vec<SharedLocal<()>>>,
}

/// 向本地桥任务投递连接事件：`Change` 满时直接丢弃（只触发重绘，可合并）；
/// `Tools` 满时按服务器合并到 `queued_tools` 并唤醒桥任务，避免丢工具列表更新。
fn send_connection_event(
    sender: &mpsc::Sender<ConnectionEvent>,
    queued_tools: &Arc<Mutex<HashMap<String, ConnectionEvent>>>,
    wake: &Arc<tokio::sync::Notify>,
    event: ConnectionEvent,
) {
    match sender.try_send(event) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(ConnectionEvent::Change)) => {}
        Err(mpsc::error::TrySendError::Full(event @ ConnectionEvent::Tools { .. })) => {
            if let ConnectionEvent::Tools { server, .. } = &event {
                queued_tools
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(server.clone(), event);
            }
            wake.notify_one();
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {}
    }
}

impl LocalOnly {
    fn api(&self) -> Arc<dyn ExtensionApi> {
        self.kiana
            .upgrade()
            .expect("MCP extension runtime is active")
    }

    fn live_api(&self) -> Option<Arc<dyn ExtensionApi>> {
        if self.lifetime.is_cancelled() {
            return None;
        }
        self.kiana.upgrade()
    }
}

impl Drop for LocalOnly {
    fn drop(&mut self) {
        let _ = LOCAL_REGISTRY.try_with(|registry| {
            registry
                .borrow_mut()
                .retain(|(token, _)| *token != self.token);
        });
    }
}

thread_local! {
    /// 扩展实例的本地状态（弱引用）：`LocalSet` 上运行的桥任务与 UI 任务用它找回 `Rc`。
    static LOCAL_REGISTRY: RefCell<Vec<(u64, Weak<LocalOnly>)>> = const { RefCell::new(Vec::new()) };
}

/// 在本地表里登记一个扩展实例。
fn register_local(state: &Rc<LocalOnly>) {
    LOCAL_REGISTRY.with(|registry| {
        registry
            .borrow_mut()
            .push((state.token, Rc::downgrade(state)));
    });
}

/// 按 token 取回本地状态；不在注册线程上或实例已销毁时返回 `None`。
fn lookup_local(token: u64) -> Option<Rc<LocalOnly>> {
    LOCAL_REGISTRY.with(|registry| {
        registry
            .borrow()
            .iter()
            .rev()
            .find(|(registered, _)| *registered == token)
            .and_then(|(_, weak)| weak.upgrade())
    })
}

/// 锁共享状态（忽略 poisoned：内部使用不会 panic）。
fn lock(state: &SharedState) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 一个 prompt 命令的参数解析错误（文案直接展示给用户）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptArgumentError {
    /// 人类可读原因。
    pub message: String,
}

#[cfg(test)]
#[path = "../../../../tests/mcp_extension_support/mod.rs"]
mod test_support;

#[cfg(test)]
mod tests;
