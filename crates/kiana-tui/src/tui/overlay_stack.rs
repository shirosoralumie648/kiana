use std::cell::RefCell;
use std::rc::Rc;

use super::{
    Component, FocusTarget, MountState, OverlayBounds, OverlayEntry, OverlayFocusRestoreState,
    OverlayOptions, RenderedOverlayLayout, TuiCore,
};

impl std::fmt::Debug for TuiCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TuiCore")
            .field("overlays", &self.overlay_stack.len())
            .field("focused", &self.focused)
            .field("restore", &self.overlay_focus_restore)
            .finish()
    }
}

impl TuiCore {
    pub(super) fn new(
        terminal_size: Rc<dyn Fn() -> (usize, usize)>,
        render_requested: Rc<std::cell::Cell<bool>>,
        hide_cursor: Rc<dyn Fn()>,
        stopped: Rc<std::cell::Cell<bool>>,
        mount: Rc<RefCell<MountState>>,
    ) -> Self {
        TuiCore {
            overlay_stack: Vec::new(),
            focus_order_counter: 0,
            next_overlay_id: 0,
            focused: None,
            overlay_focus_restore: OverlayFocusRestoreState::Inactive,
            rendered_overlay_layouts: Vec::new(),
            mount,
            terminal_size,
            render_requested,
            hide_cursor,
            stopped,
            focus_dirty: false,
            focus_epoch: 0,
        }
    }

    /// `hasOverlayEntries`：栈非空（含隐藏项）。
    pub fn has_overlay_entries(&self) -> bool {
        !self.overlay_stack.is_empty()
    }

    /// 栈中 overlay 项数。
    pub fn overlay_count(&self) -> usize {
        self.overlay_stack.len()
    }

    /// overlay 栈（只读）。
    pub fn overlay_stack(&self) -> &[OverlayEntry] {
        &self.overlay_stack
    }

    /// 按 id 取出 overlay 组件（备用屏渲染器派发鼠标、重放 capture 目标时需要可变访问）。
    ///
    /// TS 的 `dispatchMouseToOverlay` / `dispatchMouseToTarget` 直接持有组件引用；
    /// Rust 的冻结结果类型不携带组件，渲染器用本方法在 overlay 栈里重新取回。
    pub fn overlay_component_mut(&mut self, id: usize) -> Option<&mut (dyn Component + 'static)> {
        let index = self.overlay_index(id)?;
        Some(self.overlay_stack[index].component.as_mut())
    }

    /// `hasOverlay()`：存在**可见** overlay。
    pub fn has_visible_overlay(&self) -> bool {
        self.overlay_stack
            .iter()
            .any(|entry| self.is_overlay_visible(entry))
    }

    /// 已渲染的 overlay 布局（`dispatchMouseToOverlay` 用）。
    pub fn rendered_overlay_layouts(&self) -> &[RenderedOverlayLayout] {
        &self.rendered_overlay_layouts
    }

    /// 某个 overlay 的当前边界（`getBounds`）。
    pub fn overlay_bounds(&self, id: usize) -> Option<OverlayBounds> {
        let entry = self.overlay_stack.iter().find(|entry| entry.id == id)?;
        if !self.is_overlay_visible(entry) {
            return None;
        }
        entry.bounds
    }

    pub(super) fn overlay_index(&self, id: usize) -> Option<usize> {
        self.overlay_stack.iter().position(|entry| entry.id == id)
    }

    /// `isOverlayVisible(entry)`——`visible()` 每次都用**当前**终端尺寸调用
    /// （TS `tui.ts:925-931` 传 `this.terminal.columns, this.terminal.rows`）。
    pub fn is_overlay_visible(&self, entry: &OverlayEntry) -> bool {
        if entry.hidden {
            return false;
        }
        match entry
            .options
            .as_ref()
            .and_then(|options| options.visible.as_ref())
        {
            Some(visible) => {
                let (columns, rows) = (self.terminal_size)();
                visible(columns, rows)
            }
            None => true,
        }
    }

    /// `getTopmostVisibleOverlay()`：跳过非捕获与不可见者，取 `focusOrder` 最大者。
    pub fn topmost_visible_overlay(&self) -> Option<usize> {
        let mut topmost: Option<&OverlayEntry> = None;
        for overlay in &self.overlay_stack {
            if overlay
                .options
                .as_ref()
                .and_then(|options| options.non_capturing)
                == Some(true)
                || !self.is_overlay_visible(overlay)
            {
                continue;
            }
            match topmost {
                Some(current) if overlay.focus_order <= current.focus_order => {}
                _ => topmost = Some(overlay),
            }
        }
        topmost.map(|entry| entry.id)
    }

    pub(super) fn set_rendered_overlay_layouts(&mut self, layouts: Vec<RenderedOverlayLayout>) {
        self.rendered_overlay_layouts = layouts;
    }

    pub(super) fn reset_overlay_bounds(&mut self) {
        for entry in &mut self.overlay_stack {
            entry.bounds = None;
        }
    }

    pub(super) fn push_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: Option<OverlayOptions>,
    ) -> usize {
        self.focus_order_counter += 1;
        self.next_overlay_id += 1;
        let id = self.next_overlay_id;
        self.overlay_stack.push(OverlayEntry {
            id,
            component,
            options,
            pre_focus: self.focused,
            hidden: false,
            focus_order: self.focus_order_counter,
            bounds: None,
        });
        id
    }

    pub(super) fn bump_focus_order(&mut self, id: usize) {
        self.focus_order_counter += 1;
        if let Some(index) = self.overlay_index(id) {
            self.overlay_stack[index].focus_order = self.focus_order_counter;
        }
    }

    pub(super) fn remove_overlay(&mut self, id: usize) -> Option<OverlayEntry> {
        let index = self.overlay_index(id)?;
        let mut entry = self.overlay_stack.remove(index);
        // TS 的 `setFocusInternal` 会先把**旧的** `focusedComponent` 置为 false；移除之后
        // 那个组件已不在栈里，`apply_focus_flags_to_overlays` 再也看不到它，因此在移除处补上
        // （否则被移除的焦点 overlay 会永远保留 `focused == true`）。
        if self.focused == Some(FocusTarget::Overlay { id })
            && let Some(focusable) = entry.component.as_focusable()
        {
            focusable.set_focused(false);
        }
        Some(entry)
    }

    pub(super) fn request_render(&self) {
        self.render_requested.set(true);
    }

    /// `hideTerminalCursor()`：`if (!this.stopped) this.terminal.hideCursor()`。
    ///
    /// `stop()` 之后 shell 接管光标，必须保持可见（TS 的 issue #10026：`stop()` 后再
    /// `hideOverlay()`/`handle.hide()` 不得再隐藏光标）。判定放在这里，`TuiBase` 与
    /// overlay handle 两条路径都经过它。
    pub(super) fn hide_terminal_cursor(&self) {
        if !self.stopped.get() {
            (self.hide_cursor)();
        }
    }
}
