//! 交互渲染器的挂载、切换、终端标题和关停。

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use kiana_config::settings::{FullscreenExitOutput, SettingsManager};
use kiana_core::config::{APP_TITLE, get_agent_dir};
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::terminal_colors::{ProgramStatus as TerminalProgramStatus, Terminal};
use kiana_tui::tui::{Component, TuiMode, TuiStopOptions};

use crate::tui_renderer::{InteractiveRenderer, InteractiveTuiOptions, SharedComponentProxy};

use super::lifecycle::TerminalRecovery;
use super::{
    InteractiveMode, create_interactive_tui, path_basename, screen_reader, settings_tui_mode,
    shared,
};

#[path = "cockpit_overlay.rs"]
mod cockpit_overlay;
#[path = "cockpit_surfaces.rs"]
pub(super) mod cockpit_surfaces;

/// `Rc<RefCell<Box<dyn Terminal>>>` 的 `Terminal` 适配（转发全部调用）。
struct SharedTerminal {
    terminal: Rc<RefCell<Box<dyn Terminal>>>,
    owns_process_terminal: bool,
    recovery: Option<TerminalRecovery>,
}

impl SharedTerminal {
    fn shared(terminal: Rc<RefCell<Box<dyn Terminal>>>) -> Self {
        Self {
            terminal,
            owns_process_terminal: false,
            recovery: None,
        }
    }

    fn disarm_recovery(&mut self) {
        if let Some(recovery) = self.recovery.take() {
            recovery.disarm();
        }
    }
}

pub(crate) fn fallback_process_terminal() -> Box<dyn Terminal> {
    Box::new(SharedTerminal {
        terminal: Rc::new(RefCell::new(Box::new(
            kiana_tui::terminal::ProcessTerminal::new(),
        ))),
        owns_process_terminal: true,
        recovery: None,
    })
}

impl Terminal for SharedTerminal {
    fn start(&mut self, on_input: Box<dyn FnMut(&str)>, on_resize: Box<dyn FnMut()>) {
        if self.owns_process_terminal && self.recovery.is_none() {
            self.recovery = TerminalRecovery::arm();
        }
        self.terminal.borrow_mut().start(on_input, on_resize);
    }

    fn stop(&mut self) {
        self.terminal.borrow_mut().stop();
        self.disarm_recovery();
    }

    fn restore_on_exit(&mut self, before: &str, after: &str) {
        self.terminal.borrow_mut().restore_on_exit(before, after);
        self.disarm_recovery();
    }

    fn poll_input(&mut self) -> bool {
        self.terminal.borrow_mut().poll_input()
    }

    fn poll_timers(&mut self, now: std::time::Instant) {
        self.terminal.borrow_mut().poll_timers(now);
    }

    fn poll_resize(&mut self) {
        self.terminal.borrow_mut().poll_resize();
    }

    fn drain_input(
        &mut self,
        max_ms: u64,
        idle_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + 'static>> {
        self.terminal.borrow_mut().drain_input(max_ms, idle_ms)
    }

    fn write(&mut self, data: &str) {
        self.terminal.borrow_mut().write(data);
    }

    fn columns(&self) -> usize {
        self.terminal.borrow().columns()
    }

    fn rows(&self) -> usize {
        self.terminal.borrow().rows()
    }

    fn kitty_protocol_active(&self) -> bool {
        self.terminal.borrow().kitty_protocol_active()
    }

    fn move_by(&mut self, lines: isize) {
        self.terminal.borrow_mut().move_by(lines);
    }

    fn hide_cursor(&mut self) {
        self.terminal.borrow_mut().hide_cursor();
    }

    fn show_cursor(&mut self) {
        self.terminal.borrow_mut().show_cursor();
    }

    fn clear_line(&mut self) {
        self.terminal.borrow_mut().clear_line();
    }

    fn clear_from_cursor(&mut self) {
        self.terminal.borrow_mut().clear_from_cursor();
    }

