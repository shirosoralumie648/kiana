use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use indexmap::IndexMap;
use kiana_core::event_bus::Unsubscribe;
use kiana_core::mcp_servers::McpServerRegistry;
use kiana_ext_api::types::{
    ExtensionContextApi, ExtensionRuntime, FlagValue, PendingNativeProviderRegistration,
    PendingProviderRegistration, PendingVirtualModelRegistration, ProviderConfig,
    RefreshToolsHandler,
};
use kiana_session_core::virtual_models::VirtualModelDefinition;
use tokio_util::sync::CancellationToken;

use super::loader_messages::{DEFAULT_STALE_MESSAGE, NOT_INITIALIZED_MESSAGE, lock};

// ===========================================================================
// 共享 runtime 状态
// ===========================================================================

/// `runtime.createContext` 的工厂（`Send + Sync`：`ExtensionRuntime` 结构体在 `Arc` 里共享）。
pub type RuntimeCreateContextFn = Arc<dyn Fn() -> Arc<dyn ExtensionContextApi> + Send + Sync>;

/// Host-owned lookup for a registered tool's current output contract.
pub type ToolOutputSchemaLookup =
    Arc<dyn Fn(String) -> Option<kiana_ai::types::JsonValue> + Send + Sync>;

/// 全部可变的 runtime 状态（TS 的 `ExtensionRuntime` 对象本体）。
///
/// 字段与 `kiana-ext-api` 的 [`ExtensionRuntime`] 一一对应；差异在于这里是可共享可变的
/// （闭包捕获 `Arc<RuntimeShared>`），而 [`ExtensionRuntime`] 是快照。见模块文档。
///
/// 各字段各自加锁，锁内只做内存操作；`invalidate` 先把退订表取空，再在锁外逐个调用
/// 退订闭包（锁不跨回调）。
pub struct RuntimeShared {
    pub(super) flag_values: Mutex<IndexMap<String, FlagValue>>,
    pub(super) pending_provider_registrations: Mutex<Vec<PendingProviderRegistration>>,
    pub(super) pending_native_provider_registrations: Mutex<Vec<PendingNativeProviderRegistration>>,
    pub(super) pending_virtual_model_registrations: Mutex<Vec<PendingVirtualModelRegistration>>,
    stale: Mutex<Option<String>>,
    pub(super) lifetime: CancellationToken,
    /// 事件总线订阅（`trackEventBusSubscription` 的集合；id → 退订）。
    event_bus_unsubscribers: Mutex<HashMap<u64, Unsubscribe>>,
    next_subscription_id: AtomicU64,
    /// 绑定后的动作（`bindCore` 之前为 `None`）。
    pub(super) actions: Mutex<Option<kiana_ext_api::types::ExtensionActions>>,
    output_schema_lookup: Mutex<Option<ToolOutputSchemaLookup>>,
    refresh_tools: Mutex<Option<RefreshToolsHandler>>,
    create_context: Mutex<Option<RuntimeCreateContextFn>>,
    /// MCP server 注册表（`Clone` 是共享别名；TS 的 `runtime.mcpServers` 是同一个对象）。
    pub(super) mcp_servers: McpServerRegistry,
    /// 加载期无法在 JS 侧完成的 provider 配置校验错误（延迟到 `bindCore` 上报）。
    ///
    /// TS 在加载期只把**原始**配置对象排队，校验发生在 `runner.bindCore` 的冲刷循环里
    /// （`runner.ts:463-476`）：抛错只产生一条 `register_provider` 扩展错误，扩展本身保持
    /// 已加载。Rust 的 `ProviderConfig` 是类型化的，`models` 必须在排队前解析，因此解析
    /// 失败时跳过该注册并在这里记下错误，供 `bindCore` 用
    /// [`take_runtime_provider_config_errors`] 取出上报。
    provider_config_errors: Mutex<Vec<PendingProviderConfigError>>,
    /// `bindCore` 之后替换 provider / 虚拟模型注册动作的函数组。
    ///
    /// TS 在 `bindCore` 的冲刷结束后**替换** `runtime.registerProvider` 等五个方法
    /// （`runner.ts:525-550`）；Rust 的 `ExtensionRuntime` 快照字段不可原地改写，因此把替换后的
    /// 动作放进共享状态，五个闭包每次调用时优先走这里。没有这组动作时（加载期）仍排队。
    pub(super) provider_actions: Mutex<Option<ProviderRuntimeActions>>,
}

