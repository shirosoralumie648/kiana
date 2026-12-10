//! 构造交互模式，按顺序装配渲染器、组件与运行时回调。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, MutexGuard};

use indexmap::{IndexMap, IndexSet};
use kiana_config::keybindings::KeybindingsManager;
use kiana_config::settings::{SettingsManager, TuiMode as SettingsTuiMode};
use kiana_core::config::{VERSION, get_agent_dir};
use kiana_ext_api::{LocalBoxFuture, MarkdownTransformer};
use kiana_resources::footer_data_provider::FooterDataProvider;
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::{AgentSessionRuntime, RebindSessionFn};
use kiana_tui::components::editor::{EditorTui, PasteCollapseConfig, PasteStore};
use kiana_tui::theme::get_editor_theme;
use kiana_tui::theme::theme_controller::{InteractiveThemeController, ThemeControllerOptions};
use kiana_tui::tui::{Container, TuiMode};
use kiana_tui::{set_capability_overrides, set_keybindings};

use crate::components::custom_editor::{CustomEditor, CustomEditorOptions};
use crate::components::footer::FooterComponent;
use crate::components::mermaid::{
    GlobalMermaidTheme, MermaidTransformerOptions, create_mermaid_markdown_transformer,
};
use crate::components::status_indicator::IdleStatus;
use crate::program_status_reporter::{GetSessionName, GetTerminal, ProgramStatusReporter};
use crate::render_core::i18n::Translator;
use crate::tui_renderer::{InteractiveRenderer, InteractiveTuiOptions, InteractiveTuiReference};

use super::theme_runtime::RendererThemeHost;
use super::{
    ActiveEditor, DefaultEditorProxy, InteractiveMode, InteractiveModeInner,
    InteractiveModeOptions, boxed_shared, commands, composer, create_interactive_tui,
    create_interactive_tui_reference, new_container, render_core_host, screen_reader, shared,
    workbench_runtime,
};

/// 把设置枚举转换成渲染器枚举。
fn renderer_tui_mode(mode: SettingsTuiMode) -> TuiMode {
    match mode {
        SettingsTuiMode::Regular => TuiMode::Regular,
        SettingsTuiMode::Fullscreen => TuiMode::Fullscreen,
    }
}

fn initial_tui_mode(
    explicit: Option<SettingsTuiMode>,
    screen_reader: impl FnOnce() -> bool,
    settings: &SettingsManager,
) -> SettingsTuiMode {
    explicit
        .or_else(|| screen_reader().then_some(SettingsTuiMode::Regular))
        .unwrap_or_else(|| settings.get_tui_mode())
}

/// 构造器期间的自我引用槽：`Rc::new` 之前创建的闭包（主题控制器 / 右键粘贴）在运行时
/// 通过它升级出 `InteractiveMode`。
type WeakSlot = Rc<RefCell<Option<Weak<RefCell<InteractiveModeInner>>>>>;

/// 锁 [`SettingsManager`] 共享槽（poison 也继续，避免路径上的 panic 改变行为）。
fn lock_settings(slot: &Mutex<SettingsManager>) -> MutexGuard<'_, SettingsManager> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct InitialUi {
    renderer: Rc<RefCell<InteractiveRenderer>>,
    ui: InteractiveTuiReference,
    header_container: Rc<RefCell<Container>>,
    loaded_resources_container: Rc<RefCell<Container>>,
    chat_container: Rc<RefCell<Container>>,
    document_container: Rc<RefCell<Container>>,
    pending_messages_container: Rc<RefCell<Container>>,
    status_container: Rc<RefCell<Container>>,
    widget_container_above: Rc<RefCell<Container>>,
    widget_container_below: Rc<RefCell<Container>>,
    keybindings: Arc<KeybindingsManager>,
    default_editor: Rc<RefCell<CustomEditor>>,
    editor_container: Rc<RefCell<Container>>,
    editor: ActiveEditor,
    footer: Rc<RefCell<FooterComponent>>,
    footer_container: Rc<RefCell<Container>>,
    footer_data_provider: Arc<FooterDataProvider>,
    on_right_click_paste: Rc<dyn Fn()>,
}

