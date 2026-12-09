use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::api_events::{API_ENTRIES, HANDLER_REMOVERS, JS_SUBSCRIPTIONS};
use super::js_callbacks::JsCallback;
use super::js_values::string_map_key;
use super::live_extensions::LIVE_EXTENSION_SYNC;
use super::loader_messages::{failed_api_message, lock};
use super::runtime_state::{RuntimeShared, runtime_refresh_tools};
use indexmap::IndexMap;
use kiana_ai::types::JsonValue;
use kiana_core::event_bus::{EventBus, Unsubscribe};
use kiana_ext_api::events::ExtensionHandler;
use kiana_ext_api::tool_types::ToolDefinition;
#[cfg(feature = "tui")]
use kiana_ext_api::tool_types::ToolRendererResolver;
use kiana_ext_api::types::{
    CommandHandler, Extension, ExtensionFlag, ExtensionRuntime, ExtensionShortcut, FlagType,
    FlagValue, MarkdownTransformer, RegisteredCommand, RegisteredTool, ShortcutHandler,
};
#[cfg(feature = "tui")]
use kiana_ext_api::types::{EntryRenderer, MessageRenderer};

// ===========================================================================
// 每个扩展的 API 事务（`createExtensionAPI`）
// ===========================================================================

/// 扩展 API 的三态（TS `state: "loading" | "active" | "failed"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Loading,
    Active,
    Failed,
}

struct ApiState {
    state: LoadState,
    pending_flag_values: IndexMap<String, FlagValue>,
    pending_runtime_changes: Vec<Box<dyn FnOnce()>>,
    loading_unsubscribers: Vec<Unsubscribe>,
}

/// 一个扩展的 API 事务：`Extension`（可变）、共享 runtime、事件总线、状态机。
///
/// 同时服务 Rust 定义的扩展（[`LoaderExtensionApi`](super::rust_api::LoaderExtensionApi)）与 JS 定义的扩展
/// （[`install`](super::install) 求值的 `js/api.js` 的 `kiana` 对象，宿主原语由
/// [`build_host_object`](super::host_object::build_host_object) 提供）。
/// 见模块文档。
pub(crate) struct ApiEntry {
    pub(super) extension: Rc<RefCell<Extension>>,
    pub(super) runtime: Arc<ExtensionRuntime>,
    /// 扩展实例 id（`API_ENTRIES` 的键；`Drop` 时清理）。
    pub(super) entry_id: u64,
    pub(super) shared: Arc<RuntimeShared>,
    pub(super) event_bus: Arc<dyn EventBus>,
    pub(super) cwd: String,
    state: RefCell<ApiState>,
    js_policy: OnceCell<super::ApiCapabilityPolicy>,
    /// JS `host.on` 注册的 handler：id → (事件名, 适配器)。
    js_handlers: RefCell<HashMap<u64, (String, ExtensionHandler)>>,
    /// `host.on` 的 handler id → JS 回调 id（退订时释放引擎持久槽）。
    js_callbacks: RefCell<HashMap<u64, JsCallback>>,
    /// flag 的 **JS Map 键**（区分 `5` 与 `"5"`）→ `extension.flags` 的存储键。
    ///
    /// TS 的 `Map` 按键的 SameValueZero 比较：`registerFlag(5, …)` 之后 `getFlag(5)`
    /// 命中、`getFlag("5")` 不命中。Rust 的 `IndexMap<String, _>` 无法表达，因此在
    /// `ApiEntry` 里保留一张规范化键表（见 [`js_map_key`](super::js_values::js_map_key)）。
    flag_keys: RefCell<HashMap<String, String>>,
}

impl ApiEntry {
    pub(super) fn new(
        extension: Extension,
        runtime: Arc<ExtensionRuntime>,
        entry_id: u64,
        shared: Arc<RuntimeShared>,
        event_bus: Arc<dyn EventBus>,
        cwd: String,
    ) -> Rc<Self> {
        let entry = Rc::new(Self {
            extension: Rc::new(RefCell::new(extension)),
            runtime,
            entry_id,
            shared,
            event_bus,
            cwd,
            state: RefCell::new(ApiState {
                state: LoadState::Loading,
                pending_flag_values: IndexMap::new(),
                pending_runtime_changes: Vec::new(),
                loading_unsubscribers: Vec::new(),
            }),
            js_policy: OnceCell::new(),
            js_handlers: RefCell::new(HashMap::new()),
            js_callbacks: RefCell::new(HashMap::new()),
            flag_keys: RefCell::new(HashMap::new()),
        });
        API_ENTRIES.with(|entries| {
            entries.borrow_mut().insert(entry_id, Rc::downgrade(&entry));
        });
        entry
    }