/// 加载期延迟的 provider 配置校验错误（TS 在 `bindCore` 冲刷时抛出的错误）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingProviderConfigError {
    /// `registerProvider` 的名字。
    pub name: String,
    /// 注册它的扩展路径。
    pub extension_path: String,
    /// 错误文本（`Failed to load extension` 之外的原始消息，由 `bindCore` 包成
    /// `Extension "<path>" error: <message>`）。
    pub message: String,
}

/// `bindCore` 之后立即生效的 provider / 虚拟模型动作（TS `runner.bindCore` 的方法替换）。
#[derive(Clone, Default)]
#[allow(clippy::type_complexity)]
pub struct ProviderRuntimeActions {
    /// `registerProvider(name, config)`。
    pub register_provider: Option<Arc<dyn Fn(String, ProviderConfig) + Send + Sync>>,
    /// `registerNativeProvider(provider)`。
    pub register_native_provider:
        Option<Arc<dyn Fn(Arc<dyn kiana_ai::models::Provider>) + Send + Sync>>,
    /// `unregisterProvider(name)`。
    pub unregister_provider: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// `registerVirtualModel(definition)`。
    pub register_virtual_model: Option<Arc<dyn Fn(VirtualModelDefinition) + Send + Sync>>,
    /// `unregisterVirtualModel(provider, id)`。
    pub unregister_virtual_model: Option<Arc<dyn Fn(String, String) + Send + Sync>>,
}

impl std::fmt::Debug for ProviderRuntimeActions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderRuntimeActions")
            .field("register_provider", &self.register_provider.is_some())
            .field(
                "register_native_provider",
                &self.register_native_provider.is_some(),
            )
            .field("unregister_provider", &self.unregister_provider.is_some())
            .field(
                "register_virtual_model",
                &self.register_virtual_model.is_some(),
            )
            .field(
                "unregister_virtual_model",
                &self.unregister_virtual_model.is_some(),
            )
            .finish()
    }
}

impl std::fmt::Debug for RuntimeShared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeShared")
            .field("flag_values", &*lock(&self.flag_values))
            .field("stale", &*lock(&self.stale))
            .finish_non_exhaustive()
    }
}

impl Default for RuntimeShared {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeShared {
    pub(super) fn new() -> Self {
        Self {
            flag_values: Mutex::new(IndexMap::new()),
            pending_provider_registrations: Mutex::new(Vec::new()),
            pending_native_provider_registrations: Mutex::new(Vec::new()),
            pending_virtual_model_registrations: Mutex::new(Vec::new()),
            stale: Mutex::new(None),
            lifetime: CancellationToken::new(),
            event_bus_unsubscribers: Mutex::new(HashMap::new()),
            next_subscription_id: AtomicU64::new(0),
            actions: Mutex::new(None),
            output_schema_lookup: Mutex::new(None),
            refresh_tools: Mutex::new(None),
            create_context: Mutex::new(None),
            mcp_servers: McpServerRegistry::new(),
            provider_config_errors: Mutex::new(Vec::new()),
            provider_actions: Mutex::new(None),
        }
    }

    pub(super) fn flag_values(&self) -> IndexMap<String, FlagValue> {
        lock(&self.flag_values).clone()
    }

    pub(super) fn has_flag(&self, name: &str) -> bool {
        lock(&self.flag_values).contains_key(name)
    }

    pub(super) fn set_flag(&self, name: &str, value: FlagValue) {
        lock(&self.flag_values).insert(name.to_string(), value);
    }

    /// 记下一条延迟的 provider 配置错误（见 [`PendingProviderConfigError`]）。
    pub(super) fn defer_provider_config_error(
        &self,
        name: &str,
        extension_path: &str,
        message: String,
    ) {
        lock(&self.provider_config_errors).push(PendingProviderConfigError {
            name: name.to_string(),
            extension_path: extension_path.to_string(),
            message,
        });
    }

    fn provider_config_errors(&self) -> Vec<PendingProviderConfigError> {
        lock(&self.provider_config_errors).clone()
    }

    fn take_provider_config_errors(&self) -> Vec<PendingProviderConfigError> {
        std::mem::take(&mut *lock(&self.provider_config_errors))
    }