    fn clear_screen(&mut self) {
        self.terminal.borrow_mut().clear_screen();
    }

    fn set_title(&mut self, title: &str) {
        self.terminal.borrow_mut().set_title(title);
    }

    fn set_progress(&mut self, active: bool) {
        self.terminal.borrow_mut().set_progress(active);
    }

    fn set_program_status(&mut self, status: &TerminalProgramStatus) {
        self.terminal.borrow_mut().set_program_status(status);
    }

    fn notify(&mut self, title: &str, body: &str) {
        self.terminal.borrow_mut().notify(title, body);
    }
}

/// 把共享容器挂到渲染器的顶层子项列表（`mountInteractiveTui` / `switchTuiMode`）。
///
/// 不能走 `Tui::add_child`：全屏渲染器会把每个子项再包成
/// `SharedHandle(OwnedComponent(..))`，而 [`SharedComponentProxy`] 只实现
/// `for_each_container_child`（不实现 `container_children`），`OwnedComponent` 的默认
/// `for_each_container_child` 在 `container_children()` 处就断了，导致
/// `focus_target_of_address` 找不到容器里的编辑器（`setFocus(editor)` 失效、键盘输入丢失）。
/// TS 的顶层子项就是组件引用；直接写入两种渲染器的 `TuiBase.children` 才能保留引用语义
/// （与 `TuiAltScreen::add_child_shared` 等价，但子项仍是本文件的代理类型，
/// `switchTuiMode` 的 `takeChildren`/重新挂载不会叠加第二层包装）。
fn mount_interactive_child(renderer: &mut InteractiveRenderer, component: Box<dyn Component>) {
    match renderer {
        InteractiveRenderer::Regular(main_screen) => main_screen.base_mut().add_child(component),
        InteractiveRenderer::Fullscreen(fullscreen) => fullscreen.base_mut().add_child(component),
    }
}

impl InteractiveMode {
    pub(in crate::interactive_mode) fn persist_cockpit_screen_config(&mut self, mode: TuiMode) {
        self.settings_manager()
            .set_tui_mode(settings_tui_mode(mode));
        self.cockpit_screen_configured(mode);
    }

    /// `mountInteractiveTui(tui, components)`。
    ///
    /// 按屏幕顺序挂七个顶层容器：document、pending messages、status、widgets above、
    /// editor、widgets below、footer。全屏（viewport）渲染器还要求
    /// `fullscreen_layout_root` 已由 `init()` 构建，否则 `expect` panic。
    pub(crate) fn mount_interactive_tui(&mut self) {
        let renderer = Rc::clone(&self.inner.borrow().renderer);
        let pulse = self.cockpit_pulse_component();
        let components: Vec<SharedComponent> = {
            let inner = self.inner.borrow();
            // Updating a row already in native scrollback would force a history replay.
            let mut children = vec![shared(&inner.document_container), pulse];
            let linear = screen_reader();
            if linear {
                children.push(shared(&inner.footer_container));
            }
            children.extend([
                shared(&inner.pending_messages_container),
                shared(&inner.status_container),
                shared(&inner.widget_container_above),
                shared(&inner.composer_container),
                shared(&inner.widget_container_below),
            ]);
            if !linear {
                children.push(shared(&inner.footer_container));
            }
            children
        };
        let root = self.inner.borrow().fullscreen_layout_root.clone();
        let mut tui = renderer.borrow_mut();
        for component in components {
            mount_interactive_child(&mut tui, Box::new(SharedComponentProxy::new(component)));
        }
        if tui.is_viewport_tui() {
            let root = root.expect("Fullscreen layout is not initialized");
            tui.set_layout_root(Some(Box::new(SharedComponentProxy::new(root))));
        }
    }

