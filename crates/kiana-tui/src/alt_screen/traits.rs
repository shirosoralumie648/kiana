//! 实现备用屏的组件、TUI 与视口接口，以及终端生命周期钩子。
//! 宿主通过这些接口驱动备用屏，构造入口安装终端停止和退出恢复钩子。

use super::mouse_capture::mouse_capture_sequence;
use super::*;

// ---------------------------------------------------------------------------
// 生命周期钩子
// ---------------------------------------------------------------------------

/// 退出恢复/停止前置钩子（TS 的 `beforeTerminalStop` / `getExitRestore*` 覆写点）。
///
/// 只能访问共享状态与终端（钩子被 `TuiBase::stop` 在 `&mut self` 借用期间调用，不能再借用
/// 宿主）。`afterTerminalStop` 的文档渲染需要 `&mut self`，由 [`Tui::stop`] 在
/// [`TuiBase::stop`] 返回后执行。
pub(super) struct AltScreenHooks {
    pub(super) state: Rc<RefCell<AltState>>,
    pub(super) terminal: Rc<RefCell<Box<dyn crate::terminal_colors::Terminal>>>,
}

impl TuiLifecycleHooks for AltScreenHooks {
    fn before_terminal_stop(&mut self, _options: TuiStopOptions) {
        let mut state = self.state.borrow_mut();
        // `closeSearch()`：隐藏 overlay（handle 的 hide 会自行处理焦点/光标）。
        if let Some(mut search) = state.active_search.take()
            && let Some(mut overlay) = search.overlay.take()
        {
            overlay.hide();
        }
        // 停止所有计时器/手势并清空 flash；钩子持有 `&mut AltState`，此时不能再借用宿主，
        // 因此只改共享状态。
        state.stop_selection_auto_scroll();
        state.selection_press_active = false;
        state.stop_scrollbar_hover();
        state.stop_scrollbar_drag();
        state.clear_component_mouse_gesture();
        state.flashes.borrow_mut().dispose();
        if !state.alt_screen_active {
            // 没进过备用屏：不写任何序列（光标/终端由 TuiBase::stop 负责恢复）。
            return;
        }
        // Kitty 图片按 id 删除；这里清掉全部已上传图片。iTerm2/其它协议不需要。
        let deletion = if state.image_protocol == Some(ImageProtocol::Kitty) {
            delete_all_kitty_images()
        } else {
            String::new()
        };
        let mouse = if state.mouse_enabled {
            DISABLE_MOUSE
        } else {
            ""
        };
        // 删除图片、关闭鼠标上报、恢复自动换行在同一个同步输出块（`?2026h` … `?2026l`）里发出；
        // 备用屏本身留给 `afterTerminalStop` / 退出恢复序列。
        self.terminal.borrow_mut().write(&format!(
            "{BEGIN_SYNCHRONIZED_OUTPUT}{deletion}{mouse}{ENABLE_AUTOWRAP}{END_SYNCHRONIZED_OUTPUT}"
        ));
        state.uploaded_kitty_images.clear();
    }

    /// 退出恢复的第一段：关闭同步输出、关闭鼠标上报、恢复自动换行，再拼上 `TuiBase`
    /// 的默认恢复前缀。未进入备用屏时原样返回。
    fn exit_restore_prefix(&mut self, base: &str) -> String {
        let state = self.state.borrow();
        if !state.alt_screen_active {
            return base.to_string();
        }
        let mouse = if state.mouse_enabled {
            DISABLE_MOUSE
        } else {
            ""
        };
        format!("{END_SYNCHRONIZED_OUTPUT}{mouse}{ENABLE_AUTOWRAP}{base}")
    }

    /// 退出恢复的最后一段：离开备用屏并显示光标。未进入备用屏时原样返回。
    fn exit_restore_suffix(&mut self, base: &str) -> String {
        let state = self.state.borrow();
        let suffix = if state.alt_screen_active {
            format!("{EXIT_ALT_SCREEN}\x1b[?25h")
        } else {
            String::new()
        };
        format!("{base}{suffix}")
    }
}