struct InitialRuntime {
    hide_thinking_block: bool,
    output_pad: usize,
    theme_controller: InteractiveThemeController,
    program_status: ProgramStatusReporter,
    mermaid_markdown_transformer: MarkdownTransformer,
    render_core_host: render_core_host::RenderCoreHost,
    transcript_translator: Rc<RefCell<Translator>>,
    composer_ready: Rc<Cell<bool>>,
    composer_container: Rc<RefCell<Container>>,
    default_hidden_thinking_label: String,
}

impl InteractiveMode {
    /// `constructor(runtimeHost, options = {})`。
    ///
    /// 对应 spec §2.50.3 的 11 步，顺序可观测（副作用按此顺序发生），改动需同步 spec。
    ///
    /// 构造前半段先建 `WeakSlot`，等 `Rc<InteractiveModeInner>` 建好后再回填；所有需要在
    /// 构造完成后回访自身的方法（右键粘贴、主题错误显示、主题变更回调）都通过它升级出
    /// 新的 [`InteractiveMode`] 包装层。返回前安装 runtime 的两个回调：
    /// `before_session_invalidate` 在会话失效前重置扩展 UI；`rebind_session` 更新共享的
    /// 设置槽，并异步执行 `rebind_current_session(true)` 后重新应用主题。
    pub fn new(runtime_host: AgentSessionRuntime, options: InteractiveModeOptions) -> Self {
        let runtime_host = Rc::new(runtime_host);
        let session = runtime_host.session();
        let settings_manager = session.settings_manager();
        // 「当前会话的设置管理器」共享槽。
        //
        // TS 的 `getSettingsManager: () => this.settingsManager` 与 mermaid 的
        // `getMode: () => this.settingsManager.getMermaidRenderingMode()` 每次调用都读
        // **当前**会话；而每次会话替换（`/new`、`/resume`）都会创建新的 SettingsManager
        // （main.ts#createRuntime）。mermaid 变换器的 getMode 是 `Send + Sync` 闭包，
        // 不能捕获 `!Send` 的运行时句柄，因此用 `Arc<Mutex<..>>` 槽在 rebind 时跟随会话
        // （同一会话内 `/reload` 是对同一 manager 的原位 reload，捕获的克隆能看到新值）。
        let settings_slot: Arc<Mutex<SettingsManager>> =
            Arc::new(Mutex::new(settings_manager.clone()));

        // (1) runtimeHost + setCapabilityOverrides（构造期就调用一次）
        set_capability_overrides(settings_manager.get_terminal_capability_overrides());

        // (2) tuiMode 归一
        let mut options = options;
        let tui_mode_setting = initial_tui_mode(options.tui_mode, screen_reader, &settings_manager);
        let tui_mode = renderer_tui_mode(tui_mode_setting);
        options.tui_mode = Some(tui_mode_setting);
        let auto_trust_on_reload_cwd = options.auto_trust_on_reload_cwd.clone();
        let initial_theme_setting = options.initial_theme_setting.clone();

        // (3) 运行期回调需要 `Weak`：先建槽，`Rc::new` 之后填入。
        let weak_slot: WeakSlot = Rc::new(RefCell::new(None));

        let on_right_click_paste = create_right_click_paste(&weak_slot);
        let ui = initialize_ui(
            &session,
            &settings_manager,
            &mut options,
            tui_mode,
            on_right_click_paste,
        );
        let (runtime, translator) = initialize_runtime(
            &runtime_host,
            &session,
            &settings_manager,
            &settings_slot,
            &weak_slot,
            &ui,
            initial_theme_setting,
        );
        let inner = Rc::new(RefCell::new(assemble_mode_inner(
            runtime_host,
            ui,
            runtime,
            options,
            auto_trust_on_reload_cwd,
        )));
        *weak_slot.borrow_mut() = Some(Rc::downgrade(&inner));

        let mut mode = InteractiveMode { inner };
        mode.apply_shell_translator(&translator);
        mode.install_runtime_callbacks(&settings_slot);

        mode
    }

    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "AgentSessionRuntime 的回调在 UI LocalSet 上运行，类型是 Arc<dyn Fn()>（无 Send/Sync 约束）；Weak<RefCell<..>> 无法跨线程"
    )]
    fn install_runtime_callbacks(&self, settings_slot: &Arc<Mutex<SettingsManager>>) {
        // (3) runtimeHost 回调：beforeSessionInvalidate / rebindSession。
        {
            let weak = Rc::downgrade(&self.inner);
            self.inner
                .borrow()
                .runtime_host
                .set_before_session_invalidate(Some(Arc::new(move || {
                    let upgraded = weak.upgrade();
                    if let Some(inner) = upgraded {
                        let mut mode = InteractiveMode { inner };
                        mode.reset_cockpit_context();
                        mode.reset_extension_ui();
                    }
                })));
        }
        {
            let weak = Rc::downgrade(&self.inner);
            let rebind_settings = Arc::clone(settings_slot);
            let rebind: RebindSessionFn = Arc::new(move |session: AgentSession| {
                // 会话替换后 TS 的 `this.settingsManager` 指向新会话的 manager；mermaid 的
                // getMode 是 Send+Sync 闭包，不能捕获运行时句柄，因此在这里同步共享槽
                // （在 `applyFromSettings` 之前更新，主题读取也跟随新会话）。
                *lock_settings(&rebind_settings) = session.settings_manager();
                let weak = weak.clone();
                let future: LocalBoxFuture<'static, ()> = Box::pin(async move {
                    let upgraded = weak.upgrade();
                    if let Some(inner) = upgraded {
                        let mut mode = InteractiveMode { inner };
                        mode.rebind_current_session(true).await;
                        mode.apply_theme_from_settings();
                    }
                });
                future
            });
            self.inner
                .borrow()
                .runtime_host
                .set_rebind_session(Some(rebind));
        }
    }
}