    pub(super) fn pending_provider_registrations(&self) -> Vec<PendingProviderRegistration> {
        lock(&self.pending_provider_registrations).clone()
    }

    pub(super) fn pending_native_provider_registrations(
        &self,
    ) -> Vec<PendingNativeProviderRegistration> {
        lock(&self.pending_native_provider_registrations).clone()
    }

    pub(super) fn pending_virtual_model_registrations(
        &self,
    ) -> Vec<PendingVirtualModelRegistration> {
        lock(&self.pending_virtual_model_registrations).clone()
    }

    fn take_pending_provider_registrations(&self) -> Vec<PendingProviderRegistration> {
        std::mem::take(&mut *lock(&self.pending_provider_registrations))
    }

    fn take_pending_native_provider_registrations(&self) -> Vec<PendingNativeProviderRegistration> {
        std::mem::take(&mut *lock(&self.pending_native_provider_registrations))
    }

    fn take_pending_virtual_model_registrations(&self) -> Vec<PendingVirtualModelRegistration> {
        std::mem::take(&mut *lock(&self.pending_virtual_model_registrations))
    }

    /// `assertActive()`：陈旧实例抛第一份 stale 文案。
    ///
    /// TS `if (state.staleMessage) throw`：空串是 falsy，**不**视为陈旧（与 runner 的
    /// `RunnerCore::assert_active` 同一规则）。
    pub(super) fn assert_active(&self) {
        if let Some(message) = lock(&self.stale).as_deref()
            && !message.is_empty()
        {
            panic!("{message}");
        }
    }

    pub(super) fn assert_active_result(&self) -> Result<(), String> {
        match lock(&self.stale).as_deref() {
            Some(message) if !message.is_empty() => Err(message.to_string()),
            _ => Ok(()),
        }
    }

    /// `invalidate(message?)`：首次生效；退订全部已跟踪的事件总线订阅。
    ///
    /// TS `if (state.staleMessage) return;` 同样按 truthiness 判断：已经存了空串时再来一次
    /// `invalidate()` 会继续执行（清理已空的订阅集合是 no-op）。
    pub(super) fn invalidate(&self, message: Option<String>) {
        let is_stale = {
            let mut stale = lock(&self.stale);
            if stale.as_deref().is_some_and(|current| !current.is_empty()) {
                return;
            }
            let message = message.unwrap_or_else(|| DEFAULT_STALE_MESSAGE.to_string());
            let is_stale = !message.is_empty();
            *stale = Some(message);
            is_stale
        };
        if is_stale {
            self.lifetime.cancel();
        }
        let unsubscribers: Vec<Unsubscribe> = {
            let mut map = lock(&self.event_bus_unsubscribers);
            map.drain().map(|(_, unsubscribe)| unsubscribe).collect()
        };
        for unsubscribe in unsubscribers {
            unsubscribe();
        }
    }

