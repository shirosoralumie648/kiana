use std::any::Any;

use super::{
    Container, MouseFocusTarget, TuiMouseEvent, TuiMouseEventResult, dispatch_mouse_event,
};

/// 终端渲染组件（TS `Component`）。
///
/// 默认实现逐条对应 TS 的可选成员：`handle_input` 空、`handle_mouse` 返回 `None`、
/// `wants_key_release` 为 false、`invalidate` 空。
///
/// 对象安全：所有方法都接受 `&mut self`/`&self`，不出现 `Self: Sized` 约束。
pub trait Component {
    #[doc(hidden)]
    fn component_type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    /// 按视口宽度渲染成若干行（每行可含 ANSI）。
    fn render(&mut self, width: usize) -> Vec<String>;

    /// 获得焦点时的键盘输入处理。
    fn handle_input(&mut self, _data: &str) {}

    /// 归一化鼠标事件处理。
    fn handle_mouse(&mut self, _event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        None
    }

    /// 是否接收 Kitty 协议的按键释放事件（默认 false）。
    fn wants_key_release(&self) -> bool {
        false
    }

    /// 是否实现了有意义的键盘输入处理（TS `"handleInput" in component`）。
    ///
    /// TS 里 `handleInput` 是可选成员：静态展示组件没有它，`handleTerminalInput` 既不会调用
    /// 它、也不会为它请求立即渲染（`tui.ts:1117-1156`）。Rust 的 trait 默认方法让"有没有实现"
    /// 无法反射判定，因此这里显式声明：默认 `true`（保守，等价于有处理器），纯展示组件应
    /// 覆写为 `false` 以复现 TS 的跳过行为。
    ///
    /// [`Container`] 覆写为 `false`：TS 的 `Container`/`Stack`/`ScrollView` 都没有
    /// `handleInput`（只有 `TuiBase` 子类有）。**包装 `Container` 的转发组件**若在 TS 里定义了
    /// `handleInput`，转发后要自己把结果的 `focus_target` 改成自身的
    /// [`MouseFocusTarget::Address`]（TS `Container.handleMouse` 的
    /// `if (result?.focus && this.handleInput) return { ...result, focusTarget: this }`）。
    fn handles_input(&self) -> bool {
        true
    }

    /// 丢弃缓存渲染状态（主题切换或需要全量重绘时调用）。
    fn invalidate(&mut self) {}

    /// TS 的可选 `dispose?()`：宿主替换 / 清空组件时调用。
    ///
    /// TS 的 `Component` 接口没有 `dispose`，宿主按鸭子类型（`component.dispose?.()`）调用；
    /// Rust 用带默认空实现的 trait 方法表达同一可选钩子（释放定时器、终端监听器等）。
    fn dispose(&mut self) {}

    /// TS 的鸭子判定属性 `component.width`（`showExtensionCustom` 在未提供
    /// `overlayOptions` 时用它作为 overlay 宽度）。没有该属性的组件返回 `None`。
    fn width(&self) -> Option<f64> {
        None
    }

    /// 需要 `instanceof` 等价的向下转型时由实现返回 `Some(self)`。
    ///
    /// **焦点/挂载遍历不要用它**：TS 的 `containsComponent` 走 `instanceof Container`，而
    /// Rust 侧 `Stack`/`ScrollView` 等容器型组件的具体类型各不相同，遍历请用
    /// [`Component::container_children`]。
    fn as_any(&self) -> Option<&dyn Any> {
        None
    }