fn create_right_click_paste(weak_slot: &WeakSlot) -> Rc<dyn Fn()> {
    let weak_slot = Rc::clone(weak_slot);
    Rc::new(move || {
        let upgraded = weak_slot.borrow().as_ref().and_then(|weak| weak.upgrade());
        let Some(inner) = upgraded else {
            return;
        };
        let mut mode = InteractiveMode { inner };
        tokio::task::spawn_local(async move {
            mode.handle_right_click_paste().await;
        });
    })
}

fn initialize_ui(
    session: &AgentSession,
    settings_manager: &SettingsManager,
    options: &mut InteractiveModeOptions,
    tui_mode: TuiMode,
    on_right_click_paste: Rc<dyn Fn()>,
) -> InitialUi {
    // (4) 渲染器与 UI 引用
    let terminal = options.terminal.take();
    #[cfg(any(unix, windows))]
    let (terminal, native_events) = match terminal {
        Some(terminal) => (Some(terminal), None),
        None => {
            let (terminal, events) = crate::tui_renderer::terminal_events::process_terminal();
            (Some(terminal), Some(events))
        }
    };
    let renderer = create_interactive_tui(InteractiveTuiOptions {
        tui_mode,
        show_hardware_cursor: settings_manager.get_show_hardware_cursor(),
        log_directory: get_agent_dir().to_string_lossy().into_owned(),
        terminal,
        on_right_click_paste: Some(Rc::clone(&on_right_click_paste)),
        fullscreen_copy_on_select: Some(settings_manager.get_fullscreen_copy_on_select()),
        fullscreen_wheel_scroll_lines: Some(settings_manager.get_fullscreen_wheel_scroll_lines()),
    });
    let mut ui = create_interactive_tui_reference(Rc::clone(&renderer));
    #[cfg(any(unix, windows))]
    ui.set_native_events(native_events);
    ui.set_clear_on_shrink(settings_manager.get_clear_on_shrink());

    // (5) 容器树（header / loaded resources / chat 进 document）
    let header_container = new_container();
    let loaded_resources_container = new_container();
    let chat_container = new_container();
    let document_container = new_container();
    for child in [
        &header_container,
        &loaded_resources_container,
        &chat_container,
    ] {
        let handle = shared(child);
        document_container
            .borrow_mut()
            .add_child(boxed_shared(&handle));
    }
    let pending_messages_container = new_container();
    let status_container = new_container();
    let widget_container_above = new_container();
    let widget_container_below = new_container();

    // (6) keybindings + 全局单例注入
    let keybindings = Arc::new(KeybindingsManager::create_default());
    set_keybindings(kiana_tui::keybindings::KeybindingsManager::new(
        kiana_config::keybindings::keybindings().clone(),
        keybindings.get_resolved_bindings(),
    ));

    // (7) 默认编辑器
    let editor_padding_x = settings_manager.get_editor_padding_x();
    let autocomplete_max_visible = settings_manager.get_autocomplete_max_visible();
    let default_editor = Rc::new(RefCell::new(CustomEditor::new(
        EditorTui::from_terminal(renderer.borrow().terminal()),
        get_editor_theme(),
        Arc::clone(&keybindings),
        CustomEditorOptions {
            padding_x: Some(editor_padding_x),
            autocomplete_max_visible: Some(autocomplete_max_visible),
            embed_working_status: true,
        },
    )));
    let editor_container = new_container();
    {
        let paste = settings_manager.get_paste_settings();
        let mut editor = default_editor.borrow_mut();
        editor.set_paste_collapse_config(PasteCollapseConfig {
            enabled: paste.enabled,
            max_lines: i64::try_from(paste.max_lines).unwrap_or(i64::MAX),
            max_chars: u64::try_from(i64::try_from(paste.max_chars).unwrap_or(i64::MAX))
                .expect("validated paste limit is positive"),
        });
        editor.set_paste_store(Some(Rc::new(PasteStore::new(
            settings_manager.agent_dir().join("paste-cache"),
        ))));
    }
    let (editor_proxy, editor_address) = DefaultEditorProxy::new(Rc::clone(&default_editor));
    editor_container.borrow_mut().add_child(editor_proxy);
    let editor = ActiveEditor::Default {
        handle: Rc::clone(&default_editor),
        address: editor_address,
    };

    let (footer, footer_container, footer_data_provider) = create_footer(session);
    InitialUi {
        renderer,
        ui,
        header_container,
        loaded_resources_container,
        chat_container,
        document_container,
        pending_messages_container,
        status_container,
        widget_container_above,
        widget_container_below,
        keybindings,
        default_editor,
        editor_container,
        editor,
        footer,
        footer_container,
        footer_data_provider,
        on_right_click_paste,
    }
}

