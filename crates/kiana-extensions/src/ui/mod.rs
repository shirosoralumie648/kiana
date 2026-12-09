//! 扩展 UI 适配层：把 `ExtensionUIContext` 接到 JS，并提供 `@earendil-works/kiana-tui` 的运行期面。
//!
//! - [`adapter`]：`JsComponent` / `JsEditorComponent`——把 JS 组件对象实现为 `kiana_tui::Component`；
//! - [`print_json`]：print/json 模式的 no-op UI 上下文（复用 `runner::noop_ui` 的单一实现）；
//! - 本模块：原生类（`Text`/`Box`/`Editor`/…）、`ctx.ui` 的 JS 桥、TUI 代理、主题实例。
//!
//! TS 源：`packages/tui/src/tui.ts`、`packages/tui/src/components/*.ts`、
//! `packages/coding-agent/src/core/extensions/types.ts`、`runner.ts`。
//!
//! # 安装（设计文档 §9.2）
//!
//! [`install`] 在 prelude、node globals、context 之后调用。它安装：
//!
//! - `globalThis.__kiana_refs`：JS 值引用表（原生类持有 JS 回调/对象用引用 id，不用
//!   `Persistent`，避免引擎销毁顺序问题）；
//! - `globalThis.__kiana_tui_native`：原生类与原生函数；
//! - `globalThis.__kiana_tui`：`js/ui/tui.js` 定义的完整运行期面（`Container`/`Stack`/`VStack`/
//!   `HStack` 是 JS 类；`Editor` 是 JS 类继承原生 `Editor`，从而 `extends`/`super` 可用；
//!   其余符号直接引用原生实现）；
//! - `globalThis.__kiana_ui_native` 与 `globalThis.__kiana_ctx_make_ui`：`ctx.ui` 的 JS 桥
//!   （`js/ui/ui.js`）；
//! - `Symbol.for("@earendil-works/kiana-coding-agent:theme")` 与旧键：当前主题的原生实例
//!   （§5.5：扩展通过全局 symbol 读取主题，必须拿到同一个 Rust 原生实例）；
//! - host kind `"kiana_ui"`：`ctx.ui.select/confirm/input/editor/custom` 的异步桥。
//!
//! 虚拟模块单元（`@earendil-works/kiana-tui`）应从 `globalThis.__kiana_tui` 取导出；本模块不
//! `include_str!` 其它单元的 JS。
//!
//! # 线程与重入
//!
//! 引擎是单线程的（§2.0）。UI 工厂闭包是 `Send + Sync`，不能捕获 `Rc<JsEngine>`；它们在
//! 被调用时用 [`adapter::JsEngineSlot::current`] 查回引擎。所有「Rust 调 JS」都走
//! [`adapter::with_engine_js`]：已处于 JS 事务时复用当前 `Ctx`，绝不嵌套 `with_js`。
//!
//! 原生方法入口的 `with_active_ctx` 是这套重入协议的登记点：
//! 它把当前 `Ctx` 压入线程局部事务栈，使方法体内任何 `with_engine_js` 都复用同一事务；
//! 守卫在方法返回时出栈。进入时还会补做在事务外（JS 终结器、组件 Drop）登记的延迟引用
//! 清理（`adapter` 的 `PENDING_DISPOSALS`/`PENDING_REF_DROPS`）。守卫是 `!Send` 且只能
//! 包住一次同步调用，不能跨 `await` 保存，所以在每个 `#[qjs]` 方法开头声明、离开作用域
//! 时自动释放；在会回调 JS 的方法上漏写这一行，嵌套的 `with_engine_js` 会尝试对已借用
//! 的 runtime 再开事务并 panic。
//!
//! # 本模块负责的边界
//!
//! 只处理「扩展 JS 能看到的 UI 对象」，不实现模块加载、事件派发或组件转发（分别属于
//! `loader`、`runner`、[`adapter`]）。三类入口：
//!
//! - 原生组件类：`#[rquickjs::class]` 包装 `kiana-tui` 的 Rust 组件，方法名/参数与
//!   `packages/tui/src/components/*.ts` 一致，由 `js/ui/tui.js` 组装成 `__kiana_tui`；
//! - `ctx.ui`：`js/ui/ui.js` 的包装对象调用 `__kiana_ui_native.ExtensionUI`（[`JsUiBridge`]），
//!   异步对话框再经 `__kiana.promise("kiana_ui", …)` 进入 [`HOST_KIND`] 的处理器；
//! - 宿主侧工厂：widget/footer/header/editor/custom 的 JS 工厂以引用 id 保存，宿主在渲染
//!   线程调用 Rust 工厂闭包时再开事务回到 JS。
//!
//! # 引用与生命周期（`__kiana_refs`）
//!
//! 原生类不能把 `Persistent` 存进 `Rc` 组件（引擎可能先于组件销毁），因此回调与需要跨调用
//! 保留的 JS 对象（组件、TUI 对象、工厂）都经 [`adapter`] 的引用表保存成 `u64` id；主题实例
//! 走 `__kiana_theme_cache`/`__kiana_live_theme` 这两个独立缓存。由此有两条硬约束：
//!
//! - **只在事务里读写引用表**：`store_ref`/`load_ref` 需要 `Ctx`；从渲染等无事务路径回调 JS
//!   时统一走 `with_engine_js`（已处于事务则复用当前 `Ctx`，否则新开一个）。
//! - **引用释放是显式的**：本模块只有 [`JsSelectList`]、[`JsTui`]、[`JsUiBridge`] 的 `Drop`
//!   会清理引用（`release_ref`，或 `JsTui` 用的 `schedule_disposal`）；部分回调槽在替换时
//!   立即释放旧值（`replace_callback_ref`、`setFooter`/`setHeader`/`setEditorComponent`），
//!   而 `onSubmit`/`borderColor` 等 setter 直接覆盖。其余引用留在表里，随引擎销毁
//!   （`__kiana_refs` 是普通 JS 对象）一起回收。
//!
//! 例外是重绘回调：`request_render_from_js`/`request_render_fn_from_js` 会把创建时的
//! `Rc<JsEngine>` 捕获进回调，因此构造过 `Loader`/`ScrollView` 等组件的引擎在组件存活期间
//! 不会被释放（`adapter::JsComponent` 则用 `Weak`，两者策略不同）。
//!
//! 另一条贯穿本模块的规则是「回调用队列、方法返回后再派发」：`Input`/`SelectList`/
//! `SettingsList` 的回调在 kiana-tui 的 `handle_input`/`handle_mouse` 内部触发，此时组件正被
//! `RefCell` 可变借用；立刻回调 JS 会让 `getValue()` 之类的重入 `borrow_mut` panic。因此
//! 回调参数先写入 `pending_*`，借用释放后由 `drain_callbacks` 统一调用。
//!
//! # 一次典型调用
//!
//! 1. 扩展 `new Text(...)`：`JsText::new` 按 JS `Number()`/`String()` 语义归一化参数，构造
//!    `kiana_tui` 组件；挂到 JS `Container`/`TUIProxy` 之后由 `adapter::JsComponent` 把
//!    `render`/`handleInput` 转发回 JS。
//! 2. 扩展调用 `ctx.ui.select(...)`：`js/ui/ui.js` → `__kiana.promise("kiana_ui", payload)` →
//!    `ui_host_kind` 解析 payload → `spawn_local` 中 await `ExtensionUiContext::select` →
//!    `HostCompletion::Settle` 回到 JS Promise。`notify`/`setStatus` 等同步成员不经过 promise。
//! 3. 宿主装配 UI：`setWidget`/`setFooter`/… 把 JS 工厂存成引用；宿主之后调用 Rust 工厂闭包时，
//!    本模块把 `TUIProxy`、live 主题等 JS 值传给工厂，返回值包成 `adapter::OwnedJsComponent`
//!    （所有者在替换/关闭时调用 JS `dispose()`）。
//!
//! # 边界与失败模式
//!
//! - `EngineResult<T>` 就是 `rquickjs::Result<T>`：无法转换/校验失败的参数由原生方法抛 JS
//!   异常（可选参数按各自的默认值处理）。
//! - 引擎不可用/无事务时回调**静默降级**：样式函数在调用时查不到引擎就返回原文；
//!   `requestRender` 在构造回调时没有引擎就退化为空操作；autocomplete 退回宿主 provider
//!   （没有则返回「无建议」）。`adapter::JsComponent` 在引擎不可用时返回上一次成功渲染的
//!   行，因此 TUI 还能画出最后一帧。
//! - [`install`] 重复调用会重建 `__kiana_refs`/`__kiana_theme_cache`，旧的引用 id 全部失效；
//!   上层只在引擎创建后调用一次（[`install_attached`]）。
//!
//! # 阅读顺序
//!
//! 主题（[`JsTheme`]、[`current_global_theme`]）→ 简单组件（`Text`/`Box`/`Spacer`）→
//! 交互组件（`Input`/`SelectList`/`SettingsList`/`Editor`）→ [`JsTui`]/[`JsTerminal`] →
//! [`JsUiBridge`] 与工厂桥 → `ui_host_kind`/`autocomplete_host_kind` → [`install`]。
//!
//! # 与 JS 侧的契约
//!
//! `js/ui/tui.js`/`js/ui/ui.js` 按名字读取 `__kiana_tui_native`/`__kiana_ui_native` 的成员，
//! 并定义 `__kiana_tui`、`__kiana_ctx_make_ui` 等全局。改动这里的方法名、参数顺序或返回值
//! 形状会直接破坏 JS 侧；`__kiana_tui` 又被 `virtual_modules` 的
//! `@earendil-works/kiana-tui` 虚拟 namespace 转发（`assembly::publish_kiana_tui_bridge`）。

