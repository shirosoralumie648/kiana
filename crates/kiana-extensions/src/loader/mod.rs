//! `core/extensions/loader.ts`（879 行）的门面：发现、缓存、策略选择与扩展 API 事务。
//!
//! TS 源：`packages/coding-agent/src/core/extensions/loader.ts`。规范：
//! `docs/wiki/reference/spec/ca-extensions.md` §2.2、§3.4–§3.5、§4.1–§4.2、§8.4；
//! `docs/wiki/reference/spec/design-extension-runtime.md` §4.1–§4.3、§3.8、§10.1。
//!
//! # 本模块的职责
//!
//! - [`create_extension_runtime`]：动作方法全部抛错桩的共享 runtime（`refreshTools` 例外，
//!   是空函数；`setModel` 例外，返回 rejected promise 的等价物）。
//! - 每个扩展的**事务性 API**（`createExtensionAPI`）：loading / active / failed 三态，
//!   `commit()` 按注册顺序应用 pending 变更，`discard()` 只回滚**本扩展**的变更。
//! - `createExtension` / `initializeExtension` / `loadExtension` / 批量加载。
//! - 目录发现（[`discovery`]）与工厂缓存（[`factory_cache`]）。
//! - 模块导入走 [`loader_impl::ExtensionLoader`]（`rquickjs::Loader`），工厂函数调用与
//!   异步等待在本模块完成。
//!
//! # 为什么 `ExtensionRuntime` 的字段是「快照」
//!
//! TS 的 `createExtensionRuntime()` 返回一个**可变对象**：`runtime.flagValues.set(...)`、
//! `runtime.pendingProviderRegistrations = [...]`、`bindCore()` 替换动作方法。`kiana-ext-api`
//! 冻结的 [`ExtensionRuntime`](kiana_ext_api::types::ExtensionRuntime) 是普通结构体（字段是 `IndexMap` / `Vec`，动作是 `Arc<dyn Fn>`），
//! 通过 `Arc` 共享后无法原地修改。本模块把**全部可变状态**放进 [`RuntimeShared`]
//! （`Arc<Mutex<...>>`，闭包捕获它），`ExtensionRuntime` 结构体是某一时刻的**快照**：
//!
//! - [`create_extension_runtime`] 返回的空快照仍可作为句柄传给所有加载函数
//!   （闭包指向同一个 `RuntimeShared`）；
//! - [`load_extensions`] / [`load_extensions_cached`] / [`discover_and_load_extensions`]
//!   返回的 `result.runtime` 是**加载结束时的快照**，因此 `pendingProviderRegistrations`、
//!   `flagValues` 等字段与 TS 读到的值一致；
//! - 需要读**实时**状态（例如 bindCore 冲刷完 pending 之后的调用、runner 的 `setFlagValue`）
//!   用本模块的 `runtime_*` 访问器：[`runtime_flag_values`]、
//!   [`runtime_pending_provider_registrations`]、[`runtime_set_flag_value`] 等。它们通过
//!   进程级的「`Arc<ExtensionRuntime>` 指针 → `RuntimeShared`」注册表找回共享状态。
//!
//! 这是 Rust 映射的已知偏离（报告里单列）；`kiana-ext-api` 的公开字段类型未改。
//!
//! # JS 注册如何变成 Rust 回调（`Send + Sync` 约束）
//!
//! 每个 `kiana-ext-api` 回调别名都是 `Send + Sync`，而 `rquickjs::Persistent` 是 `!Send`。
//! **绝不能**把 `Persistent` 放进这些闭包。本模块的机制：
//!
//! 1. JS 函数登记到所属引擎的持久槽，得到 `u64` id；闭包只捕获 id
//!    （`Send + Sync` 天然成立）。
//! 2. 闭包被调用时（handler / tool execute / renderer），通过线程本地的
//!    `current_engine` 取得当前 `JsEngine`（线程本地登记，`Weak`），在**同一线程**上 `with_js` 恢复
//!    `Persistent` 并调用。返回 `LocalBoxFuture` 的回调在 future 轮询时（主线程 LocalSet）
//!    才解析引擎，避免在 JS 调用栈里重入 `with_js`。
//! 3. 需要 `Send` 的 future（[`kiana_ext_api::BoxFuture`]，如 `ToolDefinitionExecute`）同样在
//!    轮询时解析线程本地引擎；调用方必须在 `kiana-extensions` 的单线程 `LocalSet` 上轮询它们
//!    （`docs/wiki/reference/ARCHITECTURE.md` §4.2 已要求本 crate 如此运行）。
//!
//! 回调 `Persistent` 寄存在**引擎自己的持久槽**（`JsEngine::put_persistent`），因此随引擎
//! `Drop` 一起清理，不会活过 runtime。
//!
//! `kiana.on()` 返回的退订闭包必须是 `Send + Sync`（`kiana_core::event_bus::Unsubscribe`），但删除
//! 动作需要 `Rc<ApiEntry>`；闭包只捕获 `u64` id，真正的删除动作放在线程本地
//! `HANDLER_REMOVERS` 里（本 crate 在主线程 LocalSet 上调用退订；跨线程调用是 no-op）。
//!
//! # 跨单元桥接钩子
//!
//! 有些值必须由其它单元物化成 JS 对象（本模块只给出窄接口，安装方在装配阶段调用）：
//!
//! | 钩子 | 安装方 | 用途 |
//! |---|---|---|
//! | [`set_context_bridge`] | runner | 基础 `ctx`（事件 handler / 快捷键） |
//! | [`set_tool_context_bridge`] | runner | 工具 `execute` 的 `ctx`（含 `tools` / `executeTool`） |
//! | [`set_command_context_bridge`] | runner | 命令 handler 的 `ctx`（含 `newSession` / `reload` …） |
//! | [`set_theme_bridge`] | ui | 渲染器的 `theme`（`fg` / `bold` …） |
//! | [`set_component_bridge`] | ui | 渲染器返回值的 TUI 组件 |
//! | [`set_extension_error_reporter`] | runner | command / shortcut 错误 → 用户可见的<br>`Extension "<path>" error: <message>` |
//!
//! 未安装时对应参数按 `undefined` 传递（与 TS 里字段缺失一致）；错误上报退回 `tracing::error!`。
//!
//! # 扩展对象身份（晚注册）
//!
//! TS 的 `createExtensionAPI` 闭包里的 `extension` 就是 `initializeExtension` 返回的对象：
//! 工厂结束后再调用 `kiana.registerTool` / `kiana.on` / `kiana.registerCommand` 会直接改变 runner
//! 手里的 `Extension`。Rust 的 [`Extension`](kiana_ext_api::types::Extension) 是值类型（`kiana-ext-api` §4.9 冻结），`load_*`
//! 返回的是快照。本模块保留每个成功加载实例的实时 `ApiEntry`，并提供
//! [`live_extension`]（按路径取实时快照）、[`refresh_extension`] / [`refresh_extensions`]
//! （把调用方持有的快照同步到最新）。runner 在派发前调用 `refresh_extension` 即可看到晚
//! 注册，使晚注册在后续派发中生效。
//!
//! # 已知桥接缺口（冻结契约 / 其它单元边界）
//!
//! - **原生 provider 对象**：`kiana.registerProvider(providerObject)` 物化为 `JsNativeProvider`
//!   （id/name/baseUrl/headers/getModels/stream/streamSimple）。扩展自带的 `auth`
//!   （OAuth/API-key 交互回调）仍属 kiana-ai 绑定单元；依赖 auth 回调解析凭据的原生 provider
//!   暂按 `ProviderAuth::default()` 注册。
//! - **事件对象的就地修改**：`ExtensionHandlerFn` 冻结为 `Fn(ExtensionEvent, ctx)`（按值），
//!   适配器在调用后把同一个 JS 事件对象整体读回，经
//!   `take_handler_event_mutation` 交给 runner 的 host 桥放进结果信封；`dispatch.js`
//!   再把字段写回自己的事件对象。`headers` / `tool_call.input` /
//!   `before_agent_start.systemPromptOptions` / 边界 `entries` / `payload` / context
//!   `messages` 因此与 TS 的共享对象一致。逐 handler 重建的事件对象另带顶层属性引用快照
//!   （`take_handler_event_refs`）：只有**原地修改**的嵌套共享对象被采纳，属性重新赋值
//!   与 TS 一样被忽略；`context` 的 `messagesChanged` 也只比较原数组对象的元素引用。
//! - **宿主发起的 `events.emit`**：`kiana_core::event_bus` 的载荷是 `JsonValue`（每 handler
//!   一份克隆），只有 JS 发起的 emit 能保持引用相等。
//!
//! # 事务性状态机（`loader.ts:247–560` 逐行）
//!
//! `ApiEntry` 同时服务两条路径，避免两份语义：
//!
//! - **Rust 定义的扩展**：本模块的 `ExtensionApi` 实现（`LoaderExtensionApi`）；
//! - **JS 定义的扩展**：`js/api.js` 的 `makeApi(host, path)` 返回 `kiana` 对象；`host` 是每个
//!   扩展一个的 Rust 闭包集合（`build_host_object`），两者调用同一批 `ApiEntry` 方法。
//!   `js/api.js` 只做参数投影（两个 TS 重载 → 一个宿主调用）与 `setModel` 的
//!   rejected-promise 特例。
//!
//! | 状态 | 行为 |
//! |---|---|
//! | `loading` | 注册立即写入 `Extension`；flag 默认值进 `pendingFlagValues`；provider / MCP / virtual model 变更进 `pendingRuntimeChanges`；`events.on` 的退订进 `loadingUnsubscribers` |
//! | `active` | 变更立即应用；动作方法委托给绑定后的 runtime 动作 |
//! | `failed` | 任何 API 调用抛 `Extension "<path>" failed to load and its API is no longer active.` |
//!
//! `commit()`：先 `runtime.assertActive()`，再按顺序应用 pending flag 默认值与 pending 变更，
//! 置 `active` 并清空。`discard()`：置 `failed`、退订 loading 期建立的订阅、清空 pending
//! （只动本扩展自己的队列，因此并发成功的工厂不受影响——#8423）。
//!
//! # 调用方
//!
//! - 装配：`crate::Generation::with_config` 的第 5 步调用 [`install`]（`src/lib.rs` 的
//!   `assembly` 模块），之后才安装虚拟模块与 runner；
//! - 加载：`kiana-resources` 的 loader 调用 [`load_extensions_cached`]（显式路径）与
//!   [`load_extension_from_factory`]（`builtin:<name>` 的内联工厂），把 `extensions` /
//!   `errors` 合并进资源加载结果，并把返回的 `runtime` 继续传给内联扩展；
//! - 测试：`tests/extensions_loader.rs` / `tests/extensions_discovery.rs` 直接驱动本模块的
//!   公开入口（显式路径加载、发现顺序、逐字错误文案）。
//!
//! # 一次典型加载（执行顺序）
//!
//! 1. [`install`]：把 `loader_impl::ExtensionLoader` 挂到引擎 runtime、求值 `js/api.js`、
//!    注册四个 host kind（`loader.setModel` / `loader.exec` / `loader.projectTrustUi` /
//!    `loader.oauth`）。
//! 2. [`load_extensions`] / [`load_extensions_cached`] **串行**处理每条路径：路径解析 → 模块导入
//!    → 取默认导出工厂（[`discover_and_load_extensions`] 只是先发现路径，再调用
//!    [`load_extensions`]）。
//! 3. 工厂执行：`js/api.js` 的 `makeApi(host, path)` 建出 `kiana` 对象；JS 扩展走
//!    `initialize_js_extension`，Rust 扩展走 `initialize_rust_extension`。
//! 4. 成功则 `commit()` 并登记进 live 表（[`live_extension`]）；失败则 `discard()`，错误文本
//!    收进 `LoadError`。单条路径失败不影响其余路径。
//! 5. 返回值里的 `runtime` 是加载结束时的快照；`warnings` 在本函数返回时恒为 `Some(vec![])`
//!    （调用方会把自己的警告合并进去）。
//!
//! # 阅读顺序
//!
//! 1. [`create_extension_runtime`] / [`RuntimeShared`]：可变 runtime 状态与实时访问器；
//! 2. `ApiEntry`：单扩展事务与 loading / active / failed 三态；
//! 3. [`install`] 与 [`load_extensions`] 系列：装配与批量入口；
//! 4. `JsCallback`：`Send + Sync` 的回调句柄（id → 引擎持久槽）；
//! 5. `build_host_object` 与各 `js_*` 适配器：JS 侧注册如何落成 `kiana-ext-api` 类型。

