//! TUI and component trait forwarding for the stable renderer handle.

use super::*;

impl Component for InteractiveTuiReference {
    /// 转发到当前渲染器（[`InteractiveRenderer::render`]）。
    fn render(&mut self, width: usize) -> Vec<String> {
        self.renderer.borrow_mut().render(width)
    }

    /// 转发到当前渲染器的 `handleInput`。
    ///
    /// 与 [`InteractiveRenderer::handle_terminal_input`] 不同，这条路径不经过全屏渲染器的
    /// 视口输入处理（搜索、选择等）；处理终端字节应走后者。
    fn handle_input(&mut self, data: &str) {
        self.renderer.borrow_mut().handle_input(data);
    }

    /// 转发到当前渲染器的 `handleMouse`。
    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.renderer.borrow_mut().handle_mouse(event)
    }

    /// 按当前变体转发到底层渲染器。
    fn wants_key_release(&self) -> bool {
        match &*self.renderer.borrow() {
            InteractiveRenderer::Regular(renderer) => renderer.wants_key_release(),
            InteractiveRenderer::Fullscreen(renderer) => renderer.wants_key_release(),
        }
    }

    /// 按当前变体转发到底层渲染器。
    fn handles_input(&self) -> bool {
        match &*self.renderer.borrow() {
            InteractiveRenderer::Regular(renderer) => renderer.handles_input(),
            InteractiveRenderer::Fullscreen(renderer) => renderer.handles_input(),
        }
    }

    /// 转发到当前渲染器的 `invalidate`。
    fn invalidate(&mut self) {
        self.renderer.borrow_mut().invalidate();
    }

    /// 返回代理自身（不是底层渲染器）；[`focus_component_address`] 依赖该向下转型。
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    /// 返回代理自身（可变）；[`focus_component_address`] 依赖该向下转型。
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    /// 代理本身不参与聚焦（返回 `None`）；焦点始终由底层渲染器维护。
    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        None
    }
}

impl Tui for InteractiveTuiReference {
    /// 当前渲染器的模式（[`InteractiveRenderer::mode`]）。
    fn mode(&self) -> TuiMode {
        self.renderer.borrow().mode()
    }

    /// 不可用：代理无法穿过 `Rc<RefCell<…>>` 借出底层子项列表。请用
    /// [`InteractiveTuiReference::take_children`]（TS 侧唯一使用点是 `[...children]`）。
    fn children(&mut self) -> &mut Vec<Box<dyn Component>> {
        panic!("InteractiveTuiReference::children is unavailable; use take_children() instead")
    }

    /// 转发到 [`InteractiveTuiReference::children_len`]，避免代理路径调用会 panic 的
    /// [`Tui::children`]。
    fn children_len(&mut self) -> usize {
        InteractiveTuiReference::children_len(self)
    }

    /// 转发到底层渲染器的借用窗口，供扩展 UI 遍历/删除子项。
    fn with_children(&mut self, f: &mut dyn FnMut(&mut TuiChildren)) {
        InteractiveTuiReference::with_children(self, f)
    }

    /// 转发到当前渲染器（[`InteractiveRenderer::add_child`]）。
    fn add_child(&mut self, child: Box<dyn Component>) {
        self.renderer.borrow_mut().add_child(child);
    }

    /// 转发到当前渲染器的 `removeChild`。
    fn remove_child(&mut self, child: &dyn Component) {
        self.renderer.borrow_mut().remove_child(child);
    }

    /// 转发到当前渲染器的 `removeChildAt`。
    fn remove_child_at(&mut self, index: usize) -> Option<Box<dyn Component>> {
        self.renderer.borrow_mut().remove_child_at(index)
    }

    /// 转发到当前渲染器的 `clear`；主屏可能因持焦子项而提前停止（见
    /// [`InteractiveRenderer::clear`]）。
    fn clear_children(&mut self) {
        self.renderer.borrow_mut().clear();
    }

    /// 当前焦点目标（[`InteractiveRenderer::focus`]）。
    fn focus(&self) -> Option<FocusTarget> {
        self.renderer.borrow().focus()
    }

    /// 设置当前渲染器的焦点（[`InteractiveRenderer::set_focus`]）。
    fn set_focus(&mut self, target: Option<FocusTarget>) {
        self.renderer.borrow_mut().set_focus(target);
    }

    /// 转发到当前渲染器的 `showOverlay`；返回的句柄由底层实现持有生命周期。
    fn show_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: OverlayOptions,
    ) -> Box<dyn OverlayHandle> {
        self.renderer.borrow_mut().show_overlay(component, options)
    }

    /// 转发到当前渲染器的 `hideOverlay`。
    fn hide_overlay(&mut self) {
        self.renderer.borrow_mut().hide_overlay();
    }

    /// 当前渲染器是否有可见 overlay（[`InteractiveRenderer::has_overlay`]）。
    fn has_overlay(&self) -> bool {
        self.renderer.borrow().has_overlay()
    }

    /// 转发到当前渲染器的 `start`。
    fn start(&mut self) {
        InteractiveTuiReference::start(self);
    }

    /// 转发到当前渲染器的 `stop`；`options` 原样传给底层实现。
    fn stop(&mut self, options: TuiStopOptions) {
        self.renderer.borrow_mut().stop(options);
    }

    /// 转发到当前渲染器的 `renderNow`。
    fn render_now(&mut self, force: bool) {
        self.renderer.borrow_mut().render_now(force);
    }

    /// 转发到当前渲染器的 `requestRender`。
    ///
    /// 注意本 trait 实现使用 `borrow_mut()`；同名的固有方法
    /// [`InteractiveTuiReference::request_render`] 为可重入场景改用 `try_borrow_mut()`。
    /// 通过 `dyn Tui` 调用时，若渲染器已被借用会 panic。
    fn request_render(&mut self, force: bool) {
        self.renderer.borrow_mut().request_render(force);
        self.wake.notify_one();
    }

    fn render_requested_handle(&self) -> Option<Rc<Cell<bool>>> {
        Some(InteractiveTuiReference::render_requested_handle(self))
    }

    /// 转发到当前渲染器的 `addInputListener`。
    fn add_input_listener(&mut self, listener: TuiInputListener) -> InputListenerId {
        self.renderer.borrow_mut().add_input_listener(listener)
    }

    /// 转发到当前渲染器的 `removeInputListener`；未知 id 为 no-op（由底层实现决定）。
    fn remove_input_listener(&mut self, id: InputListenerId) {
        self.renderer.borrow_mut().remove_input_listener(id);
    }

    fn query_terminal_colors(
        &mut self,
        timeout_ms: u64,
    ) -> Pin<Box<dyn std::future::Future<Output = TerminalColors> + '_>> {
        self.renderer
            .borrow_mut()
            .base_mut()
            .query_terminal_colors_with_late_reply(timeout_ms, None)
    }

    /// 只有全屏渲染器返回 `true`（[`InteractiveRenderer::is_viewport_tui`]）。
    fn is_viewport_tui(&self) -> bool {
        self.renderer.borrow().is_viewport_tui()
    }
}