    /// `stopInteractiveTui(fullscreenExitOutput)`。
    ///
    /// 全屏 + [`FullscreenExitOutput::Transcript`]：先逐个 `hide_overlay`（每次重新检查，
    /// 直到没有 overlay 条目），再切回主屏（不启动渲染器），最后 `render_now` 把最终画面
    /// 刷到主屏，让退出后终端里留下会话记录。其余情况不切模式，以
    /// `preserve_screen = 是否仍处于全屏` 调用 `ui.stop()`：全屏时按 `preserve_screen`
    /// 语义把渲染输出留给终端，主屏时把光标移到已渲染内容之后。
    pub(crate) fn stop_interactive_tui(&mut self, fullscreen_exit_output: FullscreenExitOutput) {
        self.stop_cockpit_screen();
        let renderer = Rc::clone(&self.inner.borrow().renderer);
        let is_fullscreen = renderer.borrow().mode() == TuiMode::Fullscreen;
        if is_fullscreen && fullscreen_exit_output == FullscreenExitOutput::Transcript {
            loop {
                let has_entries = renderer.borrow().has_overlay_entries();
                if !has_entries {
                    break;
                }
                renderer.borrow_mut().hide_overlay();
            }
            self.switch_tui_mode(TuiMode::Regular, false, false);
            renderer.borrow_mut().render_now(false);
        }
        let preserve_screen = renderer.borrow().mode() == TuiMode::Fullscreen;
        self.inner
            .borrow_mut()
            .ui
            .stop(TuiStopOptions { preserve_screen });
    }

