//! 实现隐式文档、共享组件代理及组件身份与焦点路径解析。
//! 备用屏入口、渲染和鼠标分发借此访问宿主挂载树。

use super::*;

// ---------------------------------------------------------------------------
// 隐式文档
// ---------------------------------------------------------------------------

/// 共享句柄的透明代理（把同一个底层组件同时挂进容器与布局条目）。
///
/// 与 `components::stack::SharedHandle` 的区别：没有独立的 `focused` 镜像，`set_focused`
/// 直接写底层组件。用于「同一子组件同时出现在 `TuiBase.children` 与隐式文档里」时避免两份
/// 焦点标志互相覆盖。
pub(super) struct SharedProxy {
    inner: SharedComponent,
}

impl SharedProxy {
    pub(super) fn new(inner: SharedComponent) -> Self {
        SharedProxy { inner }
    }

    pub(super) fn inner(&self) -> &SharedComponent {
        &self.inner
    }
}

impl Component for SharedProxy {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.inner.borrow_mut().render(width)
    }

    fn handle_input(&mut self, data: &str) {
        self.inner.borrow_mut().handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.inner.borrow_mut().handle_mouse(event)
    }

    fn wants_key_release(&self) -> bool {
        self.inner.borrow().wants_key_release()
    }

    fn handles_input(&self) -> bool {
        self.inner.borrow().handles_input()
    }

    fn invalidate(&mut self) {
        self.inner.borrow_mut().invalidate();
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        self.inner.borrow().for_each_container_child(f);
    }

    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        self.inner.borrow_mut().for_each_container_child_mut(f);
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        if self.inner.borrow_mut().as_focusable().is_some() {
            Some(self)
        } else {
            None
        }
    }

    fn layout_node(&self) -> Option<crate::layout_node::LayoutNode> {
        self.inner.borrow().layout_node()
    }
}

impl Focusable for SharedProxy {
    fn focused(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        inner
            .as_focusable()
            .map(|focusable| focusable.focused())
            .unwrap_or(false)
    }

    fn set_focused(&mut self, focused: bool) {
        if let Some(focusable) = self.inner.borrow_mut().as_focusable() {
            focusable.set_focused(focused);
        }
    }
}

/// `TuiBase.render` 的等价物：按顺序渲染全部子组件，并记录鼠标路由所需的高度。
///
/// 生命周期约束：`children` 只在 `swap_children_into_document` 与
/// `restore_children_from_document` 之间非空，其余时刻由 `TuiBase.children` 持有。
/// `handle_mouse` 依赖上一次 `render` 记录的 `mouse_layout`；宽度不匹配或尚未记录时会重新
/// 渲染子项来求高度（会实际调用组件的 `render`）。
#[derive(Default)]
pub(super) struct DocumentComponent {
    children: Vec<Box<dyn Component>>,
    /// `(width, 每个子项高度)`（TS `mouseLayout`）。
    mouse_layout: Option<(usize, Vec<usize>)>,
}

impl DocumentComponent {
    pub(super) fn new() -> Self {
        Self::default()
    }
}

