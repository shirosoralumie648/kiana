//! modes/interactive/interactive-mode.ts —— 交互模式核心。
//!
//! 本入口保留共享状态与既有导出。构造器、启动流程、事件循环、补全、终端切换、
//! 编辑器代理、显示路径与界面组件由同级子模块实现。其余方法在 [`session`]、
//! [`events`]、[`render`]、[`lifecycle`]、[`resources`]、[`reload`]、[`input`]、
//! [`extension_ui`] 与 [`commands`] 子模块里按 TS 章节实现。
//!
//! # 借用纪律（所有子模块必须遵守）
//!
//! `InteractiveMode` 是 `Rc<RefCell<InteractiveModeInner>>` 的薄包装：
//!
//! * 构造器里挂到 `AgentSessionRuntime` 的回调（`set_before_session_invalidate` /
//!   `set_rebind_session`）会在会话切换**期间**被内联 `await`；调用方此时可能正持有
//!   `&mut InteractiveMode`。因此状态放在 `RefCell` 里，回调用 `Weak` 升级出新的包装层。
//! * **绝不能在 `.await` 期间持有 `inner.borrow()` / `borrow_mut()`**：回调与事件任务会在
//!   同一 LocalSet 上重入。需要跨 `await` 的状态先取出（例如 `theme_controller` 用
//!   `take()`），或只在同步的短作用域里借用。
//! * 组件句柄统一用 `Rc<RefCell<T>>`；挂到容器里的是 [`SharedComponentProxy`]，因此同一
//!   组件既在渲染树里、又能被宿主继续修改（对应 TS 的引用语义）。
//!
//! # 与上下游的关系
//!
//! * 生产代码里的唯一调用方是 `kiana-coding-agent`（`crates/kiana-coding-agent/src/app.rs`）：
//!   交互分支构造本类型后调用 `run()`；设置 `KIANA_STARTUP_BENCHMARK` 的基准路径只调用
//!   `init()` 再 `stop()`。
//! * crate 根（`lib.rs`）与 [`crate::index`] 再导出 [`InteractiveMode`] /
//!   [`InteractiveModeOptions`]；`format_crash_extension_hint` 与 `format_resume_command`
//!   也由 crate 根公开。
//! * [`session`]、[`events`]、[`render`]、[`lifecycle`] 等子模块用 `impl InteractiveMode`
//!   扩展同一个类型，并通过 `InteractiveModeInner` 的字段共享状态；字段改名会波及全部
//!   子模块。
//! * 所有终端读写都经 [`InteractiveRenderer`] / [`InteractiveTuiReference`]
//!   （定义在 `tui_renderer`）——`init()` 早期打印模型作用域的 `println!` 除外；
//!   入口不直接拼装终端转义序列。
//!
//! # 一次典型的执行流程
//!
//! 1. 构造：[`InteractiveMode::new`] 按 TS 顺序建立渲染器、容器树、默认编辑器、footer 与
//!    主题控制器，最后把 `before_session_invalidate` / `rebind_session` 回调挂到
//!    `AgentSessionRuntime`。
//! 2. 初始化：`init()` 注册信号处理器、准备 changelog、装配 chat viewport 并挂载 TUI，
//!    等终端配色返回后构建 header，再安装 fd/rg、绑定按键、初始化扩展会话与初始消息。
//!    `is_initialized` 在 `ui.start()` 之后立即置 `true`，早于扩展初始化与初始消息渲染。
//! 3. 主循环：`run()` 根据终端事件和渲染请求唤醒 UI，并在后台检查模型目录与更新。
//!    用户输入交给 `session.prompt()`。
//! 4. 关停：退出路径记录 [`InteractiveExit`] 并唤醒主循环，向调用方交还控制权。
//!    Panic hook 使用独立的终端快照直接恢复终端。
//!
//! # 失败模式
//!
//! * `RefCell` 借用冲突会 panic（`BorrowMutError`）。这是交互模式最主要的运行时风险，
//!   规则见上面的“借用纪律”。
//! * `switch_tui_mode` 在旧渲染器仍有 overlay 条目时返回 `false` 且不做任何切换；
//!   目标渲染器是全屏（viewport）而 `fullscreen_layout_root` 尚未由 `init()` 设置时，
//!   挂载/切换会 `expect` panic。
//! * 用户可见错误不走 `Result`：`run()` 把 `session.prompt()` 的错误经
//!   `prompt_error_message` 转成聊天区消息后继续循环。
//! * `fg` / `bold` 依赖全局主题已初始化，否则 panic（对应 TS 在同样位置的调用错误）。