    /// `switchTuiMode(mode, restoreProgress = true, startRenderer = true)`。
    ///
    /// 目标模式与当前相同时直接返回 `true`；旧渲染器仍有 overlay 条目时返回 `false` 且
    /// 不做任何改动（调用方据此提示需要先关闭 overlay）。
    ///
    /// 切换过程：先解析旧渲染器的焦点组件地址（必须在 `take_children()` 之前，regular
    /// 渲染器的焦点是按路径保存的），取出子项/终端/光标设置/`on_debug`/主屏渲染状态，
    /// 停掉并清空旧渲染器；然后用同一个终端建新渲染器，重新挂载同一批组件并恢复焦点。
    /// `start_renderer` 为真时还会启动新渲染器、重绑主题与扩展终端输入监听，并按
    /// `restore_progress` 决定是否恢复终端进度指示。目标渲染器是全屏而
    /// `fullscreen_layout_root` 为 `None` 时 `expect` panic。
    pub(crate) fn switch_tui_mode(
        &mut self,
        mode: TuiMode,
        restore_progress: bool,
        start_renderer: bool,
    ) -> bool {
        let renderer = Rc::clone(&self.inner.borrow().renderer);
        if mode == renderer.borrow().mode() {
            return true;
        }
        if renderer.borrow().has_overlay_entries() {
            return false;
        }

        let settings_manager = self.settings_manager();
        let (
            components,
            focus_address,
            terminal,
            show_hardware_cursor,
            clear_on_shrink,
            on_debug,
            main_state,
        ) = {
            let mut previous = renderer.borrow_mut();
            // TS：`const focus = previousUi.getFocusedComponent()`——保存的是**组件引用**，
            // 而不是渲染器里的位置。Rust 的 [`FocusTarget`] 是挂载树里的位置，跨渲染器
            // 没有意义（全屏的 `LayoutRoot { path }` 在主屏里解析不到，输入会被静默丢弃）。
            // 因此先解析出组件地址，挂载到新渲染器后按地址重新定位焦点。
            //
            // 必须在 `take_children()` 之前解析：regular 渲染器的焦点是 `Path`，子项被
            // 取出后就无法再沿路径找到组件。
            let focus_address = previous
                .focused_component_identity()
                .map(|identity| identity.address);
            let components = previous.take_children();
            let terminal = previous.terminal();
            let show_hardware_cursor = previous.get_show_hardware_cursor();
            let clear_on_shrink = previous.get_clear_on_shrink();
            let on_debug = previous.take_on_debug();
            let main_state = previous.capture_render_state();
            previous.stop(TuiStopOptions {
                preserve_screen: true,
            });
            previous.set_focus(None);
            previous.clear();
            if previous.is_viewport_tui() {
                previous.set_layout_root(None);
            }
            (
                components,
                focus_address,
                terminal,
                show_hardware_cursor,
                clear_on_shrink,
                on_debug,
                main_state,
            )
        };
        if main_state.is_some() {
            // TS：`if (previousUi instanceof TuiMainScreen) this.mainScreenRenderState = ...`
            self.inner.borrow_mut().main_screen_render_state = main_state;
        }
        // 回到主屏时恢复**进入全屏前**保存的那一帧状态（TS 读字段而不是局部变量：
        // 全屏渲染器的 `captureRenderState()` 是 `undefined`，局部变量在回程方向为空）。
        let saved_main_state = self.inner.borrow().main_screen_render_state.clone();

        let next = create_interactive_tui(InteractiveTuiOptions {
            tui_mode: mode,
            show_hardware_cursor,
            log_directory: get_agent_dir().to_string_lossy().into_owned(),
            terminal: Some(Box::new(SharedTerminal::shared(Rc::clone(&terminal)))),
            on_right_click_paste: Some(Rc::clone(&self.inner.borrow().on_right_click_paste)),
            fullscreen_copy_on_select: Some(settings_manager.get_fullscreen_copy_on_select()),
            fullscreen_wheel_scroll_lines: Some(
                settings_manager.get_fullscreen_wheel_scroll_lines(),
            ),
        });
        let next_value = Rc::try_unwrap(next)
            .ok()
            .expect("new renderer is uniquely owned")
            .into_inner();
        {
            let mut slot = renderer.borrow_mut();
            *slot = next_value;
            slot.set_clear_on_shrink(clear_on_shrink);
            slot.set_on_debug(on_debug);
            // TS：`if (nextUi instanceof TuiMainScreen && this.mainScreenRenderState)`。
            if matches!(*slot, InteractiveRenderer::Regular(_))
                && let Some(state) = saved_main_state
            {
                slot.restore_render_state(state);
            }
            for component in components {
                mount_interactive_child(&mut slot, component);
            }
            if slot.is_viewport_tui() {
                let root = self
                    .inner
                    .borrow()
                    .fullscreen_layout_root
                    .clone()
                    .expect("Fullscreen layout is not initialized");
                slot.set_layout_root(Some(Box::new(SharedComponentProxy::new(root))));
            }
            slot.invalidate();
            // TS：`nextUi.setFocus(focus)`。按组件地址在新挂载树里解析焦点目标；组件
            // 已脱离挂载树时 `focus_target_of_address` 返回 `None`，等价于无法再按引用
            // 聚焦（TS 里该引用仍会收到输入，是 Rust 焦点模型已文档化的差异）。
            let focus = focus_address.and_then(|address| slot.focus_target_of_address(address));
            slot.set_focus(focus);
        }
        self.inner.borrow_mut().options.tui_mode = Some(settings_tui_mode(mode));
        if !start_renderer {
            return true;
        }
        self.start_switched_renderer(&renderer, &terminal, &settings_manager, restore_progress);
        true
    }

    fn start_switched_renderer(
        &mut self,
        renderer: &RefCell<InteractiveRenderer>,
        terminal: &RefCell<Box<dyn Terminal>>,
        settings_manager: &SettingsManager,
        restore_progress: bool,
    ) {
        renderer.borrow_mut().start();
        self.rebind_theme_tui();
        self.bind_cockpit_shortcuts();
        self.rebind_extension_terminal_input_listeners();
        self.request_render();
        if restore_progress
            && settings_manager.get_show_terminal_progress()
            && (self.session().is_streaming() || self.session().is_compacting())
        {
            terminal.borrow_mut().set_progress(true);
        }
    }

