//! 接收终端输入并判定视口快捷键与鼠标序列的处理顺序。
//! 宿主调用这里的输入入口，具体的鼠标、搜索和选择行为交给对应模块。

use super::*;

#[derive(Default)]
pub(super) struct InputControls {
    pub(super) clipboard_copies: selection::ClipboardCopies,
    pub(super) copy_selection: Option<CopySelectionFn>,
    defer_viewport_shortcuts: Option<Rc<dyn Fn() -> bool>>,
}

impl InputControls {
    pub(super) fn new(copy_selection: Option<CopySelectionFn>) -> Self {
        Self {
            copy_selection,
            ..Default::default()
        }
    }
}

impl TuiAltScreen {
    // -- 输入 -------------------------------------------------------------

    /// 终端输入入口（TS：alt screen 作为 input listener 先于聚焦组件运行）。
    ///
    /// 顺序（不可交换）：
    /// 1. 先按经过时间推进选择自动滚动（鼠标不动的拖动也继续滚动）；
    /// 2. 视口输入（鼠标/滚轮/搜索/翻页快捷键），被消费则整个输入到此为止；
    /// 3. 其余输入交给 [`TuiBase::handle_terminal_input`]（配色/尺寸回复、输入监听器、
    ///    全局调试键、聚焦组件等）；
    /// 4. 刷新 overlay handle 挂起的焦点标志；
    /// 5. 应用搜索输入组件在步骤 3 里排队的 query。
    pub fn handle_terminal_input(&mut self, data: &str) {
        self.advance_selection_auto_scroll();
        if let Some(result) = self.handle_viewport_input(data)
            && result.consume == Some(true)
        {
            return;
        }
        self.base.handle_terminal_input(data);
        self.base.flush_pending_focus_sync();
        let pending_query = self.state.borrow_mut().pending_query.take();
        if let Some(query) = pending_query {
            self.update_search_query(&query);
        }
    }

    /// 把 `Terminal::start` 回调排队的输入逐条交给 [`Self::handle_terminal_input`]。
    ///
    /// 一次取空队列后按入队顺序分发；分发期间新排队的输入留到下一次调用。
    pub fn pump_pending_input(&mut self) {
        let pending = self.base.drain_pending_input();
        for data in pending {
            self.handle_terminal_input(&data);
        }
    }

    /// `handleViewportInput(data)`（`docs/wiki/reference/spec/tui-core.md` §2.13.6，顺序不可变）。
    ///
    /// 返回 `None` 表示未处理（继续交给 `TuiBase` 与组件）；否则返回"消费"结果。
    /// 匹配到快捷键的按键**即使是松开事件**也返回消费（只是不执行动作），避免松开事件
    /// 落到组件里；搜索开关（`toggle`）在 overlay 让位判定之前处理，其它 overlay 聚焦时
    /// 仍可开关搜索，而翻页/滚动类快捷键让位给 overlay。
    fn handle_viewport_input(&mut self, data: &str) -> Option<TuiInputListenerResult> {
        let consume = || {
            Some(TuiInputListenerResult {
                consume: Some(true),
                data: None,
            })
        };

        if self.handle_mouse_capture_input(data) {
            return consume();
        }
        let keybindings = get_keybindings();
        let is_release = is_key_release(data);
        if keybindings.matches(data, "tui.altScreen.search") {
            if !is_release {
                self.toggle_search();
            }
            return consume();
        }
        if self.active_search_overlay_focused() {
            if keybindings.matches(data, "tui.altScreen.searchNext") {
                if !is_release {
                    self.navigate_search(1);
                }
                return consume();
            }
            if keybindings.matches(data, "tui.altScreen.searchPrevious") {
                if !is_release {
                    self.navigate_search(-1);
                }
                return consume();
            }
            if keybindings.matches(data, "tui.altScreen.searchClose") {
                if !is_release {
                    self.close_search();
                }
                return consume();
            }
        }
        if !self.active_search_overlay_focused()
            && (self.base.is_overlay_focused()
                || self
                    .input_controls
                    .defer_viewport_shortcuts
                    .as_ref()
                    .is_some_and(|defer| defer()))
        {
            return None;
        }
        if keybindings.matches(data, "tui.altScreen.pageUp") {
            if !is_release {
                let height = self.primary_scroll_state().viewport_height() as isize;
                self.scroll_by(-height.saturating_sub(PAGE_SCROLL_OVERLAP as isize).max(1));
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.pageDown") {
            if !is_release {
                let height = self.primary_scroll_state().viewport_height() as isize;
                self.scroll_by(height.saturating_sub(PAGE_SCROLL_OVERLAP as isize).max(1));
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.halfPageUp") {
            if !is_release {
                let height = self.primary_scroll_state().viewport_height() as isize;
                self.scroll_by(-(height / 2).max(1));
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.halfPageDown") {
            if !is_release {
                let height = self.primary_scroll_state().viewport_height() as isize;
                self.scroll_by((height / 2).max(1));
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.lineUp") {
            if !is_release {
                self.scroll_by(-1);
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.lineDown") {
            if !is_release {
                self.scroll_by(1);
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.previousPrompt") {
            if !is_release {
                self.scroll_to_prompt(-1);
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.nextPrompt") {
            if !is_release {
                self.scroll_to_prompt(1);
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.top") {
            if !is_release {
                self.scroll_to_top();
            }
            return consume();
        }
        if keybindings.matches(data, "tui.altScreen.bottom") {
            if !is_release {
                self.scroll_to_bottom();
            }
            return consume();
        }
        None
    }

    /// Installs the host check for inline components that handle viewport shortcuts themselves.
    pub fn set_viewport_shortcut_deferral(&mut self, defer: Rc<dyn Fn() -> bool>) {
        self.input_controls.defer_viewport_shortcuts = Some(defer);
    }

    /// `scrollToPrompt(direction)`：从主滚动视图当前顶部向 `direction` 方向逐行扫描内容，
    /// 遇到第一个 OSC 133 `A`（命令提示开始）标记就把视口滚到该行并请求一帧；扫到内容
    /// 边界仍未找到则什么都不做。
    fn scroll_to_prompt(&mut self, direction: i8) {
        let scroll_view = self.primary_scroll_state();
        let layout = self.state.borrow().current_layout.clone();
        let Some(layout) = layout else {
            return;
        };
        let Some(lines) = get_scroll_view_box(&layout, &scroll_view)
            .and_then(|box_| box_.scroll_content_lines.clone())
        else {
            return;
        };
        let step = direction as isize;
        let mut row = scroll_view.scroll_top() as isize + step;
        while row >= 0 && (row as usize) < lines.len() {
            let line = &lines[row as usize];
            if is_osc133_prompt_start(line) {
                if let Some(control) = scroll_view.scroll_view_control() {
                    control.scroll_to(row as f64, false);
                }
                self.request_render(false);
                return;
            }
            row += step;
        }
    }
}

/// `OSC133_PROMPT_START = /^\x1b\]133;A(?:\x07|\x1b\\)/`。
fn is_osc133_prompt_start(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("\x1b]133;A") else {
        return false;
    };
    rest.starts_with('\x07') || rest.starts_with("\x1b\\")
}