#![allow(
    dead_code,
    reason = "拆分协议：interactive_mode.rs 是 §7.2 拆分的共享核心，后续单元在子模块里使用这些符号；dead_code 只在整 crate 合并后消失"
)]

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use kiana_ai::types::{AssistantMessage, ImageContent};
use kiana_config::keybindings::KeybindingsManager;
use kiana_config::settings::SettingsManager;
use kiana_ext_api::MarkdownTransformer;
use kiana_ext_api::ui::{AutocompleteProviderFactory, EditorFactory, WorkingIndicatorOptions};
use kiana_resources::footer_data_provider::FooterDataProvider;
use kiana_session::agent_session::{AgentSession, AgentSessionUnsubscribe};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use kiana_session_core::session_manager::ReadonlySessionManager;
use kiana_tui::autocomplete::AutocompleteProvider;
use kiana_tui::components::editor::PasteCollapseConfig;
use kiana_tui::components::scroll_view::ScrollView;
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::main_screen::TuiMainScreenRenderState;
use kiana_tui::terminal_colors::Terminal;
use kiana_tui::theme::theme_controller::InteractiveThemeController;
use kiana_tui::tui::{Component, Container, TuiMode};
use kiana_tui::ui_kit::keybinding_hints::{KeyTextFormatOptions, format_key_text};

use crate::components::assistant_message::AssistantMessageComponent;
use crate::components::bash_execution::BashExecutionComponent;
use crate::components::custom_editor::CustomEditor;
use crate::components::footer::FooterComponent;
use crate::components::status_indicator::{IdleStatus, StatusIndicator};
use crate::components::todo_panel::TodoPanel;
use crate::components::tool_execution::ToolExecutionComponent;
use crate::program_status_reporter::{BlockedStatus, ProgramStatusReporter};
use crate::render_core::i18n::Translator;
use crate::tui_renderer::{InteractiveRenderer, InteractiveTuiReference, SharedComponentProxy};

// TS `export { createInteractiveTui, createInteractiveTuiReference } from "./tui-renderer.ts";`
pub use crate::tui_renderer::{create_interactive_tui, create_interactive_tui_reference};

mod autocomplete;
mod autocomplete_items;
pub mod commands;
mod composer;
mod diagnostics;
mod display_paths;
mod editor;
pub mod events;
pub mod extension_ui;
mod initialization;
pub mod input;
pub mod lifecycle;
pub use lifecycle::{ExitReason, InteractiveExit};
mod main_loop;
mod presentation;
pub mod reload;
pub mod render;
pub mod render_core_host;
pub mod resources;
pub mod session;
mod side_state;
mod startup;
mod status_line;
pub(crate) mod terminal_runtime;
mod theme_runtime;
#[doc(hidden)]
pub mod update_prompt;
mod workbench_runtime;