impl TuiAltScreen {
    /// `beforeTerminalStart()`（顺序见 `docs/wiki/reference/spec/tui-core.md` §2.13.4）。
    fn before_terminal_start_alt(&mut self) {
        {
            // 进入备用屏前清掉所有瞬态手势、计时器与 flash 条目，再标记活动状态并快照
            // 当前图片协议。
            let mut state = self.state.borrow_mut();
            state.stop_selection_auto_scroll();
            state.selection_press_active = false;
            state.stop_scrollbar_hover();
            state.stop_scrollbar_drag();
            state.flashes.borrow_mut().dispose();
            state.alt_screen_active = true;
            let capabilities = get_capabilities();
            state.image_protocol = capabilities.images;
            state.uploaded_kitty_images.clear();
            // iTerm2 协议下进入备用屏时临时关闭 images 能力并让所有组件失效；原能力在
            // `after_terminal_stop_alt` 里恢复。
            if capabilities.images == Some(ImageProtocol::Iterm2) {
                state.saved_capabilities = Some(capabilities);
                set_capabilities(TerminalCapabilities {
                    images: None,
                    ..capabilities
                });
                self.base.invalidate_all();
            }
            state.last_document = Vec::new();
            state.selection_anchor = None;
            state.selection_focus = None;
            state.selection_granularity = SelectionGranularity::Character;
            state.selection_initial_range = None;
            state.last_click = None;
            state.pressed_url = None;
            state.selection_dragged = false;
            state.clear_component_mouse_gesture();
            state.last_component_click = None;
        }
        self.reset_render_state_alt();

        let mouse = if self.mouse_enabled() {
            mouse_capture_sequence()
        } else {
            ""
        };
        // 一次写出：进入备用屏 → 关闭自动换行 → 开启鼠标上报（可选）→ 清屏 → 光标归位
        // → 隐藏硬件光标。
        self.terminal_write(&format!(
            "{ENTER_ALT_SCREEN}{DISABLE_AUTOWRAP}{mouse}\x1b[2J\x1b[H\x1b[?25l"
        ));
    }

    /// `afterTerminalStop(options)`（在 `TuiBase::stop` 返回后由 [`Tui::stop`] 调用）。
    ///
    /// `preserve_screen` 为真时只离开备用屏、显示光标；否则把文档重新渲染成普通行写在
    /// 主屏上（退出后仍能看到最后一屏内容），并记录到 `last_document`。
    fn after_terminal_stop_alt(&mut self, options: TuiStopOptions) {
        if !self.state.borrow().alt_screen_active {
            return;
        }
        // 先落标志：表示已退出备用屏，后续基于 `alt_screen_active` 的检查都会走非活动分支。
        self.state.borrow_mut().alt_screen_active = false;
        if options.preserve_screen {
            self.terminal_write(&format!(
                "{BEGIN_SYNCHRONIZED_OUTPUT}{EXIT_ALT_SCREEN}\x1b[?25h{END_SYNCHRONIZED_OUTPUT}"
            ));
        } else {
            // Leave the alternate screen before running component code for the final document.
            self.terminal_write(EXIT_ALT_SCREEN);
            // 重新渲染一份"普通行"文档：解析伪光标、去掉光标标记与 OSC 133 前缀、做行重置，
            // 再把非图片行截断到终端宽度（图片行原样保留）。
            let width = self.terminal_columns().max(1);
            let rendered = self.render(width);
            let document_lines: Vec<String> = self
                .base
                .resolve_fake_cursors(rendered)
                .into_iter()
                .map(|line| strip_osc133_zone_prefix(&line))
                .collect();
            let document_lines: Vec<String> = document_lines
                .into_iter()
                .map(|line| line.replace(CURSOR_MARKER, ""))
                .collect();
            let last_document: Vec<String> = self
                .base
                .apply_line_resets(document_lines)
                .into_iter()
                .map(|line| {
                    if is_image_line(&line) || visible_width(&line) <= width {
                        line
                    } else {
                        slice_by_column(&line, 0, width, true)
                    }
                })
                .collect();
            // 主屏输出：关闭自动换行后，每行先 `\r` 回车 + `\x1b[2K` 清行再写内容，
            // 结尾复位 SGR、恢复自动换行、换行并显示光标。
            let mut buffer = format!("{BEGIN_SYNCHRONIZED_OUTPUT}{DISABLE_AUTOWRAP}");
            for (row, line) in last_document.iter().enumerate() {
                if row > 0 {
                    buffer.push_str("\r\n");
                }
                buffer.push_str(&format!("\r\x1b[2K{line}"));
            }
            buffer.push_str(&format!(
                "\x1b[0m{ENABLE_AUTOWRAP}\r\n\x1b[?25h{END_SYNCHRONIZED_OUTPUT}"
            ));
            self.terminal_write(&buffer);
            self.state.borrow_mut().last_document = last_document;
        }
        // 进入备用屏时被临时关闭的 iTerm2 图片能力在这里恢复。
        let saved = self.state.borrow_mut().saved_capabilities.take();
        if let Some(capabilities) = saved {
            set_capabilities(capabilities);
        }
    }
}