    /// 可变向下转型。
    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        None
    }

    /// TS `instanceof Container` 的结构判定：返回子组件列表（渲染顺序）。
    ///
    /// TS 里 `Container`、`Stack`（VStack/HStack）、`ScrollView`、`TuiBase` 都继承
    /// `Container`，所以 `containsComponent`/`setFocus` 能看见它们的子组件
    /// （`tui.ts:738-746`）。Rust 的默认实现返回 `None`：只有一个子项容器的组件
    /// （[`Container`]，以及 components 单元里包装 `Container` 的 Stack/ScrollView）必须
    /// 覆写本方法与 [`Component::container_children_mut`]，否则焦点路径无法穿过它们。
    ///
    /// **树遍历请用 [`Component::for_each_container_child`]**：共享句柄代理（Stack/ScrollView
    /// 把子项包成 `Rc<RefCell<dyn Component>>`）无法通过本方法借出底层子项，只能由代理把
    /// 遍历透传下去；直接读本方法会在第二层嵌套容器处停住。
    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        None
    }

    /// [`Component::container_children`] 的可变版本（写 `focused` 标志时需要）。
    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        None
    }

    /// `handleMouse` 转发目标的可变子项列表（**仅**用于鼠标重放导航）。
    ///
    /// 与 [`Component::container_children_mut`] 的区别：TS 里 `Box` 不是 `Container`
    /// （`containsComponent`/`setFocus` 看不见它的子项），但 `Box.handleMouse` 会把事件转发
    /// 给子项。备用屏重放 capture/按下目标时沿该列表下钻，语义等价于 `dispatchMouseEvent`
    /// 返回的 `target.component`。默认与容器子项相同。
    fn mouse_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        self.container_children_mut()
    }

    /// 只读遍历 TS `Container` 子组件；回调返回 `false` 时提前终止。
    ///
    /// 默认实现遍历 [`Component::container_children`]。焦点/挂载遍历必须用本方法而不是
    /// 直接读 [`Component::container_children`]：`Stack`/`ScrollView` 的子项是共享句柄
    /// 代理（见 `components::stack` 的 [`crate::components::stack`] 模块文档），代理自身
    /// 不是容器，但它包装的底层组件在 TS 里就是真实子对象。代理覆写本方法把遍历**透传**
    /// 给底层组件，因此路径层级与真实父子结构一致，任意深度的嵌套容器都
    /// 能被 `containsComponent` / `setFocus` / 鼠标焦点解析穿过。
    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        if let Some(children) = self.container_children() {
            for child in children {
                if !f(child.as_ref()) {
                    break;
                }
            }
        }
    }

    /// [`Component::for_each_container_child`] 的可变版本。
    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        if let Some(children) = self.container_children_mut() {
            for child in children.iter_mut() {
                if !f(child.as_mut()) {
                    break;
                }
            }
        }
    }

    /// `isFocusable` 的 Rust 等价物：可获得焦点的组件返回 `Some(self)`。
    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        None
    }

    /// TS `[LAYOUT_NODE]()` 鸭子判定的等价物（`getLayoutNode`）：实现布局协议的组件返回
    /// `Some(LayoutNode)`，其余返回 `None`。
    ///
    /// 每次调用都应**重新构造**节点（TS 的节点是即时视图，不是缓存对象）。见
    /// `docs/wiki/reference/spec/tui-components.md` §5.1 与 `docs/wiki/reference/spec/tui-core.md` §2.1。
    fn layout_node(&self) -> Option<crate::layout_node::LayoutNode> {
        None
    }
}

/// 可获得焦点并绘制硬件光标的组件（TS `Focusable`）。
pub trait Focusable {
    /// 焦点变化时由 TUI 设置；为 true 时组件应在光标处输出 [`CURSOR_MARKER`](super::CURSOR_MARKER)。
    fn focused(&self) -> bool;
    /// 由 TUI 调用。
    fn set_focused(&mut self, focused: bool);
}

/// TS 的 `isFocusable` 类型守卫的 Rust 等价物（需要 `&mut`，因为返回的是可变引用）。
pub fn is_focusable(component: &mut dyn Component) -> bool {
    component.as_focusable().is_some()
}

impl Container {
    /// 空容器（没有子项，也没有鼠标布局缓存）。
    pub fn new() -> Self {
        Container::default()
    }

    /// 追加子项并分配单调递增的稳定 id（鼠标布局缓存用 id 而不是下标）。
    pub fn add_child(&mut self, component: Box<dyn Component>) {
        self.next_child_id += 1;
        self.child_ids.push(self.next_child_id);
        self.children.push(component);
    }

    /// 按引用移除：TS 的 `indexOf` 用引用相等，Rust 侧用指针相等。
    ///
    /// **不动 `mouse_layout`**（缓存里的是 id，不是下标，所以移除后不会把
    /// 命中错误地转给后续子项）。
    pub fn remove_child(&mut self, component: &dyn Component) {
        let target = component as *const dyn Component as *const ();
        if let Some(idx) = self
            .children
            .iter()
            .position(|c| c.as_ref() as *const dyn Component as *const () == target)
        {
            self.children.remove(idx);
            self.child_ids.remove(idx);
        }
    }