pub mod cjs;
pub mod discovery;
pub mod factory_cache;
pub mod js_host;
pub mod loader_impl;
pub mod resolver;
pub mod transpile;
/// 可选 `WebAssembly` 宿主绑定（`feature = "webassembly"`，wasmtime）。
#[cfg(feature = "webassembly")]
pub mod wasm;

mod api_capabilities;
mod api_entry;
mod api_events;
mod api_registrations;
mod bridges;
mod command_handlers;
mod event_capture;
mod handler_state;
mod host_actions;
mod host_events;
mod host_exec;
mod host_object;
mod host_providers;
mod host_registration;
mod installation;
mod js_callbacks;
mod js_promises;
#[cfg(feature = "tui")]
mod js_renderers;
mod js_tools;
mod js_values;
mod live_extensions;
mod load_batch;
mod load_single;
mod loader_messages;
mod project_trust;
mod provider_native;
mod provider_oauth;
mod provider_stream;
mod runtime_snapshot;
mod runtime_state;
mod rust_api;
mod standard_handlers;
mod tool_values;
mod user_bash;
mod virtual_model;

pub(crate) use api_capabilities::{
    ApiCapabilityPolicy, check_context_host_call, require_for_context, require_provider_config,
};
pub use bridges::{
    CommandContextBridge, ContextBridge, ExtensionErrorReport, ExtensionErrorReporter,
    ToolContextBridge, set_command_context_bridge, set_context_bridge,
    set_extension_error_reporter, set_tool_context_bridge,
};
#[cfg(feature = "tui")]
pub use bridges::{ComponentBridge, ThemeBridge, set_component_bridge, set_theme_bridge};
pub use installation::{install, install_with_host_config, is_installed};
pub(crate) use installation::{prepare_install, publish_install, uninstall};
pub use js_callbacks::{JsArgBuilder, JsCallbackError};
pub use live_extensions::{
    ExtensionLiveSyncHook, live_extension, refresh_extension, refresh_extensions,
    set_extension_live_sync,
};
pub use load_batch::{
    discover_and_load_extensions, load_extension_from_factory, load_extensions,
    load_extensions_cached,
};
pub use loader_messages::{
    DEFAULT_STALE_MESSAGE, NOT_INITIALIZED_MESSAGE, SET_MODEL_NOT_INITIALIZED_MESSAGE,
};
pub use runtime_snapshot::{create_extension_runtime, create_extension_runtime_shared};
pub(crate) use runtime_state::cancel_runtime_bridges;
pub use runtime_state::{
    PendingProviderConfigError, ProviderRuntimeActions, RuntimeCreateContextFn, RuntimeShared,
    ToolOutputSchemaLookup, bind_runtime_actions, bind_runtime_create_context,
    bind_runtime_provider_actions, bind_runtime_refresh_tools, bind_runtime_tool_output_schema,
    runtime_flag_values, runtime_invalidate, runtime_pending_native_provider_registrations,
    runtime_pending_provider_registrations, runtime_pending_virtual_model_registrations,
    runtime_provider_config_errors, runtime_set_flag_value, runtime_stale_message,
    take_runtime_pending_native_provider_registrations,
    take_runtime_pending_provider_registrations, take_runtime_pending_virtual_model_registrations,
    take_runtime_provider_config_errors,
};
pub use rust_api::create_extension;