    pub(super) fn set_js_capabilities(&self, policy: super::ApiCapabilityPolicy) {
        self.js_policy
            .set(policy)
            .expect("a new extension has no JS policy");
    }

    pub(super) fn js_capabilities(&self) -> Option<&super::ApiCapabilityPolicy> {
        self.js_policy
            .get()
            .filter(|policy| !policy.config().is_trusted_compatibility())
    }

    pub(super) fn check_capability(
        &self,
        capability: kiana_ext_api::ExtensionCapability<'_>,
    ) -> Result<(), String> {
        self.check_active()?;
        if let Some(policy) = self.js_capabilities() {
            policy
                .check(capability)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub(super) fn path(&self) -> String {
        self.extension.borrow().path.clone()
    }

    /// `assertActive()`：failed 状态先抛本扩展文案，再检查 runtime 的 stale 文案。
    pub(super) fn check_active(&self) -> Result<(), String> {
        if self.state.borrow().state == LoadState::Failed {
            return Err(failed_api_message(&self.path()));
        }
        self.shared.assert_active_result()
    }

    /// [`ApiEntry::check_active`] 的 panic 形态：`kiana-ext-api` 的 `ExtensionApi` 方法没有
    /// 错误通道，panic 是 Rust 侧“调用即抛异常”的等价物（JS 侧走 `throw_message`）。
    pub(super) fn ensure_active(&self) {
        if let Err(message) = self.check_active() {
            panic!("{message}");
        }
    }

    /// `applyRuntimeChange(change)`：loading 期排队，其它状态立即执行。
    pub(super) fn apply_runtime_change(&self, change: impl FnOnce() + 'static) {
        {
            let mut state = self.state.borrow_mut();
            if state.state == LoadState::Loading {
                state.pending_runtime_changes.push(Box::new(change));
                return;
            }
        }
        change();
    }

    /// 记下加载期无法完成的 provider 配置校验（延迟到 `bindCore` 上报）。
    ///
    /// 加载期返回 `Ok`（TS 只是把原始配置排队，等 bindCore 抛错）；已绑定后 TS 的
    /// `runtime.registerProvider` 会立即抛错，因此这里返回 `Err` 让调用方转成 JS 异常。
    pub(super) fn defer_provider_config_error(
        &self,
        name: &str,
        message: String,
    ) -> Result<(), String> {
        if self.state.borrow().state == LoadState::Loading {
            self.shared
                .defer_provider_config_error(name, &self.path(), message);
            Ok(())
        } else {
            Err(message)
        }
    }

    /// `commit()`：应用 pending flag 默认值与 pending 变更，然后置 active。
    ///
    /// 非 `Loading` 状态调用是无操作，因此重复 `commit` 幂等。`assertActive` 先于任何应用：
    /// runtime 已陈旧时返回 `Err` 且 pending 原样保留（调用方随后应 `discard`）。
    pub(super) fn commit(&self) -> Result<(), String> {
        if self.state.borrow().state != LoadState::Loading {
            return Ok(());
        }
        self.shared.assert_active_result()?;
        let (flags, changes) = {
            let mut state = self.state.borrow_mut();
            (
                std::mem::take(&mut state.pending_flag_values),
                std::mem::take(&mut state.pending_runtime_changes),
            )
        };
        // 默认值只在 runtime 尚无同名 flag 时写入：已存在的值（更早的扩展或宿主写入）
        // 不会被后来的默认值覆盖。
        for (name, value) in flags {
            if !self.shared.has_flag(&name) {
                self.shared.set_flag(&name, value);
            }
        }
        // 按注册顺序执行：每个闭包把 loading 期累积的变更投给 runtime 闭包。若 runtime 尚未
        // `bindCore`，provider / 原生 provider / 虚拟模型的注册会落进 runtime 的 pending
        // 队列等 bindCore 冲刷；已经绑定则立即生效。
        for change in changes {
            change();
        }
        {
            let mut state = self.state.borrow_mut();
            state.state = LoadState::Active;
            state.pending_flag_values.clear();
            state.pending_runtime_changes.clear();
            state.loading_unsubscribers.clear();
        }
        Ok(())
    }

    /// `discard()`：置 failed，退订 loading 期订阅，清空 pending（只动本扩展自己的）。
    pub(super) fn discard(&self) {
        let unsubscribers = {
            let mut state = self.state.borrow_mut();
            if state.state != LoadState::Loading {
                return;
            }
            state.state = LoadState::Failed;
            let unsubscribers = std::mem::take(&mut state.loading_unsubscribers);
            state.pending_flag_values.clear();
            state.pending_runtime_changes.clear();
            unsubscribers
        };
        for unsubscribe in unsubscribers {
            unsubscribe();
        }
    }

    // ---- on / off ---------------------------------------------------------

    fn add_handler(&self, event: &str, handler: ExtensionHandler) -> u64 {
        let id = next_handler_id();
        let mut extension = self.extension.borrow_mut();
        extension
            .handlers
            .entry(event.to_string())
            .or_default()
            .push(handler);
        id
    }

    fn remove_handler(&self, event: &str, handler: &ExtensionHandler) {
        let mut extension = self.extension.borrow_mut();
        let Some(handlers) = extension.handlers.get_mut(event) else {
            return;
        };
        if let Some(index) = handlers
            .iter()
            .position(|candidate| handlers_equal(candidate, handler))
        {
            handlers.remove(index);
        }
        if handlers.is_empty() {
            extension.handlers.shift_remove(event);
        }
    }

    /// JS `host.on`：登记适配器并返回 id（`host.off(id)` 精确移除这一条）。
    pub(super) fn add_js_handler(
        &self,
        event: &str,
        handler: ExtensionHandler,
        callback: Option<JsCallback>,
    ) -> u64 {
        let id = next_handler_id();
        self.add_handler(event, handler.clone());
        self.js_handlers
            .borrow_mut()
            .insert(id, (event.to_string(), handler));
        if let Some(callback) = callback {
            self.js_callbacks.borrow_mut().insert(id, callback);
        }
        self.notify_live_extension();
        id
    }

    pub(super) fn remove_js_handler(&self, id: u64) {
        if let Some(callback) = self.js_callbacks.borrow_mut().remove(&id) {
            callback.unsubscribe();
        }
        let removed = self.js_handlers.borrow_mut().remove(&id);
        if let Some((event, handler)) = removed {
            self.remove_handler(&event, &handler);
            self.notify_live_extension();
        }
    }

    /// 把 handler 表变化推给 runner 的扩展表（TS 里两者是同一个 `Map`）。
    fn notify_live_extension(&self) {
        let has_hook = LIVE_EXTENSION_SYNC.with(|slot| slot.borrow().is_some());
        if !has_hook {
            return;
        }
        let snapshot = self.extension.borrow().clone();
        LIVE_EXTENSION_SYNC.with(|slot| {
            if let Some(hook) = slot.borrow().as_ref() {
                hook(self.entry_id, &snapshot);
            }
        });
    }

    /// JS `events.on`：`eventBus.on` + `runtime.trackEventBusSubscription`，返回 id。
    pub(super) fn register_event_subscription(
        &self,
        channel: &str,
        handler: EventHandlerFn,
        callback: Option<JsCallback>,
    ) -> Result<u64, String> {
        self.check_active()?;
        let unsubscribe = self.event_bus.on(channel, handler);
        let tracked = (self.runtime.track_event_bus_subscription)(unsubscribe);
        let id = next_handler_id();
        JS_SUBSCRIPTIONS.with(|subscriptions| {
            subscriptions.borrow_mut().insert(id, (tracked, callback));
        });
        // loading 期建立的订阅必须能随 `discard()` 撤销：把「从订阅表移除 + 退订 + 释放
        // 回调」压进 loading_unsubscribers；`commit()` 只清空该表（订阅转正后不再回滚）。
        if self.state.borrow().state == LoadState::Loading {
            self.state
                .borrow_mut()
                .loading_unsubscribers
                .push(Box::new(move || {
                    JS_SUBSCRIPTIONS.with(|subscriptions| {
                        if let Some((unsubscribe, callback)) =
                            subscriptions.borrow_mut().remove(&id)
                        {
                            unsubscribe();
                            if let Some(callback) = callback {
                                callback.release();
                            }
                        }
                    });
                }));
        }
        Ok(id)
    }

    // ---- 注册型 API -------------------------------------------------------

    pub(super) fn register_tool_checked(&self, tool: ToolDefinition) -> Result<(), String> {
        self.check_active()?;
        if !tool.parameters.is_object() {
            return Err(format!(
                "Tool \"{}\" registered by extension \"{}\" must define an object parameter schema.",
                tool.name,
                self.path()
            ));
        }
        let source_info = self.extension.borrow().source_info.clone();
        self.extension.borrow_mut().tools.insert(
            tool.name.clone(),
            RegisteredTool {
                definition: tool,
                source_info,
            },
        );
        runtime_refresh_tools(&self.shared);
        Ok(())
    }

    pub(super) fn register_command_checked(
        &self,
        name: &str,
        description: Option<String>,
        #[cfg(feature = "tui")] get_argument_completions: Option<
            kiana_ext_api::types::ArgumentCompletionsFn,
        >,
        handler: CommandHandler,
    ) -> Result<(), String> {
        self.check_active()?;
        if name.is_empty() {
            return Err(format!(
                "Command registered by extension \"{}\" must have a non-empty string name. Use kiana.registerCommand(\"name\", {{ description, handler }}).",
                self.path()
            ));
        }
        let command = RegisteredCommand {
            name: name.to_string(),
            source_info: self.extension.borrow().source_info.clone(),
            description,
            #[cfg(feature = "tui")]
            get_argument_completions,
            handler,
        };
        self.extension
            .borrow_mut()
            .commands
            .insert(name.to_string(), command);
        Ok(())
    }

    pub(super) fn register_shortcut_checked(
        &self,
        shortcut: &str,
        description: Option<String>,
        handler: ShortcutHandler,
    ) -> Result<(), String> {
        self.check_active()?;
        let path = self.path();
        self.extension.borrow_mut().shortcuts.insert(
            shortcut.to_string(),
            ExtensionShortcut {
                shortcut: shortcut.to_string(),
                description,
                handler,
                extension_path: path,
            },
        );
        Ok(())
    }

    pub(super) fn register_flag_checked(
        &self,
        name: &str,
        description: Option<String>,
        flag_type: FlagType,
        default: Option<FlagValue>,
    ) -> Result<(), String> {
        self.register_flag_keyed(name, &string_map_key(name), description, flag_type, default)
    }

    /// `registerFlag` 的实际实现。`js_key` 是 JS `Map` 的键（[`js_map_key`](super::js_values::js_map_key) 的规范化形式），
    /// `name` 是存储键（`String(name)`，即 `ExtensionFlag.name`）。
    pub(super) fn register_flag_keyed(
        &self,
        name: &str,
        js_key: &str,
        description: Option<String>,
        flag_type: FlagType,
        default: Option<FlagValue>,
    ) -> Result<(), String> {
        self.check_active()?;
        let path = self.path();
        self.flag_keys
            .borrow_mut()
            .insert(js_key.to_string(), name.to_string());
        self.extension.borrow_mut().flags.insert(
            name.to_string(),
            ExtensionFlag {
                name: name.to_string(),
                description,
                r#type: flag_type,
                default: default.clone(),
                extension_path: path,
            },
        );
        if let Some(value) = default
            && !self.shared.has_flag(name)
        {
            let mut state = self.state.borrow_mut();
            if state.state == LoadState::Loading {
                state
                    .pending_flag_values
                    .entry(name.to_string())
                    .or_insert(value);
            } else {
                drop(state);
                self.shared.set_flag(name, value);
            }
        }
        Ok(())
    }

    pub(super) fn get_flag_checked(&self, name: &str) -> Result<Option<FlagValue>, String> {
        self.get_flag_keyed(&string_map_key(name))
    }

    /// `getFlag`：按 JS `Map` 键查找。未注册 → `undefined`；否则优先 `runtime.flagValues`，
    /// 再退回加载期暂存的默认值（TS 的 `pendingFlagValues`）。
    pub(super) fn get_flag_keyed(&self, js_key: &str) -> Result<Option<FlagValue>, String> {
        self.check_active()?;
        let Some(name) = self.flag_keys.borrow().get(js_key).cloned() else {
            return Ok(None);
        };
        if !self.extension.borrow().flags.contains_key(&name) {
            return Ok(None);
        }
        if let Some(value) = lock(&self.shared.flag_values).get(&name) {
            return Ok(Some(value.clone()));
        }
        Ok(self.state.borrow().pending_flag_values.get(&name).cloned())
    }

    #[cfg(feature = "tui")]
    pub(super) fn register_message_renderer_checked(
        &self,
        custom_type: &str,
        renderer: MessageRenderer,
    ) -> Result<(), String> {
        self.check_active()?;
        self.extension
            .borrow_mut()
            .message_renderers
            .insert(custom_type.to_string(), renderer);
        Ok(())
    }

    pub(super) fn register_markdown_transformer_checked(
        &self,
        transformer: MarkdownTransformer,
    ) -> Result<(), String> {
        self.check_active()?;
        self.extension.borrow_mut().markdown_transformer = Some(transformer);
        Ok(())
    }

    #[cfg(feature = "tui")]
    pub(super) fn register_entry_renderer_checked(
        &self,
        custom_type: &str,
        renderer: EntryRenderer,
    ) -> Result<(), String> {
        self.check_active()?;
        let mut extension = self.extension.borrow_mut();
        extension
            .entry_renderers
            .get_or_insert_with(IndexMap::new)
            .insert(custom_type.to_string(), renderer);
        Ok(())
    }

    #[cfg(feature = "tui")]
    pub(super) fn register_tool_renderer_checked(
        &self,
        resolver: ToolRendererResolver,
    ) -> Result<(), String> {
        self.check_active()?;
        let mut extension = self.extension.borrow_mut();
        extension
            .tool_renderers
            .get_or_insert_with(Vec::new)
            .push(resolver);
        Ok(())
    }

    // ---- 事件总线 ---------------------------------------------------------

    pub(super) fn events_emit_checked(&self, channel: &str, data: JsonValue) -> Result<(), String> {
        self.check_active()?;
        self.event_bus.emit(channel, data);
        Ok(())
    }
}

impl Drop for ApiEntry {
    fn drop(&mut self) {
        // `Drop` 可能在 rquickjs 的 extern "C" finalizer 里运行（引擎本身在 TLS 析构阶段被
        // 释放时，JS 堆里的 `kiana` 对象仍引用宿主函数）。此时线程本地存储可能已经销毁，
        // `LocalKey::with` 会 panic；panic 穿过 C 边界会 abort 进程（TS 没有等价析构步骤，
        // 必须干净退出）。用 `try_with` 并忽略 `AccessError`：表项是 `Weak`/只读清理，
        // 跳过不影响正确性。
        let _ = API_ENTRIES.try_with(|entries| {
            if let Ok(mut entries) = entries.try_borrow_mut() {
                entries.remove(&self.entry_id);
            }
        });
        let handler_ids: Vec<u64> = self.js_handlers.borrow().keys().copied().collect();
        if !handler_ids.is_empty() {
            let _ = HANDLER_REMOVERS.try_with(|removers| {
                if let Ok(mut removers) = removers.try_borrow_mut() {
                    for id in handler_ids {
                        removers.remove(&id);
                    }
                }
            });
        }
    }
}

/// 事件处理函数（`kiana_core::event_bus::EventHandler` 的别名，便于在本模块写类型）。
pub(crate) type EventHandlerFn = Arc<dyn Fn(JsonValue) + Send + Sync>;

/// JS 注册的 handler 计数（`on()` 返回的 id 只用于 `host.off`）。
fn next_handler_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn handlers_equal(left: &ExtensionHandler, right: &ExtensionHandler) -> bool {
    match (left, right) {
        (ExtensionHandler::Standard(left), ExtensionHandler::Standard(right)) => {
            Arc::ptr_eq(left, right)
        }
        (ExtensionHandler::ProjectTrust(left), ExtensionHandler::ProjectTrust(right)) => {
            Arc::ptr_eq(left, right)
        }
        _ => false,
    }
}
