use super::{
    Component, DetachedFocus, FocusPath, FocusTarget, OverlayBlockedFocusResume,
    OverlayFocusRestoreState, TuiBase,
};

pub(crate) type ComponentKey = (usize, &'static str);

pub(crate) fn component_key(component: &dyn Component) -> ComponentKey {
    (
        std::ptr::from_ref(component).cast::<()>() as usize,
        component.component_type_name(),
    )
}

/// `TuiCore::mount` 的共享状态。
#[derive(Default)]
pub struct MountState {
    /// 当前挂载树中所有组件的身份（顶层 roots + 递归子项）。
    pub addresses: Vec<ComponentKey>,
    /// `FocusTarget` → 最近一次聚焦时该组件的身份。
    pub focus_addresses: Vec<(FocusTarget, ComponentKey)>,
}

impl MountState {
    pub(super) fn address_of(&self, target: FocusTarget) -> Option<ComponentKey> {
        self.focus_addresses
            .iter()
            .rev()
            .find(|(candidate, _)| *candidate == target)
            .map(|(_, address)| *address)
    }

    fn remember(&mut self, target: FocusTarget, address: ComponentKey) {
        if let Some(entry) = self
            .focus_addresses
            .iter_mut()
            .rev()
            .find(|(candidate, _)| *candidate == target)
        {
            entry.1 = address;
            return;
        }
        self.focus_addresses.push((target, address));
    }

    pub(super) fn is_address_mounted(&self, address: ComponentKey) -> bool {
        self.addresses.contains(&address)
    }
}

/// 递归收集组件地址（`containsComponent(root, target)` 的等价物，见 [`MountState`]）。
///
/// 用 [`Component::for_each_container_child`] 下钻（TS 的 `instanceof Container`），因此能穿过
/// `Stack`/`ScrollView` 这类包装 `Container` 的组件（含它们的共享句柄代理，代理会把遍历
/// 透传给底层容器，见 [`Component::for_each_container_child`] 的文档）。
pub(super) fn collect_component_addresses(component: &dyn Component, out: &mut Vec<ComponentKey>) {
    out.push(component_key(component));
    component.for_each_container_child(&mut |child| {
        collect_component_addresses(child, out);
        true
    });
}

/// 按从上到下的下标路径找到组件地址；空路径返回 `root` 自己的地址。
fn component_path_to_address(component: &dyn Component, address: usize) -> Option<Vec<usize>> {
    if component as *const dyn Component as *const () as usize == address {
        return Some(Vec::new());
    }
    let mut found = None;
    let mut index = 0usize;
    component.for_each_container_child(&mut |child| {
        if let Some(mut path) = component_path_to_address(child, address) {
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

/// 沿下标路径找到组件地址（空路径 = `component` 自己）。
fn component_key_at_path(component: &dyn Component, indices: &[u32]) -> Option<ComponentKey> {
    let Some((first, rest)) = indices.split_first() else {
        return Some(component_key(component));
    };
    let index = usize::try_from(*first).ok()?;
    let mut found = None;
    let mut child_index = 0usize;
    component.for_each_container_child(&mut |child| {
        if child_index == index {
            found = component_key_at_path(child, rest);
            return false;
        }
        child_index += 1;
        true
    });
    found
}

/// 把构造出的下标序列转成 [`FocusPath`]（空序列 → [`FocusPath::root`]）。
fn focus_path_from(indices: Vec<usize>) -> FocusPath {
    FocusPath::new(&indices).unwrap_or_else(FocusPath::root)
}

/// 沿下标路径对末端组件执行回调（空路径 = `component` 自己）。
///
/// 用回调而不是返回 `&mut`，是因为共享句柄代理（`Stack`/`ScrollView` 的子项）只能通过
/// [`Component::for_each_container_child_mut`] 借出底层子项，引用无法越过借用守卫逃逸。
pub(super) fn with_component_mut_at_path(
    component: &mut (dyn Component + 'static),
    indices: &[u32],
    f: &mut dyn FnMut(&mut (dyn Component + 'static)),
) {
    let Some((first, rest)) = indices.split_first() else {
        f(component);
        return;
    };
    let index = usize::try_from(*first).ok();
    let mut position = 0usize;
    component.for_each_container_child_mut(&mut |child| {
        if Some(position) == index {
            with_component_mut_at_path(child, rest, f);
            false
        } else {
            position += 1;
            true
        }
    });
}

/// 递归清除组件树上的 `focused` 标志。
///
/// TS 的 `setFocusInternal` 只把**旧的**聚焦组件置 false；这里先把整棵挂载树清零，再给新目标
/// 置 true，可观察结果相同（只有 TUI 会写这个标志），且能处理嵌套目标之间的切换。
fn clear_focus_flags(component: &mut dyn Component) {
    if let Some(focusable) = component.as_focusable() {
        focusable.set_focused(false);
    }
    component.for_each_container_child_mut(&mut |child| {
        clear_focus_flags(child);
        true
    });
}

/// 沿下标路径把 `focused` 标志写到末端组件（空路径 = `component` 自己）。
fn set_focus_flag_at(component: &mut dyn Component, indices: &[u32]) {
    let Some((first, rest)) = indices.split_first() else {
        if let Some(focusable) = component.as_focusable() {
            focusable.set_focused(true);
        }
        return;
    };
    let index = usize::try_from(*first).ok();
    let mut position = 0usize;
    component.for_each_container_child_mut(&mut |child| {
        if Some(position) == index {
            set_focus_flag_at(child, rest);
            false
        } else {
            position += 1;
            true
        }
    });
}

impl TuiBase {
    /// `getMountedRoots()`：`layoutRoot` 存在时**只**返回它，否则返回 `children`
    /// （`tui-alt-screen.ts:339`）。返回地址而非引用，供挂载判定使用。
    fn mounted_root_addresses(&self) -> Vec<ComponentKey> {
        let mut roots = Vec::new();
        if let Some(root) = self.layout_root.as_ref() {
            collect_component_addresses(root.as_ref(), &mut roots);
            return roots;
        }
        for child in &self.children {
            collect_component_addresses(child.as_ref(), &mut roots);
        }
        roots
    }

    /// 按 [`FocusTarget`] 找到组件身份（`None` = 目标不存在）。
    pub(super) fn component_key_of(&self, target: FocusTarget) -> Option<ComponentKey> {
        match target {
            FocusTarget::Component { index } => self
                .children
                .get(index)
                .map(|child| component_key(child.as_ref())),
            FocusTarget::Path { path } => {
                let indices = path.indices();
                let root: &dyn Component = self.children.get(*indices.first()? as usize)?.as_ref();
                component_key_at_path(root, &indices[1..])
            }
            FocusTarget::LayoutRoot { path } => {
                let root: &dyn Component = self.layout_root.as_deref()?;
                component_key_at_path(root, path.indices())
            }
            FocusTarget::Overlay { .. } => None,
        }
    }

    /// 组件地址 → [`FocusTarget`]（[`MouseFocusTarget::Address`](super::MouseFocusTarget::Address) 的解析）。
    ///
    /// 先找布局根（`setLayoutRoot` 之后 TS 的挂载根就是它），再找 `children`。找不到时返回
    /// `None`（组件已经脱离树），由调用方退回"本次分发的接收者"。
    pub fn focus_target_of_address(&self, address: usize) -> Option<FocusTarget> {
        if let Some(root) = self.layout_root.as_ref()
            && let Some(path) = component_path_to_address(root.as_ref(), address)
        {
            return Some(FocusTarget::LayoutRoot {
                path: focus_path_from(path),
            });
        }
        for (index, child) in self.children.iter().enumerate() {
            let Some(path) = component_path_to_address(child.as_ref(), address) else {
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

    /// 刷新 `isComponentMounted` 的挂载快照（每次可能改变树或焦点前调用）。
    pub(super) fn refresh_mount_state(&self) {
        let addresses = self.mounted_root_addresses();
        self.core.borrow_mut().mount.borrow_mut().addresses = addresses;
    }

    /// 记录"某个焦点目标此刻指向哪个组件地址"，供后续的挂载判定复现 TS 的引用相等语义。
    fn remember_focus_address(&mut self, target: Option<FocusTarget>) {
        let Some(target) = target else {
            return;
        };
        if matches!(target, FocusTarget::Overlay { .. }) {
            return;
        }
        let Some(address) = self.component_key_of(target) else {
            return;
        };
        self.core
            .borrow_mut()
            .mount
            .borrow_mut()
            .remember(target, address);
    }

    /// `addChild`。
    pub fn add_child(&mut self, component: Box<dyn Component>) {
        self.children.push(component);
        self.refresh_mount_state();
    }

    /// 结构变化前记录"所有仍指向挂载组件的焦点目标 → 组件地址"。
    ///
    /// 覆盖 `focused`、overlay 恢复状态里的 `blockedBy` / `resume.target` 以及每个 overlay 的
    /// `preFocus`（TS 里它们都是组件引用，删除子项后仍指向同一个对象）。
    fn snapshot_focus_targets(&self) -> Vec<(FocusTarget, ComponentKey)> {
        let mut targets: Vec<FocusTarget> = Vec::new();
        {
            let core = self.core.borrow();
            if let Some(target) = core.focused() {
                targets.push(target);
            }
            if let OverlayFocusRestoreState::Blocked {
                blocked_by, resume, ..
            } = core.overlay_focus_restore_state()
            {
                if let Some(target) = blocked_by {
                    targets.push(target);
                }
                if let OverlayBlockedFocusResume::FocusTarget {
                    target: Some(target),
                } = resume
                {
                    targets.push(target);
                }
            }
            for entry in core.overlay_stack() {
                if let Some(target) = entry.pre_focus {
                    targets.push(target);
                }
            }
        }
        let mut snapshot: Vec<(FocusTarget, ComponentKey)> = Vec::new();
        for target in targets {
            if matches!(target, FocusTarget::Overlay { .. })
                || snapshot.iter().any(|(known, _)| *known == target)
            {
                continue;
            }
            if let Some(address) = self.component_key_of(target) {
                snapshot.push((target, address));
            }
        }
        snapshot
    }

    /// 按快照把焦点目标重映射到同一组件的新下标（删除/清空子项后调用）。
    fn remap_focus_targets(&mut self, snapshot: &[(FocusTarget, ComponentKey)]) {
        let mut mapping: Vec<(FocusTarget, FocusTarget, ComponentKey)> = Vec::new();
        for &(old, address) in snapshot {
            let Some(new) = self.focus_target_of_address(address.0) else {
                continue;
            };
            if new != old {
                mapping.push((old, new, address));
            }
        }
        if mapping.is_empty() {
            return;
        }
        let pairs: Vec<(FocusTarget, FocusTarget)> =
            mapping.iter().map(|(old, new, _)| (*old, *new)).collect();
        self.core.borrow_mut().apply_focus_target_mapping(&pairs);
        let core = self.core.borrow_mut();
        let mut mount = core.mount.borrow_mut();
        for &(_, new, address) in &mapping {
            mount.remember(new, address);
        }
    }

    /// 脱离焦点是否仍然有效（创建之后焦点没有被重新设置过）。
    pub(super) fn detached_focus_active(&self) -> bool {
        match self.detached_focus.as_ref() {
            Some(detached) => detached.epoch == self.core.borrow().focus_epoch(),
            None => false,
        }
    }

    /// 释放脱离焦点：TS `setFocusInternal` 会把旧 `focusedComponent.focused` 置 false。
    fn release_detached_focus(&mut self) {
        if let Some(mut detached) = self.detached_focus.take() {
            clear_focus_flags(detached.component.as_mut());
        }
    }

    /// 删除子项后维护焦点（TS 的 `focusedComponent` 是组件引用，不受 `children` 变化影响）。
    ///
    /// - 被删子树包含焦点 → 保留为 [`DetachedFocus`]（后续按键仍投递给它），返回 `None`；
    /// - 其余情况按 `snapshot` 把焦点目标重映射到同一组件的新下标（见
    ///   [`TuiBase::remap_focus_targets`]）；
    /// - 原样返回被删子树。
    fn reconcile_focus_after_removal(
        &mut self,
        removed: Box<dyn Component>,
        snapshot: &[(FocusTarget, ComponentKey)],
    ) -> Option<Box<dyn Component>> {
        let focused = self.core.borrow().focused();
        let focused_address = focused.and_then(|target| {
            snapshot
                .iter()
                .find(|(known, _)| *known == target)
                .map(|(_, address)| *address)
        });
        if self.detached_focus.is_none()
            && let Some(address) = focused_address
            && let Some(path) = component_path_to_address(removed.as_ref(), address.0)
        {
            let epoch = self.core.borrow().focus_epoch();
            self.detached_focus = Some(DetachedFocus {
                component: removed,
                path: path.into_iter().map(|index| index as u32).collect(),
                epoch,
            });
            self.remap_focus_targets(snapshot);
            return None;
        }
        self.remap_focus_targets(snapshot);
        Some(removed)
    }

    /// `removeChild`：按指针相等删除；未找到时 no-op。焦点处理与
    /// [`TuiBase::remove_child_at`] 相同。
    pub fn remove_child(&mut self, component: &dyn Component) {
        let target = component as *const dyn Component as *const ();
        if let Some(index) = self
            .children
            .iter()
            .position(|child| child.as_ref() as *const dyn Component as *const () == target)
        {
            self.remove_child_at(index);
        }
    }

    /// `clear()`：清空全部顶层子项。
    ///
    /// 先对焦点目标做快照，再逐个 `reconcile_focus_after_removal`：仍挂载的目标按下标重映射；
    /// 持有焦点的子树留在 `DetachedFocus` 里继续接收键盘输入（复现 TS `focusedComponent`
    /// 的引用语义）。
    pub fn clear_children(&mut self) {
        let snapshot = self.snapshot_focus_targets();
        let children = std::mem::take(&mut self.children);
        self.refresh_mount_state();
        for child in children {
            let _ = self.reconcile_focus_after_removal(child, &snapshot);
        }
    }

    /// 按槽位移除子项并返回它（调用方决定保活或复用）。
    ///
    /// TS 的 `children` 是 protected 数组，子类/调用方可以直接 `splice` 并保留组件引用；
    /// Rust 需要这个入口才能在"移出树"之后继续持有组件（例如稍后原样放回）。
    /// 若被删子树持有焦点，它会被留在 `DetachedFocus` 里并返回 `None`。
    pub fn remove_child_at(&mut self, index: usize) -> Option<Box<dyn Component>> {
        if index >= self.children.len() {
            return None;
        }
        let snapshot = self.snapshot_focus_targets();
        let child = self.children.remove(index);
        self.refresh_mount_state();
        self.reconcile_focus_after_removal(child, &snapshot)
    }

    /// `setLayoutRoot(component)`（`TuiAltScreen`）：设置后它**取代** `children` 成为挂载根
    /// （`getMountedRoots()` 的 `layoutRoot ? [layoutRoot] : children`）。
    pub fn set_layout_root(&mut self, component: Option<Box<dyn Component>>) {
        self.layout_root = component;
        self.refresh_mount_state();
    }

    /// 把 `focused` 标志同步到挂载的组件树（`children` 或 `layoutRoot`）与 overlay 组件。
    ///
    /// overlay handle 的每条路径都会在改完 `TuiCore` 之后调用本方法（handle 持共享状态，
    /// 因此无法直接借用 `TuiBase`；见 [`TuiCore::take_focus_dirty`](super::TuiCore::take_focus_dirty)）。
    ///
    /// TS 的 `setFocusInternal` 只把旧的聚焦组件置 false、新的置 true；这里先递归清零整棵
    /// 挂载树再给目标置 true，可观察结果相同（只有 TUI 会写这个标志），并且能正确清除嵌套
    /// 目标残留的 `focused`。
    pub fn sync_focus_flags(&mut self) {
        let focused = self.core.borrow().focused();
        let focus_epoch = self.core.borrow().focus_epoch();
        for child in &mut self.children {
            clear_focus_flags(child.as_mut());
        }
        if let Some(root) = self.layout_root.as_mut() {
            clear_focus_flags(root.as_mut());
        }
        // TS 的 `focusedComponent` 是引用：被 `removeChild`/`clear` 移出树的组件仍然是焦点，
        // 标志只写在它上面；此时挂载树里的同下标组件**不是**焦点（不能给它置位）。
        match self.detached_focus.take() {
            Some(mut detached) if detached.epoch == focus_epoch => {
                set_focus_flag_at(detached.component.as_mut(), &detached.path);
                self.detached_focus = Some(detached);
            }
            Some(mut detached) => {
                // 焦点已被重新设置：TS `setFocusInternal` 把旧组件的标志置 false。
                clear_focus_flags(detached.component.as_mut());
            }
            None => match focused {
                Some(FocusTarget::Component { index }) => {
                    if let Some(child) = self.children.get_mut(index) {
                        set_focus_flag_at(child.as_mut(), &[]);
                    }
                }
                Some(FocusTarget::Path { path }) => {
                    let indices = path.indices();
                    if let Some((first, rest)) = indices.split_first()
                        && let Some(child) = self.children.get_mut(*first as usize)
                    {
                        set_focus_flag_at(child.as_mut(), rest);
                    }
                }
                Some(FocusTarget::LayoutRoot { path }) => {
                    if let Some(root) = self.layout_root.as_mut() {
                        set_focus_flag_at(root.as_mut(), path.indices());
                    }
                }
                Some(FocusTarget::Overlay { .. }) | None => {}
            },
        }
        let mut core = self.core.borrow_mut();
        core.apply_focus_flags_to_overlays();
    }

    /// handle 改过焦点后调用：把 `focused` 标志刷到真实组件上（TS 的 handle 直接改组件属性）。
    pub fn flush_pending_focus_sync(&mut self) {
        if !self.core.borrow_mut().take_focus_dirty() {
            return;
        }
        self.refresh_mount_state();
        self.sync_focus_flags();
    }

    /// `setFocus(component)`。
    pub fn set_focus(&mut self, target: Option<FocusTarget>) {
        // TS `setFocusInternal` 先把旧的 `focusedComponent.focused` 置 false；旧焦点可能是
        // 已脱离挂载树的组件（见 `DetachedFocus`）。
        self.release_detached_focus();
        self.refresh_mount_state();
        // 记录新目标的地址必须在 `set_focus_internal` **之后**：TS 在内部先判定旧的
        // `blockedBy` 是否仍挂载（`isComponentMounted`），此时旧目标的地址不能被新组件覆盖
        // （两者可能是同一个下标，例如"清空后在下标 0 重新挂一个组件再 setFocus"）。
        self.core.borrow_mut().set_focus(target);
        self.remember_focus_address(target);
        self.sync_focus_flags();
    }

    /// `invalidate()`：所有 `getMountedRoots()` 与 overlay 组件（`tui.ts:913-917`）。
    pub fn invalidate_all(&mut self) {
        if let Some(root) = self.layout_root.as_mut() {
            root.invalidate();
        } else {
            for root in &mut self.children {
                root.invalidate();
            }
        }
        let mut core = self.core.borrow_mut();
        for entry in &mut core.overlay_stack {
            entry.component.invalidate();
        }
    }
}