fn create_footer(
    session: &AgentSession,
) -> (
    Rc<RefCell<FooterComponent>>,
    Rc<RefCell<Container>>,
    Arc<FooterDataProvider>,
) {
    // (8) footer
    let cwd = session.session_manager().get_cwd().to_string();
    let footer_data_provider = Arc::new(FooterDataProvider::new(cwd));
    let footer = Rc::new(RefCell::new(FooterComponent::new(
        session.clone(),
        Arc::clone(&footer_data_provider) as Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>,
    )));
    footer
        .borrow_mut()
        .set_auto_compact_enabled(session.auto_compaction_enabled());
    let footer_container = new_container();
    let footer_shared = shared(&footer);
    footer_container
        .borrow_mut()
        .add_child(boxed_shared(&footer_shared));
    (footer, footer_container, footer_data_provider)
}

fn initialize_runtime(
    runtime_host: &Rc<AgentSessionRuntime>,
    session: &AgentSession,
    settings_manager: &SettingsManager,
    settings_slot: &Arc<Mutex<SettingsManager>>,
    weak_slot: &WeakSlot,
    ui: &InitialUi,
    initial_theme_setting: Option<String>,
) -> (InitialRuntime, Translator) {
    // (9) 显示设置
    let hide_thinking_block = settings_manager.get_hide_thinking_block();
    let output_pad = usize::try_from(settings_manager.get_output_pad()).unwrap_or(0);

    // (10) 注册资源加载器里的主题
    commands::theme::register_session_themes(session);

    // (11) 主题控制器（TS 在构造器最后一步创建）
    let theme_controller = {
        let controller_settings = Arc::clone(settings_slot);
        let error_slot = Rc::clone(weak_slot);
        let changed_slot = Rc::clone(weak_slot);
        let mut host = RendererThemeHost::new(ui.ui.clone());
        InteractiveThemeController::new(
            &mut host,
            ThemeControllerOptions {
                get_theme_setting: Box::new(move || {
                    lock_settings(&controller_settings).get_theme_setting()
                }),
                show_error: Box::new(move |message| {
                    let upgraded = error_slot.borrow().as_ref().and_then(|weak| weak.upgrade());
                    if let Some(inner) = upgraded {
                        InteractiveMode { inner }.show_error(message);
                    }
                }),
                on_changed: Box::new(move || {
                    let upgraded = changed_slot
                        .borrow()
                        .as_ref()
                        .and_then(|weak| weak.upgrade());
                    if let Some(inner) = upgraded {
                        InteractiveMode { inner }.update_editor_border_color();
                    }
                }),
                initial_theme_setting,
            },
        )
    };

    // 程序状态报告器（OSC 7501）。
    //
    // TS：`getTerminal: () => this.ui.terminal`、`getSessionName: () => this.sessionManager.getSessionName()`。
    // `getTerminal` 直接持有渲染器句柄（`switchTuiMode` 是原地替换，句柄不变）。
    // `getSessionName` 直接共享 `Rc<AgentSessionRuntime>`：`report()` 可以在任意调用栈
    // 里执行（本移植里常常写成 `self.inner.borrow_mut().program_status.handle_event(..)`），
    // 若经 `inner` 或 `try_borrow` 读会话名，事件驱动的上报会静默丢掉会话名（TS 是普通
    // 属性读取，永远能取到）。`runtime_host.session()` 只短暂锁内部 state，与 TS 等价。
    let program_status = {
        let renderer_for_status = Rc::clone(&ui.renderer);
        let get_terminal: GetTerminal = Box::new(move || renderer_for_status.borrow().terminal());
        let runtime_for_status = Rc::clone(runtime_host);
        let get_session_name: GetSessionName = Box::new(move || {
            runtime_for_status
                .session()
                .session_manager()
                .get_session_name()
        });
        ProgramStatusReporter::new(get_terminal, get_session_name)
    };

    // Mermaid transformer：getMode 每次读取当前会话的设置（TS 捕获 this.settingsManager）。
    let mermaid_settings = Arc::clone(settings_slot);
    let mermaid_markdown_transformer =
        create_mermaid_markdown_transformer(MermaidTransformerOptions {
            get_mode: Box::new(move || {
                lock_settings(&mermaid_settings).get_mermaid_rendering_mode()
            }),
            theme: Some(Arc::new(GlobalMermaidTheme)),
        });

    let locale = settings_manager.get_ui_locale();
    let user_dir = kiana_core::config::get_agent_dir().join("locales");
    let render_core_host =
        render_core_host::RenderCoreHost::from_env().with_locale(&locale, user_dir);
    let translator = render_core_host.translator();
    let transcript_translator = Rc::new(RefCell::new(translator.clone()));
    let composer_ready = Rc::new(Cell::new(false));
    let composer_container = new_container();
    composer_container
        .borrow_mut()
        .add_child(boxed_shared(&shared(&ui.editor_container)));
    composer_container
        .borrow_mut()
        .add_child(Box::new(composer::ComposerHints::new(
            Rc::clone(&ui.editor_container),
            Rc::clone(runtime_host),
            Rc::clone(&transcript_translator),
            Rc::clone(&composer_ready),
        )));
    let default_hidden_thinking_label = translator.t("shell.thinking", &[]);

    (
        InitialRuntime {
            hide_thinking_block,
            output_pad,
            theme_controller,
            program_status,
            mermaid_markdown_transformer,
            render_core_host,
            transcript_translator,
            composer_ready,
            composer_container,
            default_hidden_thinking_label,
        },
        translator,
    )
}