pub(crate) use autocomplete_items::{
    create_fuzzy_autocomplete_items, format_login_provider_completion_description,
    get_login_provider_completion_options, get_login_provider_search_text,
    prefix_autocomplete_description_with, thinking_level_literal,
};
pub(crate) use diagnostics::{
    ANTHROPIC_SUBSCRIPTION_AUTH_WARNING, RADIUS_LOGIN_INTRO, auth_type_order,
    format_crash_timestamp, has_default_model_provider, is_anthropic_subscription_auth_key,
    is_unknown_model, llama_cpp_post_login_guidance, quote_if_needed, should_suggest_bug_report,
};
pub use diagnostics::{
    ResumeCommandSource, format_crash_extension_hint, format_resume_command,
    format_resume_command_with,
};
pub(crate) use display_paths::{encode_uri_component, path_basename};
use editor::DefaultEditorProxy;
pub(crate) use editor::{ActiveEditor, EditorComponentProxy};
pub(crate) use presentation::{BuiltInHeader, ExpandableText, reduced_motion, screen_reader};
use presentation::{HEADER_ACCENT_WIDTHS, bold, fg};
use theme_runtime::RendererThemeHost;

/// 可展开/折叠的组件（TS `interface Expandable`）。
pub(crate) trait Expandable {
    /// `setExpanded(expanded)`。
    fn set_expanded(&mut self, expanded: bool);
}

/// `borderColor` 回调（与 `kiana_tui::editor_component::EditorBorderColor` 区分：扩展工厂/主题
/// 产生的颜色函数带 `Send + Sync`）。
pub(crate) type BorderColorFn = Box<dyn Fn(&str) -> String + Send + Sync>;

/// 登录 provider 的补全项（TS `LoginProviderCompletionOption`）。
#[derive(Debug, Clone)]
pub(crate) struct LoginProviderCompletionOption {
    /// provider id。
    pub id: String,
    /// 展示名。
    pub name: String,
    /// 该 provider 支持的认证类型（按 `AUTH_TYPE_ORDER` 排序）。
    pub auth_types: Vec<kiana_ai::auth::types::AuthType>,
    /// OAuth 是否由订阅支撑。
    pub subscription: Option<bool>,
}

/// `this.autocompleteProvider` 的 Rust 适配。
///
/// TS 把同一个 provider 实例同时交给 `defaultEditor` 和扩展编辑器；Rust 的
/// `Box<dyn AutocompleteProvider>` 归编辑器独占（trait 方法需要 `&mut self`），无法共享，
/// 因此核心保存一个**重建工厂**：每次调用返回一份与当前设置等价的 provider。
/// `setCustomEditorComponent` 通过 [`InteractiveMode::autocomplete_provider_for_editor`] 取用。
pub(crate) type AutocompleteProviderBuilder = Rc<dyn Fn() -> Option<Box<dyn AutocompleteProvider>>>;

/// `onInputCallback?: (text: string) => void`。
pub(crate) type InputCallback = Box<dyn FnOnce(UserInput)>;

#[derive(Default)]
pub(crate) struct UserInput {
    pub text: String,
    pub images: Vec<kiana_ai::types::ImageContent>,
}

/// 某个模式在压缩期间排队的消息（TS `CompactionQueuedMessage`）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CompactionQueuedMessage {
    pub id: kiana_session::agent_session::PendingMessageId,
    /// 文本。
    pub text: String,
    pub images: Vec<kiana_ai::types::ImageContent>,
    /// `"steer" | "followUp"`。
    pub mode: CompactionQueueMode,
}

/// [`CompactionQueuedMessage::mode`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompactionQueueMode {
    /// `"steer"`。
    Steer,
    /// `"followUp"`。
    FollowUp,
}

/// 选择器身份 token（TS 里是 `object`，用引用相等判断过期）。
pub(crate) struct SelectorToken;

/// 扩展对话框栈的一项（TS 的内联对象）。
pub(crate) struct ExtensionDialog {
    /// 对话框组件。
    pub component: SharedComponent,
    /// 阻塞状态。
    pub blocked: Option<BlockedStatus>,
}

/// 扩展终端输入监听器的登记项（TS 的 `Set<{handler, unsubscribe}>` 元素）。
pub(crate) struct ExtensionTerminalInputSubscription {
    /// 处理器。
    pub handler: kiana_ext_api::ui::TerminalInputHandler,
    /// 退订句柄。
    pub unsubscribe: Box<dyn Fn() + Send + Sync>,
}