pub mod adapter;
pub mod print_json;

#[cfg(feature = "tui")]
use kiana_tui::editor_component::AutocompleteProviderObject;

#[cfg(feature = "tui")]
mod autocomplete;
#[cfg(feature = "tui")]
mod autocomplete_wrapper;
#[cfg(feature = "tui")]
mod bordered_loader;
mod bridge;
mod bridge_lifecycle;
#[cfg(feature = "tui")]
mod component_themes;
#[cfg(feature = "tui")]
mod custom;
mod dialogs;
#[cfg(feature = "tui")]
mod editor;
#[cfg(feature = "tui")]
mod editor_callbacks;
#[cfg(feature = "tui")]
mod factories;
#[cfg(feature = "tui")]
mod footer;
mod host;
#[cfg(feature = "tui")]
mod input;
mod install;
#[cfg(feature = "tui")]
pub(crate) use install::install_loader_bridges;
#[cfg(not(feature = "tui"))]
pub(crate) use install::key_value;
pub(crate) use install::prepare_install;
#[cfg(feature = "tui")]
mod keybindings;
#[cfg(feature = "tui")]
mod loaders;
#[cfg(feature = "tui")]
mod overlay;
#[cfg(feature = "tui")]
mod primitives;
#[cfg(feature = "tui")]
mod rich_text;
#[cfg(feature = "tui")]
mod scroll_view;
#[cfg(feature = "tui")]
mod select_list;
#[cfg(feature = "tui")]
mod settings_list;
#[cfg(feature = "tui")]
mod terminal;
#[cfg(feature = "tui")]
mod theme;
#[cfg(feature = "tui")]
mod tui;
mod values;