// ---------------------------------------------------------------------------
// Component / Tui
// ---------------------------------------------------------------------------

impl Component for TuiAltScreen {
    /// 有布局根时只渲染布局根；否则把子组件临时移进隐式子文档，按 `TuiBase.render` 的
    /// 顺序渲染全部子项（TS `super.render(width)` 的等价物）。
    ///
    /// 退出备用屏（`after_terminal_stop_alt`）也调用它取得要写到主屏的文档行。
    fn render(&mut self, width: usize) -> Vec<String> {
        if let Some(root) = self.base.layout_root.as_mut() {
            return root.render(width);
        }
        // TS：`super.render(width)`（Container 渲染全部子组件）。
        self.with_document_children(|this| this.document.borrow_mut().render(width))
    }

    /// 让挂载根（布局根，或没有布局根时的全部子项）与 overlay 栈里的组件失效。
    fn invalidate(&mut self) {
        self.base.invalidate_all();
    }

    /// TS 的 `TuiBase` 没有 `handleInput` 成员（输入走 `handleTerminalInput`）。
    fn handles_input(&self) -> bool {
        false
    }

    /// 把挂载子项列表暴露给 `TuiBase` 的遍历（焦点路径、`containsComponent`、输入装饰）。
    ///
    /// 经 [`Tui::add_child`] / [`TuiAltScreen::add_child_shared`] 挂载的子项是共享句柄代理，
    /// 遍历会透传到真实组件；调用方也可以直接往 [`Tui::children`] 里推入任意组件。
    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.base.children)
    }

    /// [`Component::container_children`] 的可变版本。
    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.base.children)
    }

    /// 向下转型：`Tui` trait 不暴露宿主终端，扩展 UI 层用它取回 [`TuiAltScreen::terminal`]
    /// （`tui.terminal`）。
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    /// 向下转型的可变版本（扩展层持有 `&mut dyn Tui` 时取回 [`TuiAltScreen`]）。
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

impl Tui for TuiAltScreen {
    /// `TuiMode::Fullscreen`：备用屏渲染器。
    fn mode(&self) -> TuiMode {
        TuiMode::Fullscreen
    }

    /// `true`：宿主据此使用 [`ViewportTui`] 接口（`set_layout_root`）。
    fn is_viewport_tui(&self) -> bool {
        true
    }

    /// TS `TuiBase.children`（`Container.children` 的公开数组）。
    ///
    /// 子组件以共享句柄代理的形式保存（Rust 的 `Box<dyn Component>` 不能同时被隐式子文档与
    /// `TuiBase` 持有），代理把渲染/输入/焦点全部转发给同一底层组件，因此对列表的读取、
    /// [`Tui::add_child`]、[`Tui::remove_child`] 与 [`Tui::clear_children`] 都作用于同一批组件。
    fn children(&mut self) -> &mut Vec<Box<dyn Component>> {
        &mut self.base.children
    }

    /// 把子组件包成共享句柄后挂载；与 [`TuiAltScreen::add_child_shared`] 等价，区别是
    /// 调用方拿不到返回的句柄。
    fn add_child(&mut self, child: Box<dyn Component>) {
        let (shared, _handle) = wrap_child(child);
        self.add_child_shared(shared);
    }

    /// 按下标移除（[`Tui::remove_child_at`]）：同步子项 id 与焦点状态（共享句柄随
    /// 引用计数释放）。
    fn remove_child_at(&mut self, index: usize) -> Option<Box<dyn Component>> {
        self.base.remove_child_at(index)
    }

    /// `Container.removeChild(component)`：只按引用（身份）移除，**不动焦点**。
    ///
    /// TS 的 `focusedComponent` 是组件引用：删除聚焦组件后它继续接收输入（真正的不动焦点）。
    /// Rust 侧由 [`TuiBase::remove_child_at`] 把该子树保留为"脱离焦点"来复现。
    fn remove_child(&mut self, child: &dyn Component) {
        let target = ComponentIdentity::of(child);
        if let Some(index) = self
            .base
            .children
            .iter()
            .position(|candidate| target.matches(candidate.as_ref()))
        {
            self.base.remove_child_at(index);
        }
    }

    /// `Container.clear()`：清空子组件，**不动焦点**（聚焦子树由 `TuiBase` 保留，见上）。
    fn clear_children(&mut self) {
        self.base.clear_children();
    }