    /// `updateTerminalTitle()`。
    pub(crate) fn update_terminal_title(&mut self) {
        let settings = self.settings_manager();
        let title_settings = settings.get_terminal_title_settings();
        if !title_settings.enabled {
            return;
        }
        let manager = self.session_manager();
        let cwd = manager.get_cwd();
        let cwd_basename = path_basename(cwd);
        let custom_template = settings
            .get_settings()
            .terminal_title
            .and_then(|settings| settings.template);
        let title = if let Some(template) = custom_template {
            let model = self.session().model();
            let title = crate::components::status_line_setup::expand_title(
                &template,
                APP_TITLE,
                model.as_ref().map_or("unknown", |model| model.id.as_str()),
                cwd,
            );
            kiana_session::panel_commands::sanitize_status_text(&title)
        } else {
            match manager.get_session_name().filter(|name| !name.is_empty()) {
                Some(name) => format!("{APP_TITLE} - {name} - {cwd_basename}"),
                None => format!("{APP_TITLE} - {cwd_basename}"),
            }
        };
        self.inner
            .borrow_mut()
            .ui
            .terminal()
            .borrow_mut()
            .set_title(&title);
    }

    /// `stop(fullscreenExitOutput = settingsManager.getFullscreenExitOutput())`。
    pub fn stop(&mut self) {
        let output = self.settings_manager().get_fullscreen_exit_output();
        self.stop_with(output);
    }

    /// 指定 `fullscreenExitOutput` 的 `stop()`。
    ///
    /// 顺序：释放活动选择器 → 关闭终端进度 → 清状态指示器 → 关闭主题自动同步 →
    /// 移除扩展终端输入监听 → `dispose` footer（no-op）与 footer data provider
    /// （停止刷新计时器与 git watcher）→ 退订会话事件 → 停止 TUI（仅当 `is_initialized`，随后把
    /// 它置回 `false`）→ 注销信号处理器。关停期间由生命周期逻辑在清理完成后注销。
    pub fn stop_with(&mut self, fullscreen_exit_output: FullscreenExitOutput) {
        self.close_workbench();
        self.dispose_active_selector();
        self.inner.borrow_mut().status_line.cancel();
        if self.settings_manager().get_show_terminal_progress() {
            self.inner
                .borrow()
                .ui
                .terminal()
                .borrow_mut()
                .set_progress(false);
        }
        self.stop_ui_activity();
        if self.inner.borrow().is_initialized {
            self.stop_interactive_tui(fullscreen_exit_output);
            self.inner.borrow_mut().is_initialized = false;
        }
        // #5724：关停期间必须保持信号处理器注册（TS 的 `stop()` 从不移除它们；
        // signal-exit 会在同一 dispatch 内重发 SIGTERM/SIGHUP）。
        if !self.inner.borrow().is_shutting_down {
            self.unregister_signal_handlers();
        }
    }

    pub(crate) fn stop_without_terminal_output(&mut self) {
        self.close_workbench();
        self.dispose_active_selector();
        self.inner.borrow_mut().status_line.cancel();
        self.stop_ui_activity();
        self.inner.borrow_mut().is_initialized = false;
    }

    pub(crate) fn stop_after_crash(&mut self) {
        let mut ui = self.inner.borrow().ui.clone();
        if !ui.try_stop(TuiStopOptions::default()) {
            super::lifecycle::restore_terminal_after_panic();
        }
        self.stop_without_terminal_output();
    }

    fn stop_ui_activity(&mut self) {
        self.clear_status_indicator(None);
        self.disable_theme_auto_sync();
        self.clear_extension_terminal_input_listeners();
        let footer = Rc::clone(&self.inner.borrow().footer);
        footer.borrow_mut().dispose();
        self.inner.borrow().footer_data_provider.dispose();
        if let Some(task) = self.inner.borrow_mut().event_task.take()
            && tokio::task::try_id() != Some(task.id())
        {
            task.abort();
        }
        if let Some(cancel) = self.inner.borrow_mut().diff_task_cancel.take() {
            cancel.cancel();
        }
        let unsubscribe = self.inner.borrow_mut().unsubscribe.take();
        if let Some(unsubscribe) = unsubscribe {
            unsubscribe();
        }
    }
}