pub(crate) use api_entry::{ApiEntry, EventHandlerFn};
pub(crate) use handler_state::{
    set_provider_action_error, take_handler_event_mutation, take_handler_event_refs,
    take_handler_input_images_same_ref, take_handler_messages_changed, take_last_js_error_stack,
    take_project_trust_handler_failure,
};
pub(crate) use js_callbacks::{JsCallback, begin_dispatch, end_dispatch};
pub(crate) use live_extensions::{
    LiveExtensionRecord, capture_live_records, refresh_extension_handlers, with_live_records,
};
pub(crate) use provider_native::{native_provider_from_js, provider_config_from_js};
pub(crate) use standard_handlers::coerce_handler_result;
pub(crate) use virtual_model::virtual_model_from_js;

#[cfg(feature = "webassembly")]
use js_callbacks::engine_for_context;

// Preserve the loader's tracing target when its call sites move into child modules.
const LOG_TARGET: &str = module_path!();

#[cfg(test)]
#[path = "tests/live_event_owner_tests.rs"]
mod live_event_owner_tests;
#[cfg(all(test, feature = "runtime"))]
#[path = "tests/regression_tests.rs"]
mod regression_tests;

#[cfg(test)]
#[path = "tests/api_capability_tests.rs"]
mod api_capability_tests;