impl Component for DocumentComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut heights = Vec::with_capacity(self.children.len());
        for child in &mut self.children {
            let child_lines = child.render(width);
            heights.push(child_lines.len());
            lines.extend(child_lines);
        }
        self.mouse_layout = Some((width, heights));
        lines
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y < 0 || event.y as usize >= event.height {
            return None;
        }
        // 有同宽布局记录时直接用缓存高度；否则（或宽度变化）重新渲染每个子项来求高度。
        let heights: Vec<usize> = match &self.mouse_layout {
            Some((width, heights)) if *width == event.width => heights.clone(),
            _ => self
                .children
                .iter_mut()
                .map(|child| child.render(event.width).len())
                .collect(),
        };
        let mut child_y: isize = 0;
        for (index, height) in heights.into_iter().enumerate() {
            if event.y >= child_y && event.y < child_y + height as isize {
                let child = self.children.get_mut(index)?;
                let mut child_event = event.clone();
                child_event.y = event.y - child_y;
                child_event.height = height;
                // TS 的隐式文档对象没有 `handleInput`，因此焦点目标保持为命中的子控件。
                return dispatch_mouse_event(child.as_mut(), &child_event);
            }
            child_y += height as isize;
        }
        None
    }

    fn handles_input(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        for child in &mut self.children {
            child.invalidate();
        }
        self.mouse_layout = None;
    }

    fn container_children(&self) -> Option<&[Box<dyn Component>]> {
        Some(&self.children)
    }

    fn container_children_mut(&mut self) -> Option<&mut Vec<Box<dyn Component>>> {
        Some(&mut self.children)
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

// ---------------------------------------------------------------------------
// 组件地址辅助
// ---------------------------------------------------------------------------

/// 共享组件的**底层值地址**（`Rc<RefCell<dyn Component>>` 里 `dyn Component` 的地址）。
///
/// 同一个 `Rc` 的所有克隆（包括布局条目与容器句柄）共享这个地址，因此可以跨代理对象
/// 比对组件身份（TS 的引用相等）。
pub(super) fn shared_value_address(shared: &SharedComponent) -> usize {
    let borrowed = shared.borrow();
    &*borrowed as *const dyn Component as *const () as usize
}

/// [`shared_value_address`] 的不 panic 版本（组件正被外部可变借用时返回 `None`）。
fn shared_value_address_try(shared: &SharedComponent) -> Option<usize> {
    let borrowed = shared.try_borrow().ok()?;
    Some(&*borrowed as *const dyn Component as *const () as usize)
}

/// 组件身份：节点地址、共享句柄的 `Rc` 指针、底层值地址。
///
/// TS 的 `removeChild` 用引用相等；Rust 的容器子项是共享句柄代理，调用方既可能传入代理本身，
/// 也可能传入 `&*handle.borrow()` 得到的底层组件，因此三者任一相等即视为同一组件。比较过程
/// 只使用 `try_borrow`（正被外部借用的子项跳过值地址比较），复现 TS 引用比较不会 panic 的语义。
pub(super) struct ComponentIdentity {
    address: usize,
    rc_ptr: Option<usize>,
    value: Option<usize>,
}

impl ComponentIdentity {
    pub(super) fn of(node: &dyn Component) -> Self {
        let address = node as *const dyn Component as *const () as usize;
        let inner = node.as_any().and_then(|any| {
            if let Some(handle) = any.downcast_ref::<SharedHandle>() {
                Some(Rc::clone(handle.inner()))
            } else {
                any.downcast_ref::<SharedProxy>()
                    .map(|proxy| Rc::clone(proxy.inner()))
            }
        });
        match inner {
            Some(inner) => ComponentIdentity {
                address,
                rc_ptr: Some(Rc::as_ptr(&inner) as *const () as usize),
                value: shared_value_address_try(&inner),
            },
            None => ComponentIdentity {
                address,
                rc_ptr: None,
                value: Some(address),
            },
        }
    }

    pub(super) fn matches(&self, node: &dyn Component) -> bool {
        let other = ComponentIdentity::of(node);
        self.address == other.address
            || (self.rc_ptr.is_some() && self.rc_ptr == other.rc_ptr)
            || (self.value.is_some() && self.value == other.value)
    }
}

/// 若 `node` 是共享句柄代理（[`SharedHandle`] / [`SharedProxy`]），返回其底层值地址。
fn component_underlying_address(node: &dyn Component) -> Option<usize> {
    let any = node.as_any()?;
    if let Some(handle) = any.downcast_ref::<SharedHandle>() {
        return Some(shared_value_address(handle.inner()));
    }
    if let Some(proxy) = any.downcast_ref::<SharedProxy>() {
        return Some(shared_value_address(proxy.inner()));
    }
    None
}

/// 在组件树里查找节点（自身地址或底层地址匹配），返回从 `root` 起的下标路径。
///
/// 路径下标按 [`Component::for_each_container_child`] 的遍历顺序编号；根自身匹配时返回空
/// 路径。`target_underlying` 允许把"共享句柄代理"与"它背后的底层组件"视为同一节点。
pub(super) fn find_component_path(
    root: &dyn Component,
    target_address: usize,
    target_underlying: Option<usize>,
) -> Option<Vec<usize>> {
    let node_address = root as *const dyn Component as *const () as usize;
    if node_address == target_address {
        return Some(Vec::new());
    }
    if let Some(underlying) = component_underlying_address(root)
        && (underlying == target_address || Some(underlying) == target_underlying)
    {
        return Some(Vec::new());
    }
    let mut found = None;
    let mut index = 0usize;
    root.for_each_container_child(&mut |child| {
        if let Some(mut path) = find_component_path(child, target_address, target_underlying) {
            path.insert(0, index);
            found = Some(path);
            false
        } else {
            index += 1;
            true
        }
    });
    found
}

/// 在下标列表（`TuiBase.children` 或隐式子文档的子项）里定位共享组件。
fn focus_target_in_children(
    children: &[Box<dyn Component>],
    value: usize,
    underlying: Option<usize>,
) -> Option<FocusTarget> {
    for (index, child) in children.iter().enumerate() {
        let Some(path) = find_component_path(child.as_ref(), value, underlying) else {
            continue;
        };
        if path.is_empty() {
            return Some(FocusTarget::Component { index });
        }
        let mut indices = Vec::with_capacity(path.len() + 1);
        indices.push(index);
        indices.extend(path);
        return Some(FocusTarget::Path {
            path: focus_path_from(indices),
        });
    }
    None
}

/// 共享组件 → 其值地址与"句柄底层地址"。
pub(super) fn shared_identity(shared: &SharedComponent) -> (usize, Option<usize>) {
    let value = shared_value_address(shared);
    let underlying = {
        let borrowed = shared.borrow();
        component_underlying_address(&*borrowed)
    };
    (value, underlying)
}

/// 下标列表 → [`FocusPath`]；空列表表示根。`FocusPath::new` 只接受非空列表，这里已单独
/// 处理空列表。
pub(super) fn focus_path_from(indices: Vec<usize>) -> FocusPath {
    if indices.is_empty() {
        FocusPath::root()
    } else {
        FocusPath::new(&indices).unwrap_or_else(FocusPath::root)
    }
}

impl TuiAltScreen {
    /// 是否使用隐式子文档渲染（未设置 `layoutRoot` 时）。
    pub(super) fn uses_implicit_document(&self) -> bool {
        self.state.borrow().layout_root_shared.is_none()
    }

    /// 把 `TuiBase.children` 临时移进隐式子文档（TS 的 `implicitDocument` 直接读 `this.children`）。
    ///
    /// 不变量：隐式子文档只在 `swap…` 与 `restore…` 之间持有子组件；其它时刻
    /// `document.children` 为空，`TuiBase.children` 才是唯一所有者。
    pub(super) fn swap_children_into_document(&mut self) {
        self.document.borrow_mut().children = std::mem::take(&mut self.base.children);
    }

    /// 渲染/派发结束后把子组件移回 `TuiBase.children`（`Tui::children` 的可见列表）。
    pub(super) fn restore_children_from_document(&mut self) {
        self.base.children = std::mem::take(&mut self.document.borrow_mut().children);
    }

    /// 在隐式子文档持有子组件期间执行 `f`。
    ///
    /// 没有 panic guard：`f` 若 unwind，恢复语句不会执行，子组件会留在文档里。现有调用
    /// （布局鼠标派发、组件目标重放、`Component::render`）都会执行宿主提供的组件代码，因此
    /// 调用方必须接受这一风险；需要保证恢复时应使用 unwind guard。闭包内的 `return` 只从
    /// 闭包返回，随后仍会执行恢复。
    pub(super) fn with_document_children<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.swap_children_into_document();
        let result = f(self);
        self.restore_children_from_document();
        result
    }

    /// 共享组件 → 挂载树里的焦点目标（见模块文档第 5 条）。
    pub(super) fn alt_focus_target_of_shared(
        &self,
        component: &SharedComponent,
    ) -> Option<FocusTarget> {
        let (value, underlying) = shared_identity(component);
        if let Some(root) = self.base.layout_root.as_ref()
            && let Some(path) = find_component_path(root.as_ref(), value, underlying)
        {
            return Some(FocusTarget::LayoutRoot {
                path: focus_path_from(path),
            });
        }
        if let Some(target) = focus_target_in_children(&self.base.children, value, underlying) {
            return Some(target);
        }
        // 布局派发期间子组件临时位于隐式子文档里（见 `with_document_children`）。
        let document = self.document.borrow();
        focus_target_in_children(&document.children, value, underlying)
    }

    /// 组件地址 → 挂载树焦点目标（代理感知；`TuiBase::focus_target_of_address` 的补强）。
    ///
    /// `TuiBase` 的实现只比较节点地址，而布局盒 / 容器子项是共享句柄代理：`dispatchMouseEvent`
    /// 记录的是代理**背后**组件的地址，因此按节点地址走会漏掉它们。TS 直接持有组件引用，
    /// 不需要这层解析；这里用 [`find_component_path`]（同时比较句柄底层地址）复刻引用语义。
    pub(super) fn alt_focus_target_of_address(&self, address: usize) -> Option<FocusTarget> {
        if let Some(root) = self.base.layout_root.as_ref()
            && let Some(path) = find_component_path(root.as_ref(), address, None)
        {
            return Some(FocusTarget::LayoutRoot {
                path: focus_path_from(path),
            });
        }
        for (index, child) in self.base.children.iter().enumerate() {
            let Some(path) = find_component_path(child.as_ref(), address, None) else {
                continue;
            };
            if path.is_empty() {
                return Some(FocusTarget::Component { index });
            }
            let mut indices = Vec::with_capacity(path.len() + 1);
            indices.push(index);
            indices.extend(path);
            return Some(FocusTarget::Path {
                path: focus_path_from(indices),
            });
        }
        // 布局派发期间子组件临时位于隐式子文档里（见 `with_document_children`）。
        let document = self.document.borrow();
        for (index, child) in document.children.iter().enumerate() {
            let Some(path) = find_component_path(child.as_ref(), address, None) else {
                continue;
            };
            if path.is_empty() {
                return Some(FocusTarget::Component { index });
            }
            let mut indices = Vec::with_capacity(path.len() + 1);
            indices.push(index);
            indices.extend(path);
            return Some(FocusTarget::Path {
                path: focus_path_from(indices),
            });
        }
        None
    }
}