/// 内置 header 的两种形态（TS `Component | undefined`，静默启动时是空 `Text`）。
pub(crate) enum HeaderComponent {
    /// `BuiltInHeader`（可展开）。
    BuiltIn(Rc<RefCell<BuiltInHeader>>),
    /// 静默启动时的 `new Text("", 0, 0)`。
    Empty,
}

/// `InteractiveModeOptions`。
///
/// TS 的字段全部可选；Rust 用 `Option` 一一对应。`tui_mode` 使用
/// [`kiana_config::settings::TuiMode`]（设置文件的枚举），转换成渲染器的
/// [`kiana_tui::TuiMode`] 在构造器里完成。
#[derive(Default)]
pub struct InteractiveModeOptions {
    /// 迁移到 auth.json 的 provider（启动时告警）。
    pub migrated_providers: Option<Vec<String>>,
    /// TUI 初始化前收集的诊断。
    pub startup_diagnostics: Option<Vec<AgentSessionRuntimeDiagnostic>>,
    /// 宿主启动时注入的 `collect_checks()` 快照（`/doctor` 渲染用）。
    ///
    /// `kiana-interactive` 不依赖 `kiana-coding-agent`，采集由宿主完成；`None` 表示宿主
    /// 没有提供快照，`/doctor` 仍渲染实时配置层级并在状态行说明。
    pub doctor_checks: Option<Vec<kiana_core::doctor::Check>>,
    /// 会话模型无法恢复时的告警。
    pub model_fallback_message: Option<String>,
    /// reload 后要信任的 cwd。
    pub auto_trust_on_reload_cwd: Option<String>,
    /// 启动时要发送的初始消息。
    pub initial_message: Option<String>,
    /// 初始消息附带的图片。
    pub initial_images: Option<Vec<ImageContent>>,
    /// 初始消息之后继续发送的消息。
    pub initial_messages: Option<Vec<String>>,
    /// 强制显示详细启动信息。
    pub verbose: Option<bool>,
    /// TUI 布局模式。
    pub tui_mode: Option<kiana_config::settings::TuiMode>,
    /// 本次调用的初始主题设置。
    pub initial_theme_setting: Option<String>,
    /// Session storage root selected by the host's startup configuration.
    pub sessions_root: Option<std::path::PathBuf>,
    /// 终端实现（缺省为进程终端）。
    pub terminal: Option<Box<dyn Terminal>>,
}

/// 渲染器 TUI 模式 → 设置文件的 [`kiana_config::settings::TuiMode`]。
///
/// `switch_tui_mode` 末尾用它把新模式写回 `options.tui_mode`，让后续读取选项的代码
/// 看到切换后的值（方向与 `renderer_tui_mode` 相反）。
pub(crate) fn settings_tui_mode(mode: TuiMode) -> kiana_config::settings::TuiMode {
    match mode {
        TuiMode::Regular => kiana_config::settings::TuiMode::Regular,
        TuiMode::Fullscreen => kiana_config::settings::TuiMode::Fullscreen,
    }
}

/// [`InteractiveMode`] 的全部字段（TS §2.50.2 字段表一一对应）。
///
/// 字段对子模块可见（`interactive_mode::*` 是 `crate::interactive_mode` 的后代模块），
/// 后续单元在各自文件里写 `impl InteractiveMode` 时通过 `self.inner.borrow_mut().field`
/// 访问。**借用纪律见文件头**。
pub(crate) struct InteractiveModeInner {
    // --- 运行时与渲染 ---
    /// `Rc` 共享：`ProgramStatusReporter` 的会话名 getter 与主题/设置的读取闭包需要
    /// 在**不借 `inner`** 的情况下读取实时 `runtimeHost.session`（见构造器）。
    pub(crate) runtime_host: Rc<AgentSessionRuntime>,
    pub(crate) terminal: Rc<RefCell<Box<dyn Terminal>>>,
    pub(crate) renderer: Rc<RefCell<InteractiveRenderer>>,
    pub(crate) ui: InteractiveTuiReference,
    pub(crate) main_screen_render_state: Option<TuiMainScreenRenderState>,