    /// 按槽位下标移除（把手柄/外部索引传进来时用）。
    ///
    /// 返回被移除的组件；同步移除对应的稳定 id，但**不动** `mouse_layout`（与
    /// [`Container::remove_child`] 一致）。
    pub fn remove_child_at(&mut self, index: usize) -> Option<Box<dyn Component>> {
        if index >= self.children.len() {
            return None;
        }
        self.child_ids.remove(index);
        Some(self.children.remove(index))
    }

    /// 清空子项、稳定 id 与鼠标布局缓存。
    pub fn clear(&mut self) {
        self.children.clear();
        self.child_ids.clear();
        self.mouse_layout = None;
    }

    /// 某个子项当前的稳定 id（`None` 表示它不在 `children` 里）。
    pub fn child_id_of(&self, component: &dyn Component) -> Option<u64> {
        let target = component as *const dyn Component as *const ();
        let index = self
            .children
            .iter()
            .position(|c| c.as_ref() as *const dyn Component as *const () == target)?;
        self.child_ids.get(index).copied()
    }
}

impl Component for Container {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut layout = Vec::with_capacity(self.children.len());
        // 每轮渲染同时重建鼠标布局缓存：(宽度, [(子项稳定 id, 该子项渲染出的行数)])。
        // 缓存用 id 而不是下标，子项被删除后旧条目不会把事件错投给后续子项。
        for (index, child) in self.children.iter_mut().enumerate() {
            let child_lines = child.render(width);
            let id = self.child_ids.get(index).copied().unwrap_or(index as u64);
            layout.push((id, child_lines.len()));
            lines.extend(child_lines);
        }
        self.mouse_layout = Some((width, layout));
        lines
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y < 0 || event.y as usize >= event.height {
            return None;
        }
        // 宽度未变时复用上一轮布局；否则现场渲染求高度（与 TS 相同）。
        let heights: Vec<(u64, usize)> = match &self.mouse_layout {
            Some((w, layout)) if *w == event.width => layout.clone(),
            _ => self
                .children
                .iter_mut()
                .enumerate()
                .map(|(index, c)| {
                    let id = self.child_ids.get(index).copied().unwrap_or(index as u64);
                    (id, c.render(event.width).len())
                })
                .collect(),
        };
        let mut child_y: isize = 0;
        for (id, height) in heights {
            if event.y >= child_y && event.y < child_y + height as isize {
                let Some(index) = self.child_ids.iter().position(|candidate| *candidate == id)
                else {
                    // 缓存项指向已移除的子项：TS 会把事件交给那个已脱离树的组件（无副作用），
                    // Rust 里没有可交付的对象，视为未命中并继续向下找。
                    child_y += height as isize;
                    continue;
                };
                let mut child_event = event.clone();
                child_event.y = event.y - child_y;
                child_event.height = height;
                let result = dispatch_mouse_event(self.children[index].as_mut(), &child_event);
                // TS `Container.handleMouse`：转发型容器在子控件请求焦点时把焦点留给自己
                // （`if (result?.focus && this.handleInput) return { ...result, focusTarget: this }`）。
                // TS 的 `Container`/`Stack`/`ScrollView` **没有** `handleInput`，所以这个分支
                // 永远不成立，事件结果的 `focusTarget` 保持为**命中的子控件**
                // （`tui.ts:383-403`）；Rust 侧 `Container::handles_input` 返回 false 复现它。
                return result.map(|mut result| {
                    if result.focus == Some(true) && self.handles_input() {
                        let address = self as *const Container as *const () as usize;
                        result.focus_target = Some(MouseFocusTarget::Address(address));
                    }
                    result
                });
            }
            child_y += height as isize;
        }
        None
    }

    fn invalidate(&mut self) {
        for child in self.children.iter_mut() {
            child.invalidate();
        }
        self.mouse_layout = None;
    }

    /// TS 的 `class Container` **没有** `handleInput`（只有 `TuiBase` 子类才有），因此
    /// `handleTerminalInput` 不会把输入交给它、`Container.handleMouse` 也不会把焦点收回。
    fn handles_input(&self) -> bool {
        false
    }

    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.children)
    }

    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.children)
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }
}