#[cfg(feature = "tui")]
pub(crate) use autocomplete::autocomplete_provider_value;
#[cfg(feature = "tui")]
pub use autocomplete::{JsAutocompleteProvider, NativeAutocompleteProvider};
#[cfg(feature = "tui")]
pub use bordered_loader::JsBorderedLoader;
pub use bridge::JsUiBridge;
#[cfg(feature = "tui")]
pub use editor::JsEditor;
#[cfg(feature = "tui")]
pub use footer::{JsFooterData, JsFooterStatuses};
#[cfg(feature = "tui")]
pub use input::JsInput;
pub use install::{attach, detach, install, install_attached};
#[cfg(feature = "tui")]
pub use keybindings::JsKeybindings;
#[cfg(feature = "tui")]
pub use loaders::{JsCancellableLoader, JsLoader};
#[cfg(feature = "tui")]
pub use overlay::JsOverlayHandle;
#[cfg(feature = "tui")]
pub use primitives::{JsBox, JsDynamicBorder, JsSpacer, JsText, JsTruncatedText};
#[cfg(feature = "tui")]
pub use rich_text::{JsImage, JsMarkdown};
#[cfg(feature = "tui")]
pub use scroll_view::JsScrollView;
#[cfg(feature = "tui")]
pub use select_list::JsSelectList;
#[cfg(feature = "tui")]
pub use settings_list::JsSettingsList;
#[cfg(feature = "tui")]
pub use terminal::{JsTerminal, set_terminal_size, terminal_size};
#[cfg(feature = "tui")]
pub use theme::{
    JsTheme, current_global_theme, live_theme_value, register_theme_symbols, theme_to_value,
};
#[cfg(feature = "tui")]
pub use tui::JsTui;

/// 光标标记的渲染函数（`packages/tui/src/tui.ts` 的同名导出）：把文本包成伪光标转义序列。
///
/// 本模块把它注册成 `__kiana_tui_native.renderFakeCursor`，`js/ui/tui.js` 再以
/// `renderFakeCursor` 导出；这样扩展拿到的转义序列与 `kiana-tui` 组件内部使用的一致。
#[cfg(feature = "tui")]
pub use kiana_tui::tui::render_fake_cursor;

/// 异步 UI 操作的 host kind（`js/ui/ui.js` 的 `__kiana.promise` 使用）。
pub const HOST_KIND: &str = "kiana_ui";

/// `setWidget` 字符串数组的最大行数（`interactive-mode.ts` 的 `MAX_WIDGET_LINES`）。
///
/// 本模块的 `setWidgetLines` **不**做截断：RPC 的 `setWidget` 记录保留调用方传入的完整数组
/// （`tests/extension_ui_context.rs` 的 `widget_lines_are_forwarded_verbatim_and_cleared`
/// 锁定 12 行原样转发）；截断发生在 interactive 模式的渲染层。
pub const MAX_WIDGET_LINES: usize = 10;
/// 超出行数时追加的固定文本（`interactive-mode.ts:2427`）。
///
/// 与 [`MAX_WIDGET_LINES`] 一样由交互式渲染层使用，本模块的 JS 桥只转发原始行数组。
pub const WIDGET_TRUNCATED: &str = "... (widget truncated)";

/// `kiana_autocomplete` host kind 名。
#[cfg(feature = "tui")]
pub const AUTOCOMPLETE_HOST_KIND: &str = "kiana_autocomplete";

/// 键位名（`Key` 常量在 `js/ui/tui.js` 里逐字镜像 `packages/tui/src/keys.ts`）。
pub const KEY_ESCAPE: &str = "escape";