    // --- 容器 ---
    pub(crate) loaded_resources_container: Rc<RefCell<Container>>,
    pub(crate) chat_container: Rc<RefCell<Container>>,
    pub(crate) document_container: Rc<RefCell<Container>>,
    pub(crate) transcript_scroll_view: Option<Rc<RefCell<ScrollView>>>,
    pub(crate) fullscreen_layout_root: Option<SharedComponent>,
    pub(crate) pending_messages_container: Rc<RefCell<Container>>,
    pub(crate) status_container: Rc<RefCell<Container>>,
    pub(crate) widget_container_above: Rc<RefCell<Container>>,
    pub(crate) widget_container_below: Rc<RefCell<Container>>,
    // The built-in above-editor slot has its own key space, outside extension widgets.
    todo_panel: Option<Rc<RefCell<TodoPanel>>>,
    todo_dialog: std::rc::Weak<RefCell<TodoPanel>>,
    pub(crate) workbench_ui: workbench_runtime::WorkbenchUiState,
    pub(crate) editor_container: Rc<RefCell<Container>>,
    composer_container: Rc<RefCell<Container>>,
    composer_ready: Rc<Cell<bool>>,
    pub(crate) footer_container: Rc<RefCell<Container>>,
    pub(crate) header_container: Rc<RefCell<Container>>,

    // --- 编辑器与自动补全 ---
    pub(crate) default_editor: Rc<RefCell<CustomEditor>>,
    /// 当前活动编辑器。扩展替换编辑器时，子模块需要同时替换 `editor_container` 的子项并
    /// 更新 [`ActiveEditor::address`]（[`ActiveEditor::Custom`] 分支保存的是新代理地址）。
    pub(crate) editor: ActiveEditor,
    pub(crate) editor_component_factory: Option<EditorFactory>,
    /// `this.autocompleteProvider` 的 Rust 等价物（重建工厂，见
    /// [`AutocompleteProviderBuilder`]）。`setup_autocomplete_provider` 每次重建后刷新它，
    /// 扩展编辑器替换时用 [`InteractiveMode::autocomplete_provider_for_editor`] 取一份新实例。
    pub(crate) autocomplete_provider: Option<AutocompleteProviderBuilder>,
    pub(crate) autocomplete_provider_wrappers: Vec<AutocompleteProviderFactory>,
    pub(crate) fd_path: Option<String>,
    pub(crate) active_selector_token: Option<Rc<SelectorToken>>,
    pub(crate) active_selector_dispose: Option<Box<dyn FnMut()>>,

    // --- footer ---
    pub(crate) footer: Rc<RefCell<FooterComponent>>,
    status_line: status_line::StatusLineRuntime,
    pub(crate) footer_data_provider: Arc<FooterDataProvider>,

    // --- 基础状态 ---
    pub(crate) keybindings: Arc<KeybindingsManager>,
    pub(crate) version: String,
    pub(crate) is_initialized: bool,
    pub(crate) on_input_callback: Option<InputCallback>,
    pub(crate) pending_user_inputs: Vec<UserInput>,
    pub(crate) active_status_indicator: Option<Box<dyn StatusIndicator>>,
    pub(crate) active_working_indicator_embedded: bool,
    pub(crate) idle_status: IdleStatus,
    pub(crate) working_message: Option<String>,
    pub(crate) working_visible: bool,
    pub(crate) working_indicator_options: Option<WorkingIndicatorOptions>,
    /// TS `private readonly defaultWorkingMessage = "Working"`。
    pub(crate) default_working_message: String,
    /// TS `private readonly defaultHiddenThinkingLabel = "Thinking..."`。
    pub(crate) default_hidden_thinking_label: String,
    pub(crate) hidden_thinking_label: String,
    pub(crate) transcript_translator: Rc<RefCell<Translator>>,
    pub(crate) empty_state_visible: Rc<Cell<bool>>,
    pub(crate) last_sigint_time: f64,
    pub(crate) last_escape_time: Option<tokio::time::Instant>,
    pub(crate) side_ui: Option<side_state::SideUiState>,
    pub(crate) changelog_markdown: Option<String>,
    pub(crate) startup_notices_shown: bool,
    pub(crate) anthropic_subscription_warning_shown: bool,

