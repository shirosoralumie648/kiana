use std::any::Any;

use kiana_tui::tui::{Component, Focusable, MouseFocusTarget, TuiMouseEvent, TuiMouseEventResult};

use super::ModelSelectorComponent;

impl Component for ModelSelectorComponent {
    /// 每帧入口：重建列表并把各子组件行数记录到 `mouse_layout`。
    fn render(&mut self, width: usize) -> Vec<String> {
        self.inner.borrow_mut().render_lines(width)
    }

    /// trait 入口：宿主以 `Box<dyn Component>` 持有时走这里，委托给固有方法。
    fn handle_input(&mut self, data: &str) {
        ModelSelectorComponent::handle_input(self, data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let result = self.inner.borrow_mut().handle_mouse(event);
        // TS `Container.handleMouse`：转发型容器定义了 `handleInput` 时，子控件请求焦点会把
        // 焦点留给自己（`ModelSelectorComponent` 定义了 `handleInput`）。
        // 这里的地址算法与 `dispatch_mouse_event` 记录接收者时相同，宿主据此解析焦点。
        result.map(|mut result| {
            if result.focus == Some(true) {
                let address = self as *const ModelSelectorComponent as *const () as usize;
                result.focus_target = Some(MouseFocusTarget::Address(address));
            }
            result
        })
    }

    /// 焦点状态实际存在内部搜索框上（见 [`Focusable`] 实现）；宿主可经这里拿到 `self`。
    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    /// TS 的 `Component` 接口没有 `dispose`；宿主（`InteractiveMode.showSelector` 的
    /// `dispose` 回调）需要在替换选择器时中止后台刷新，因此提供向下转型入口。
    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    /// [`Component::as_any`] 的可变版本；`dispose` 需要 `&mut self` 时用它。
    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }
}

impl Focusable for ModelSelectorComponent {
    /// 焦点状态存储在内部搜索框上；`Input` 聚焦时会输出硬件光标标记。
    fn focused(&self) -> bool {
        self.inner.borrow().search_input.focused()
    }

    /// 把焦点转交给搜索框（不改变选择器其它状态）。
    fn set_focused(&mut self, focused: bool) {
        self.inner.borrow_mut().search_input.set_focused(focused);
    }
}