fn assemble_mode_inner(
    runtime_host: Rc<AgentSessionRuntime>,
    ui: InitialUi,
    runtime: InitialRuntime,
    options: InteractiveModeOptions,
    auto_trust_on_reload_cwd: Option<String>,
) -> InteractiveModeInner {
    let terminal = ui.renderer.borrow().terminal();
    InteractiveModeInner {
        runtime_host,
        terminal,
        renderer: ui.renderer,
        ui: ui.ui,
        main_screen_render_state: None,
        loaded_resources_container: ui.loaded_resources_container,
        chat_container: ui.chat_container,
        document_container: ui.document_container,
        transcript_scroll_view: None,
        fullscreen_layout_root: None,
        pending_messages_container: ui.pending_messages_container,
        status_container: ui.status_container,
        widget_container_above: ui.widget_container_above,
        widget_container_below: ui.widget_container_below,
        todo_panel: None,
        todo_dialog: std::rc::Weak::new(),
        workbench_ui: workbench_runtime::WorkbenchUiState::default(),
        editor_container: ui.editor_container,
        composer_container: runtime.composer_container,
        composer_ready: runtime.composer_ready,
        footer_container: ui.footer_container,
        header_container: ui.header_container,
        default_editor: ui.default_editor,
        editor: ui.editor,
        editor_component_factory: None,
        autocomplete_provider: None,
        autocomplete_provider_wrappers: Vec::new(),
        fd_path: None,
        active_selector_token: None,
        active_selector_dispose: None,
        footer: ui.footer,
        status_line: Default::default(),
        footer_data_provider: ui.footer_data_provider,
        keybindings: ui.keybindings,
        version: VERSION.to_string(),
        is_initialized: false,
        on_input_callback: None,
        pending_user_inputs: Vec::new(),
        active_status_indicator: None,
        active_working_indicator_embedded: false,
        idle_status: IdleStatus::new(),
        working_message: None,
        working_visible: true,
        working_indicator_options: None,
        default_working_message: "Working".to_string(),
        default_hidden_thinking_label: runtime.default_hidden_thinking_label.clone(),
        hidden_thinking_label: runtime.default_hidden_thinking_label,
        transcript_translator: runtime.transcript_translator,
        empty_state_visible: Rc::new(Cell::new(false)),
        last_sigint_time: 0.0,
        last_escape_time: None,
        side_ui: None,
        changelog_markdown: None,
        startup_notices_shown: false,
        anthropic_subscription_warning_shown: false,
        last_status_spacer: None,
        last_status_text: None,
        last_status_message: String::new(),
        managed_tool_status_started: false,
        streaming_component: None,
        entries_rendered_by_boundary_compaction: IndexSet::new(),
        streaming_message: None,
        pending_tools: IndexMap::new(),
        tool_output_expanded: false,
        hide_thinking_block: runtime.hide_thinking_block,
        output_pad: runtime.output_pad,
        mermaid_markdown_transformer: runtime.mermaid_markdown_transformer,
        skill_commands: IndexMap::new(),
        unsubscribe: None,
        event_task: None,
        diff_task_cancel: None,
        signal_cleanup_handlers: Vec::new(),
        suspend_cleanup: None,
        is_bash_mode: false,
        bash_component: None,
        pending_bash_components: Vec::new(),
        auto_compaction_escape_handler: None,
        retry_escape_handler: None,
        compaction_queued_messages: Vec::new(),
        shutdown_requested: false,
        is_shutting_down: false,
        last_exit: None,
        exit_notify: tokio_util::sync::CancellationToken::new(),
        program_status: runtime.program_status,
        bug_report_hint_shown: false,
        install_change_warning_shown: false,
        extension_dialogs: Vec::new(),
        render_core_host: runtime.render_core_host,
        extension_terminal_input_subscriptions: Vec::new(),
        extension_widgets_above: IndexMap::new(),
        extension_widgets_below: IndexMap::new(),
        custom_footer: None,
        built_in_header: None,
        custom_header: None,
        options,
        on_right_click_paste: ui.on_right_click_paste,
        auto_trust_on_reload_cwd,
        theme_controller: Some(runtime.theme_controller),
        branch_change_unsubscribe: None,
    }
}

#[cfg(test)]
#[test]
fn initial_tui_mode_prefers_explicit_then_screen_reader_then_settings() {
    use kiana_config::settings::Settings;

    let settings = SettingsManager::in_memory(Settings {
        tui_mode: Some(SettingsTuiMode::Fullscreen),
        ..Settings::default()
    });
    assert_eq!(
        initial_tui_mode(
            Some(SettingsTuiMode::Fullscreen),
            || panic!("explicit mode must take priority over the screen reader"),
            &settings,
        ),
        SettingsTuiMode::Fullscreen
    );
    assert_eq!(
        initial_tui_mode(None, || true, &settings),
        SettingsTuiMode::Regular
    );
    assert_eq!(
        initial_tui_mode(None, || false, &settings),
        SettingsTuiMode::Fullscreen
    );
}