    // --- 状态行跟踪 ---
    pub(crate) last_status_spacer: Option<SharedComponent>,
    pub(crate) last_status_text: Option<SharedComponent>,
    pub(crate) last_status_message: String,
    pub(crate) managed_tool_status_started: bool,

    // --- 流式消息跟踪 ---
    pub(crate) streaming_component: Option<Rc<RefCell<AssistantMessageComponent>>>,
    /// 边界压缩时已经渲染过的条目 id：对应的 `EntryAppended` 事件随后到达时只移除标记、
    /// 不再重复渲染（消费点在 `events` 子模块）。
    pub(crate) entries_rendered_by_boundary_compaction: IndexSet<String>,
    pub(crate) streaming_message: Option<AssistantMessage>,

    // --- 工具执行跟踪 ---
    pub(crate) pending_tools: IndexMap<String, Rc<RefCell<ToolExecutionComponent>>>,

    // --- 显示选项 ---
    pub(crate) tool_output_expanded: bool,
    pub(crate) hide_thinking_block: bool,
    pub(crate) output_pad: usize,
    pub(crate) mermaid_markdown_transformer: MarkdownTransformer,

    // --- 技能命令 ---
    pub(crate) skill_commands: IndexMap<String, String>,

    // --- 订阅与信号 ---
    pub(crate) unsubscribe: Option<AgentSessionUnsubscribe>,
    /// 当前事件 drain 任务；重绑会话时先 abort，丢弃旧会话已排队但尚未处理的事件。
    pub(crate) event_task: Option<tokio::task::JoinHandle<()>>,
    /// `/diff` 的只读后台收集；重复触发或退出时取消旧操作。
    pub(crate) diff_task_cancel: Option<tokio_util::sync::CancellationToken>,
    pub(crate) signal_cleanup_handlers: Vec<lifecycle::Cleanup>,
    pub(crate) suspend_cleanup: Option<lifecycle::Cleanup>,

    // --- bash ---
    pub(crate) is_bash_mode: bool,
    pub(crate) bash_component: Option<Rc<RefCell<BashExecutionComponent>>>,
    pub(crate) pending_bash_components: Vec<Rc<RefCell<BashExecutionComponent>>>,

    // --- 压缩 / 重试 ---
    pub(crate) auto_compaction_escape_handler: Option<Box<dyn FnMut()>>,
    pub(crate) retry_escape_handler: Option<Box<dyn FnMut()>>,
    pub(crate) compaction_queued_messages: Vec<CompactionQueuedMessage>,

    // --- 关闭 ---
    pub(crate) shutdown_requested: bool,
    pub(crate) is_shutting_down: bool,
    pub(crate) last_exit: Option<InteractiveExit>,
    pub(crate) exit_notify: tokio_util::sync::CancellationToken,

    // --- 程序状态（OSC 7501）---
    pub(crate) program_status: ProgramStatusReporter,

    // --- bug 提示 ---
    pub(crate) bug_report_hint_shown: bool,
    pub(crate) install_change_warning_shown: bool,

    // --- 扩展 UI ---
    pub(crate) extension_dialogs: Vec<ExtensionDialog>,
    /// 第 12 周渲染核心宿主：构造时读一次 `KIANA_NEXT_RENDER_CORE`，运行期不再读环境
    /// 变量。开关关闭时所有方法都是 no-op（默认渲染路径不变）。
    pub(crate) render_core_host: render_core_host::RenderCoreHost,
    pub(crate) extension_terminal_input_subscriptions: Vec<ExtensionTerminalInputSubscription>,
    pub(crate) extension_widgets_above: IndexMap<String, SharedComponent>,
    pub(crate) extension_widgets_below: IndexMap<String, SharedComponent>,
    pub(crate) custom_footer: Option<SharedComponent>,
    pub(crate) built_in_header: Option<HeaderComponent>,
    pub(crate) custom_header: Option<SharedComponent>,