    pub(super) fn track_event_bus_subscription_with(
        shared: Arc<RuntimeShared>,
        unsubscribe: Unsubscribe,
    ) -> Unsubscribe {
        let id = shared.next_subscription_id.fetch_add(1, Ordering::Relaxed);
        lock(&shared.event_bus_unsubscribers).insert(id, unsubscribe);
        Box::new(move || {
            if let Some(unsubscribe) = lock(&shared.event_bus_unsubscribers).remove(&id) {
                unsubscribe();
            }
        })
    }
}

/// 当前的运行时动作（未绑定则抛 `NOT_INITIALIZED_MESSAGE`）。
pub(super) fn runtime_actions(
    shared: &Arc<RuntimeShared>,
) -> kiana_ext_api::types::ExtensionActions {
    match lock(&shared.actions).clone() {
        Some(actions) => actions,
        None => panic!("{NOT_INITIALIZED_MESSAGE}"),
    }
}

pub(super) fn runtime_create_context(
    shared: &Arc<RuntimeShared>,
) -> Option<Arc<dyn ExtensionContextApi>> {
    let factory = lock(&shared.create_context).clone()?;
    Some(factory())
}

pub(super) fn runtime_refresh_tools(shared: &Arc<RuntimeShared>) {
    if let Some(refresh) = lock(&shared.refresh_tools).clone() {
        refresh();
    }
}

// ===========================================================================
// `createExtensionRuntime`
// ===========================================================================

/// `Arc<ExtensionRuntime>` 指针 → 共享状态。见模块文档「为什么字段是快照」。
///
/// 进程级（不是线程本地）：TS 的 runtime 是**一个**对象，跨线程读取也必须看到同一份状态
/// （例如 session 线程读 `runtime.flagValues`、主线程上的扩展写它）。键是 `Arc` 的地址，
/// 值持 `Weak`，因此不会延长 runtime 的生命周期；`register_shared` 顺带清理已死的键。
static RUNTIME_REGISTRY: std::sync::OnceLock<Mutex<HashMap<usize, Weak<RuntimeShared>>>> =
    std::sync::OnceLock::new();

fn runtime_registry() -> &'static Mutex<HashMap<usize, Weak<RuntimeShared>>> {
    RUNTIME_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn runtime_key(runtime: &Arc<ExtensionRuntime>) -> usize {
    Arc::as_ptr(runtime) as usize
}

pub(super) fn register_shared(runtime: &Arc<ExtensionRuntime>, shared: &Arc<RuntimeShared>) {
    let mut registry = lock(runtime_registry());
    // 快照（每次批量加载新建）会随调用方释放；顺手清理已死的指针键，避免无界增长。
    registry.retain(|_, weak| weak.strong_count() > 0);
    registry.insert(runtime_key(runtime), Arc::downgrade(shared));
}

fn shared_for(runtime: &Arc<ExtensionRuntime>) -> Option<Arc<RuntimeShared>> {
    lock(runtime_registry())
        .get(&runtime_key(runtime))
        .and_then(Weak::upgrade)
}

/// 取 `runtime` 的共享状态；未注册时按快照字段重建，并**登记**这份重建的状态。
///
/// 登记是关键：`kiana-ext-api` 的 [`ExtensionRuntime`] 是公开结构体，其它单元可以直接构造；
/// 若重建后不登记，每次 `shared_of()` 都会得到一份新的 `RuntimeShared`，flag 默认值与
/// pending provider/MCP/virtual-model 变更会落进互不相干的副本（TS 只有一份可变 runtime）。
pub(super) fn shared_of(runtime: &Arc<ExtensionRuntime>) -> Arc<RuntimeShared> {
    if let Some(shared) = shared_for(runtime) {
        return shared;
    }
    let shared = Arc::new(RuntimeShared::new());
    *lock(&shared.flag_values) = runtime.flag_values.clone();
    *lock(&shared.pending_provider_registrations) = runtime.pending_provider_registrations.clone();
    *lock(&shared.pending_native_provider_registrations) =
        runtime.pending_native_provider_registrations.clone();
    *lock(&shared.pending_virtual_model_registrations) =
        runtime.pending_virtual_model_registrations.clone();
    for server in runtime.mcp_servers.list() {
        shared.mcp_servers.register(server);
    }
    // 单锁内做「再检查 + 登记」，并发首次调用不会各建一份。
    let mut registry = lock(runtime_registry());
    if let Some(existing) = registry.get(&runtime_key(runtime)).and_then(Weak::upgrade) {
        return existing;
    }
    registry.retain(|_, weak| weak.strong_count() > 0);
    registry.insert(runtime_key(runtime), Arc::downgrade(&shared));
    shared
}

// ---- 实时状态访问器（见模块文档） -----------------------------------------

/// 当前的 flag 值（实时）。
pub fn runtime_flag_values(runtime: &Arc<ExtensionRuntime>) -> IndexMap<String, FlagValue> {
    shared_of(runtime).flag_values()
}

/// 写入一个 flag 值（TS `runner.setFlagValue`）。
pub fn runtime_set_flag_value(runtime: &Arc<ExtensionRuntime>, name: &str, value: FlagValue) {
    shared_of(runtime).set_flag(name, value);
}

/// 加载期排队、尚未被 bindCore 冲刷的 provider 注册（实时）。
pub fn runtime_pending_provider_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingProviderRegistration> {
    shared_of(runtime).pending_provider_registrations()
}

/// 加载期无法解析的 provider 配置错误（实时）。`bindCore` 应逐条上报为
/// `register_provider` 扩展错误（TS `runner.ts:463-476` 的 try/catch）。
pub fn runtime_provider_config_errors(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingProviderConfigError> {
    shared_of(runtime).provider_config_errors()
}

/// [`runtime_provider_config_errors`] 的取走版本。
pub fn take_runtime_provider_config_errors(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingProviderConfigError> {
    shared_of(runtime).take_provider_config_errors()
}

/// 加载期排队的原生 provider 注册（实时）。
pub fn runtime_pending_native_provider_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingNativeProviderRegistration> {
    shared_of(runtime).pending_native_provider_registrations()
}

/// 加载期排队的虚拟模型注册（实时）。
pub fn runtime_pending_virtual_model_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingVirtualModelRegistration> {
    shared_of(runtime).pending_virtual_model_registrations()
}

/// 取走并清空 provider 注册队列（bindCore 的冲刷步骤使用）。
pub fn take_runtime_pending_provider_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingProviderRegistration> {
    shared_of(runtime).take_pending_provider_registrations()
}

/// 取走并清空原生 provider 注册队列。
pub fn take_runtime_pending_native_provider_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingNativeProviderRegistration> {
    shared_of(runtime).take_pending_native_provider_registrations()
}

/// 取走并清空虚拟模型注册队列。
pub fn take_runtime_pending_virtual_model_registrations(
    runtime: &Arc<ExtensionRuntime>,
) -> Vec<PendingVirtualModelRegistration> {
    shared_of(runtime).take_pending_virtual_model_registrations()
}

/// 当前 stale 文案（`None` 表示有效）。
pub fn runtime_stale_message(runtime: &Arc<ExtensionRuntime>) -> Option<String> {
    lock(&shared_of(runtime).stale).clone()
}

/// `runtime.invalidate(message?)` 的便捷入口（与 runtime 快照里的闭包同一语义）。
pub fn runtime_invalidate(runtime: &Arc<ExtensionRuntime>, message: Option<&str>) {
    shared_of(runtime).invalidate(message.map(str::to_string));
}

pub(crate) fn cancel_runtime_bridges(runtime: &Arc<ExtensionRuntime>) {
    if let Some(shared) = shared_for(runtime) {
        shared.lifetime.cancel();
    }
}

/// 绑定动作（TS `bindCore` 的“替换 runtime 方法”部分）。
pub fn bind_runtime_actions(
    runtime: &Arc<ExtensionRuntime>,
    actions: kiana_ext_api::types::ExtensionActions,
) {
    let shared = shared_of(runtime);
    *lock(&shared.actions) = Some(actions);
}

pub fn bind_runtime_tool_output_schema(
    runtime: &Arc<ExtensionRuntime>,
    lookup: ToolOutputSchemaLookup,
) {
    *lock(&shared_of(runtime).output_schema_lookup) = Some(lookup);
}

pub fn runtime_tool_output_schema(
    shared: &Arc<RuntimeShared>,
    name: String,
) -> Option<kiana_ai::types::JsonValue> {
    lock(&shared.output_schema_lookup)
        .as_ref()
        .and_then(|lookup| lookup(name))
}

/// 绑定 `refreshTools`（TS `bindCore` 的 `runtime.refreshTools = actions.refreshTools`）。
pub fn bind_runtime_refresh_tools(runtime: &Arc<ExtensionRuntime>, refresh: RefreshToolsHandler) {
    let shared = shared_of(runtime);
    *lock(&shared.refresh_tools) = Some(refresh);
}

/// 绑定 provider / 虚拟模型动作（TS `bindCore` 的“替换 runtime 方法”部分，`runner.ts:525-550`）。
///
/// 调用方（runner 的 `bind_core`）必须**先**用 `take_runtime_pending_*` 冲刷加载期队列，再调用
/// 本函数；此后扩展的 `registerProvider` / `unregisterProvider` / `registerVirtualModel` /
/// `unregisterVirtualModel` 立即生效（动作写入共享状态，后续派发直接读取）。
pub fn bind_runtime_provider_actions(
    runtime: &Arc<ExtensionRuntime>,
    actions: ProviderRuntimeActions,
) {
    let shared = shared_of(runtime);
    *lock(&shared.provider_actions) = Some(actions);
}

/// 绑定 `createContext`（TS `bindCore` 的 `runtime.createContext = () => this.createContext()`）。
pub fn bind_runtime_create_context(
    runtime: &Arc<ExtensionRuntime>,
    create_context: RuntimeCreateContextFn,
) {
    let shared = shared_of(runtime);
    *lock(&shared.create_context) = Some(create_context);
}