    /// 当前焦点目标（由 `TuiBase` 的焦点状态机维护）。
    fn focus(&self) -> Option<FocusTarget> {
        self.base.focused_component()
    }

    /// 设置焦点；`TuiBase` 会同步焦点标志到真实组件，并记住新地址。
    fn set_focus(&mut self, target: Option<FocusTarget>) {
        self.base.set_focus(target);
    }

    /// 显示 overlay：`options.non_capturing` 为假**且** overlay 在插入时可见，才自动把焦点
    /// 交给 overlay 根；最后请求一帧。
    fn show_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: OverlayOptions,
    ) -> Box<dyn OverlayHandle> {
        self.base.show_overlay(component, options)
    }

    /// 隐藏最上层 overlay；若它持有焦点，则交给最上层可见 overlay 或它的 preFocus，
    /// 栈空时隐藏终端光标（由 [`TuiBase::hide_overlay`] 完成）。
    fn hide_overlay(&mut self) {
        self.base.hide_overlay();
    }

    /// 是否有可见 overlay。
    fn has_overlay(&self) -> bool {
        self.base.has_overlay()
    }

    /// 刷新挂载状态后进入备用屏，随后启动终端输入并请求首帧。
    fn start(&mut self) {
        self.base.prepare_start();
        self.before_terminal_start_alt();
        self.base.start_terminal();
    }

    /// `stop(options)`：先走 `TuiBase.stop`（触发 `beforeTerminalStop` 清理、显示光标、停终端），
    /// 返回后再处理备用屏退出与主屏文档输出（见 `after_terminal_stop_alt`）。
    fn stop(&mut self, options: TuiStopOptions) {
        self.input_controls.clipboard_copies.cancel();
        self.base.stop(options);
        self.after_terminal_stop_alt(options);
    }

    /// 渲染一帧：先结算三类惰性定时器，再清重绘标志并调用 `do_render`。
    ///
    /// `force` 为真时先丢弃上一帧快照（下一帧全量重绘）。
    fn render_now(&mut self, force: bool) {
        self.poll_clipboard_copy();
        if force {
            self.reset_render_state_alt();
        }
        // TS 里这些状态变化来自**独立触发**的定时器回调（`setInterval(50ms)` 的选择自动滚动、
        // flash / 滚动条自动隐藏的 `setTimeout`），回调先改状态并 `requestRender()`，随后的
        // 调度帧再渲染。这里在清掉重绘标志**之前**结算：本次帧已经包含变化，重绘请求不应
        // 再排第二帧（否则每次到期多写一次空帧，见 `docs/wiki/reference/spec/tui-core.md` §2.13.12）。
        self.advance_selection_auto_scroll();
        self.state.borrow().flashes.borrow_mut().settle_expired();
        for scroll_view in self.layout_scroll_views() {
            scroll_view.poll_timers();
        }
        self.base.begin_render_now(false);
        self.state.borrow().pending_render.set(false);
        self.do_render();
    }

    /// 请求重绘：清掉帧内合并标志（上一帧的遗留请求不应影响新调度），`force` 时重置快照，
    /// 再交给 `TuiBase.request_render`（`force = true` 会走立即渲染）。
    fn request_render(&mut self, force: bool) {
        self.state.borrow().pending_render.set(false);
        if force {
            self.reset_render_state_alt();
        }
        self.base.request_render(force);
    }

    fn render_requested_handle(&self) -> Option<Rc<Cell<bool>>> {
        Some(TuiAltScreen::render_requested_handle(self))
    }

    /// 注册输入监听器（在 `TuiBase` 的输入管线里、聚焦组件之前按插入顺序运行；返回的
    /// consume 会终止本次分发）。
    fn add_input_listener(&mut self, listener: TuiInputListener) -> crate::tui::InputListenerId {
        self.base.add_input_listener(listener)
    }

    /// 按 id 注销输入监听器；id 不存在时无操作。
    fn remove_input_listener(&mut self, id: crate::tui::InputListenerId) {
        self.base.remove_input_listener(id);
    }

    /// 委托 `TuiBase` 查询终端前景/背景/调色板；超时以已收到的部分结果 resolve。
    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::terminal_colors::TerminalColors> + '_>,
    > {
        self.base.query_terminal_colors(timeout_ms)
    }
}

impl ViewportTui for TuiAltScreen {
    /// 等价于 [`TuiAltScreen::set_layout_root_component`]（语义见该方法）。
    fn set_layout_root(&mut self, component: Option<Box<dyn Component>>) {
        self.set_layout_root_component(component);
    }
}