    // --- 选项与主题 ---
    pub(crate) options: InteractiveModeOptions,
    pub(crate) on_right_click_paste: Rc<dyn Fn()>,
    pub(crate) auto_trust_on_reload_cwd: Option<String>,
    /// 主题控制器。`applyFromSettings` / `waitForTerminalColors` / `disableAutoSync` /
    /// `rebindTui` 期间会被 `take()` 成 `None`（避免跨 `await` 持有 `RefCell` 借用），
    /// 子模块不要假设它始终是 `Some`。
    pub(crate) theme_controller: Option<InteractiveThemeController>,

    /// Rust-only：git 分支监听器的退订句柄（TS 不保存句柄，监听器随 provider 释放）。
    pub(crate) branch_change_unsubscribe: Option<kiana_core::event_bus::Unsubscribe>,
}

/// `MAX_WIDGET_LINES`（TS `static readonly MAX_WIDGET_LINES = 10`）。
pub(crate) const MAX_WIDGET_LINES: usize = 10;

/// 交互模式核心。
///
/// 字段都在 `InteractiveModeInner`：构造器里挂给 `AgentSessionRuntime` 的回调需要在
/// 会话切换期间重入同一对象，`RefCell` 提供 TS 的 `this` 引用语义。所有方法都是薄包装，
/// 只在同步短作用域内借用。
#[derive(Clone)]
pub struct InteractiveMode {
    pub(crate) inner: Rc<RefCell<InteractiveModeInner>>,
}

/// 把 `Rc<RefCell<T>>` 变成共享组件句柄（等价于 `Container.addChild(component)` 保存引用）。
fn shared<T: Component + 'static>(handle: &Rc<RefCell<T>>) -> SharedComponent {
    Rc::clone(handle) as SharedComponent
}

/// 把共享句柄包成容器子项（渲染/输入/焦点全部转发）。
fn boxed_shared(handle: &SharedComponent) -> Box<dyn Component> {
    Box::new(SharedComponentProxy::new(Rc::clone(handle)))
}

fn new_container() -> Rc<RefCell<Container>> {
    Rc::new(RefCell::new(Container::new()))
}

/// 环境变量的 JS 真值判断（存在且非空）。
fn env_is_truthy(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

impl InteractiveMode {
    /// `Weak` 句柄（回调/派生任务用）。
    pub(crate) fn downgrade(&self) -> Weak<RefCell<InteractiveModeInner>> {
        Rc::downgrade(&self.inner)
    }

    /// `get session()`。
    pub fn session(&self) -> AgentSession {
        self.inner.borrow().runtime_host.session()
    }

    /// `get sessionManager()`。
    pub fn session_manager(&self) -> Arc<dyn ReadonlySessionManager> {
        self.session().session_manager()
    }

    /// `get settingsManager()`。
    pub fn settings_manager(&self) -> SettingsManager {
        self.session().settings_manager()
    }

    /// 当前已初始化。
    pub fn is_initialized(&self) -> bool {
        self.inner.borrow().is_initialized
    }

    /// `this.defaultEditor` 的共享句柄。
    pub(crate) fn default_editor(&self) -> Rc<RefCell<CustomEditor>> {
        Rc::clone(&self.inner.borrow().default_editor)
    }
}

/// 共享测试夹具（`tests/common/mod.rs`，support-subsystems 单元维护）：这里按路径引用
/// 同一份文件（不复制、不另建 `tests/support`），供需要完整 `AgentSessionRuntime` 的回归
/// 测试使用；纯函数测试不需要它。
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_common;

#[cfg(test)]
mod tests;
