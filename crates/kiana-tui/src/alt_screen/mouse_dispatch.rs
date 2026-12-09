//! 负责布局与 overlay 上的鼠标派发、目标重放及组件级多击。
//! 鼠标路由调用这里的派发方法，共享状态保存可重放目标与点击记录。

use super::*;

/// 组件点击计数（TS `lastComponentClick`）。
pub(super) struct ComponentClick {
    timestamp: Instant,
    count: u8,
    key: MouseTargetKey,
    x: isize,
    y: isize,
}

/// 鼠标目标身份（**最内层**命中组件的地址；复刻 TS `target.component` 的引用相等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MouseTargetKey(usize);

/// 可重放的分发目标（TS `result.target`）。
///
/// TS 的 target 是**最内层**产生结果的组件引用；Rust 的分发结果不携带引用（见 `tui.rs`
/// 模块文档第 1 条偏差），因此分发时用 [`begin_mouse_dispatch_trace`] 记录接收者链，
/// 这里保存"起点组件 + 到最内层的子项地址链 + 各层几何"，重放时沿链下钻
/// （[`dispatch_along_path`]），与原实现"重新经过起点容器、按当前指针位置再路由"不同。
#[derive(Clone)]
pub(super) enum MouseTarget {
    /// 组件（布局盒子或隐式文档子项）。
    Component {
        component: SharedComponent,
        /// 从 `component` 到最内层命中的子项地址链（`path[i]` 是第 i+1 层接收者）。
        path: Vec<usize>,
        /// 各层几何：`geometries[0]` 是起点的，`geometries[i + 1]` 对应 `path[i]`。
        geometries: Vec<TuiMouseDispatchTarget>,
        fallback: FocusTarget,
        key: MouseTargetKey,
    },
    /// overlay 组件：按 id 重新取出组件并分发（几何用于重放时重建局部坐标）。
    Overlay {
        id: usize,
        path: Vec<usize>,
        geometries: Vec<TuiMouseDispatchTarget>,
        key: MouseTargetKey,
    },
}

impl MouseTarget {
    fn key(&self) -> MouseTargetKey {
        match self {
            MouseTarget::Component { key, .. } | MouseTarget::Overlay { key, .. } => *key,
        }
    }
}

/// 一次鼠标分发结果（TS `TuiMouseDispatchResult` + 目标组件）。
#[derive(Clone)]
pub(super) struct DispatchOutcome {
    result: TuiMouseEventResult,
    pub(super) target: MouseTarget,
}

/// 共享包装（隐式子文档的 [`SharedProxy`] 与 Stack/ScrollView 的 [`SharedHandle`]）的底层句柄。
///
/// 它们的 `handleMouse` 直接调用底层组件的 `handleMouse`（中间没有 `dispatchMouseEvent`
/// 调用），所以重放导航经过它们时不消耗路径项。
fn shared_wrapper_inner(component: &mut dyn Component) -> Option<SharedComponent> {
    let any = component.as_any_mut()?;
    if let Some(proxy) = any.downcast_mut::<SharedProxy>() {
        return Some(Rc::clone(proxy.inner()));
    }
    if let Some(handle) = any.downcast_mut::<SharedHandle>() {
        return Some(Rc::clone(handle.inner()));
    }
    None
}

/// 在容器的直接子项里按地址查找（`path` 链的一步）。
fn find_child_mut_by_address<'a>(
    component: &'a mut dyn Component,
    address: usize,
) -> Option<&'a mut (dyn Component + 'static)> {
    let children = component.mouse_children_mut()?;
    children
        .iter_mut()
        .find(|child| child.as_ref() as *const dyn Component as *const () as usize == address)
        .map(|child| child.as_mut())
}

/// 把事件沿地址链重放到最内层命中组件（TS `dispatchMouseToTarget` 的语义）。
///
/// `path[i]` 是第 i+1 层接收者在第 i 层组件里的地址，`geometries[i]` 是第 i 层的几何。
/// 不变量：`geometries.len() == path.len() + 1`（由 [`target_path_from_trace`] 保证）。
/// 共享句柄代理（`SharedProxy`/`SharedHandle`）直接转发 `handleMouse`，不消耗路径项。
/// 终点层已脱离树时退回仍可解析的最深一层：TS 持有组件引用、会继续投递给已脱离树的对象，
/// Rust 的独占子项在移除后已释放，无法等价保留。
fn dispatch_along_path(
    component: &mut dyn Component,
    path: &[usize],
    geometries: &[TuiMouseDispatchTarget],
    index: usize,
    event: &TuiMouseEvent,
) -> Option<TuiMouseEventResult> {
    if !path.is_empty()
        && let Some(inner) = shared_wrapper_inner(component)
    {
        let mut guard = inner.borrow_mut();
        return dispatch_along_path(&mut *guard, path, geometries, index, event);
    }
    let Some((&address, rest)) = path.split_first() else {
        let local = retarget_mouse_event(event, &geometries[index]);
        return dispatch_mouse_event(component, &local);
    };
    if let Some(child) = find_child_mut_by_address(component, address) {
        return dispatch_along_path(child, rest, geometries, index + 1, event);
    }
    let local = retarget_mouse_event(event, &geometries[index]);
    dispatch_mouse_event(component, &local)
}

/// 分发链（**最内层优先**，见 [`MouseDispatchTrace`]）→ (地址链, 各层几何, 目标身份)。
///
/// `trace` 由 [`dispatch_mouse_event`] 在返回结果时按由内向外压栈，最后一条是分发起点；
/// 这里反转为由外向内。返回的 `path[i]` 是第 i+1 层接收者的地址，`path` 不含起点，
/// `geometries[0]` 是起点的几何，因此始终满足 `geometries.len() == path.len() + 1`。
/// 未开启记录（不应发生）时退回"起点自身、空路径"。
fn target_path_from_trace(
    start_address: usize,
    start_geometry: TuiMouseDispatchTarget,
    trace: Vec<MouseDispatchTrace>,
) -> (Vec<usize>, Vec<TuiMouseDispatchTarget>, MouseTargetKey) {
    let mut levels = trace;
    levels.reverse(); // 由外向内
    let Some(outermost) = levels.first() else {
        // 未开启记录（正常不会发生）：退回起点自身。
        return (
            Vec::new(),
            vec![start_geometry],
            MouseTargetKey(start_address),
        );
    };
    debug_assert_eq!(
        outermost.address, start_address,
        "分发链起点必须是本次接收者"
    );
    let key = MouseTargetKey(levels.last().expect("非空").address);
    let geometries = levels.iter().map(|entry| entry.target).collect();
    let path = levels[1..].iter().map(|entry| entry.address).collect();
    (path, geometries, key)
}

impl TuiAltScreen {
    /// `decodeMouseButton(button)`：只看低两位（0 左、1 中、2 右，3 表示无按键）。
    pub(super) fn decode_mouse_button(button: i64) -> TuiMouseButton {
        match button & 3 {
            0 => TuiMouseButton::Left,
            1 => TuiMouseButton::Middle,
            2 => TuiMouseButton::Right,
            _ => TuiMouseButton::None,
        }
    }

    /// `createMouseEvent(type, button, x, y, extra)`。
    ///
    /// `width`/`height` 取终端尺寸（至少 1），`screen_x`/`screen_y` 与 `x`/`y` 相同；
    /// 修饰键来自 SGR 按键码低位：bit 2 = Shift（4）、bit 3 = Alt（8）、bit 4 = Ctrl（16）。
    /// 滚轮事件的 `button` 统一为 `TuiMouseButton::None`，滚动量放在 `wheel_delta`。
    pub(super) fn create_mouse_event(
        &self,
        event_type: TuiMouseEventType,
        button: i64,
        x: isize,
        y: isize,
        wheel_delta: Option<f64>,
        click_count: Option<u32>,
    ) -> TuiMouseEvent {
        TuiMouseEvent {
            event_type,
            button: if event_type == TuiMouseEventType::Wheel {
                TuiMouseButton::None
            } else {
                Self::decode_mouse_button(button)
            },
            x,
            y,
            screen_x: x,
            screen_y: y,
            width: self.terminal_columns().max(1),
            height: self.terminal_rows().max(1),
            shift: button & 4 != 0,
            alt: button & 8 != 0,
            ctrl: button & 16 != 0,
            wheel_delta,
            click_count,
        }
    }

    /// `dispatchMouseToLayout(event)`。
    pub(super) fn dispatch_mouse_to_layout(
        &mut self,
        event: &TuiMouseEvent,
    ) -> Option<DispatchOutcome> {
        if self.uses_implicit_document() {
            // 布局树是隐式滚动视图 → 隐式子文档；派发期间子组件必须位于文档对象里。
            self.with_document_children(|this| this.dispatch_mouse_to_layout_inner(event))
        } else {
            self.dispatch_mouse_to_layout_inner(event)
        }
    }

    fn dispatch_mouse_to_layout_inner(&mut self, event: &TuiMouseEvent) -> Option<DispatchOutcome> {
        let layout = self.state.borrow().current_layout.clone()?;
        // `get_layout_boxes_at` 已按 layer/深度排序（最内层在前）；同一共享组件可能被多个
        // 盒子命中，用 `Rc` 指针去重，只尝试一次。
        let mut visited: Vec<usize> = Vec::new();
        for box_ in get_layout_boxes_at(&layout, event.screen_x, event.screen_y) {
            let component = Rc::clone(&box_.component);
            let key = Rc::as_ptr(&component) as *const () as usize;
            if visited.contains(&key) {
                continue;
            }
            // TS：`getLayoutNode(box.component) && box.component.handleMouse ===
            // Container.prototype.handleMouse` 时跳过。仓库内只有 Stack/ScrollView 提供布局节点，
            // 它们的鼠标处理都是 `Container.handleMouse` 语义，因此这里按"有布局节点"判定。
            if component.borrow().layout_node().is_some() {
                continue;
            }
            visited.push(key);

            // 把事件换算成该盒子的局部坐标；`start_geometry` 记录反向换算所需的信息，
            // 供重放时 `retarget_mouse_event` 重建局部坐标。
            let mut local = event.clone();
            local.x = event.screen_x - box_.rect.x;
            local.y = event.screen_y - box_.rect.y;
            local.width = box_.rect.width;
            local.height = box_.rect.height;
            let start_geometry = TuiMouseDispatchTarget {
                origin_x: box_.rect.x,
                origin_y: box_.rect.y,
                width: box_.rect.width,
                height: box_.rect.height,
            };
            begin_mouse_dispatch_trace();
            let result = dispatch_mouse_event(&mut *component.borrow_mut(), &local);
            let trace = take_mouse_dispatch_trace();
            let Some(result) = result else {
                continue;
            };
            // TS 的 `result.target` 是**最内层**命中的组件（隐式文档、容器都会转发）。
            let (path, geometries, key) =
                target_path_from_trace(shared_value_address(&component), start_geometry, trace);
            let fallback =
                self.alt_focus_target_of_shared(&component)
                    .unwrap_or(FocusTarget::LayoutRoot {
                        path: FocusPath::root(),
                    });
            return Some(DispatchOutcome {
                result,
                target: MouseTarget::Component {
                    component,
                    path,
                    geometries,
                    fallback,
                    key,
                },
            });
        }
        None
    }

    /// `dispatchMouseToOverlay(event)`。
    ///
    /// 直接派发到 overlay 栈里的组件（而不是经过 `TuiBase` 的冻结
    /// [`crate::tui::TuiMouseDispatchResult`]），以保留组件返回的 `capture`/`render` 字段：
    /// TS 的 `applyMouseDispatchResult` 用它们决定是否记住 mouseCapture、以及是否重绘。
    pub(super) fn dispatch_mouse_to_overlay(
        &mut self,
        event: &TuiMouseEvent,
    ) -> (bool, Option<DispatchOutcome>) {
        self.base.flush_pending_focus_sync();
        let layouts = self
            .base
            .core()
            .borrow()
            .rendered_overlay_layouts()
            .to_vec();
        // 布局按栈底到栈顶保存，反向遍历 = 最上层优先。指针落在某个 overlay 内就由它接收
        // （即使组件返回 None，也返回 `overlay_hit = true`，事件不再落到下面的布局）。
        for layout in layouts.iter().rev() {
            if event.screen_x < layout.col as isize
                || event.screen_x >= (layout.col + layout.width) as isize
                || event.screen_y < layout.row as isize
                || event.screen_y >= (layout.row + layout.height) as isize
            {
                continue;
            }
            let mut component_event = event.clone();
            component_event.x = event.screen_x - layout.col as isize;
            component_event.y = event.screen_y - layout.row as isize;
            component_event.width = layout.width;
            component_event.height = layout.height;
            let start_geometry = TuiMouseDispatchTarget {
                origin_x: layout.col as isize,
                origin_y: layout.row as isize,
                width: layout.width,
                height: layout.height,
            };
            let (result, start_address, trace) = {
                let core = Rc::clone(self.base.core());
                let mut core = core.borrow_mut();
                let Some(component) = core.overlay_component_mut(layout.id) else {
                    return (true, None);
                };
                let start_address = component as *const dyn Component as *const () as usize;
                begin_mouse_dispatch_trace();
                let result = dispatch_mouse_event(component, &component_event);
                (result, start_address, take_mouse_dispatch_trace())
            };
            let Some(mut result) = result else {
                return (true, None);
            };
            // TS `dispatchMouseToOverlay`：焦点结果交给 overlay 根组件。
            if result.focus == Some(true) {
                result.focus_target = Some(MouseFocusTarget::Explicit(FocusTarget::Overlay {
                    id: layout.id,
                }));
            }
            let (path, geometries, key) =
                target_path_from_trace(start_address, start_geometry, trace);
            return (
                true,
                Some(DispatchOutcome {
                    result,
                    target: MouseTarget::Overlay {
                        id: layout.id,
                        path,
                        geometries,
                        key,
                    },
                }),
            );
        }
        (false, None)
    }

    /// `applyMouseDispatchResult(event, result)`：返回是否需要渲染。
    pub(super) fn apply_mouse_dispatch_result(
        &mut self,
        event: &TuiMouseEvent,
        outcome: &DispatchOutcome,
    ) -> bool {
        let fallback = match &outcome.target {
            MouseTarget::Component { fallback, .. } => *fallback,
            MouseTarget::Overlay { id, .. } => FocusTarget::Overlay { id: *id },
        };
        // TS 的 `focusTarget` 是组件引用，直接交给 `resolveMouseFocusTarget`。Rust 记录的是
        // 组件地址：先按挂载树（含共享句柄代理）解析成焦点目标，失败才交给 `TuiBase`
        // （`focus_target_of_address` 只比较节点地址，代理后面的组件——例如隐式子文档里的
        // 顶层子项——会被漏掉）。覆盖 overlay 目标时 `Explicit` 原样保留。
        let mut result = outcome.result.clone();
        if result.focus == Some(true)
            && let Some(MouseFocusTarget::Address(address)) = result.focus_target
            && let Some(target) = self.alt_focus_target_of_address(address)
        {
            result.focus_target = Some(MouseFocusTarget::Explicit(target));
        }
        let focus_changed = self.base.apply_mouse_focus_result(&result, fallback);
        // 组件请求 capture：记住这次的目标（含地址链），后续事件直接重放到它，直到松开
        // 清空（`clear_component_mouse_gesture`）。`render` 未指定时，Press/Click/Drag/Wheel
        // 默认需要重绘。
        if result.capture == Some(true) {
            self.state.borrow_mut().mouse_capture = Some(outcome.target.clone());
        }
        let default_render = focus_changed
            || matches!(
                event.event_type,
                TuiMouseEventType::Press
                    | TuiMouseEventType::Click
                    | TuiMouseEventType::Drag
                    | TuiMouseEventType::Wheel
            );
        result.render.unwrap_or(default_render)
    }

    /// `dispatchMouseToTarget(event, target)`。
    ///
    /// TS：`dispatchMouseEvent(target.component, retargetMouseEvent(event, target))`——直接投递给
    /// 最内层目标（不再经过起点容器、不按当前指针位置重新路由）。
    pub(super) fn dispatch_mouse_to_target(
        &mut self,
        event: &TuiMouseEvent,
        target: &MouseTarget,
    ) -> Option<DispatchOutcome> {
        let result = match target {
            MouseTarget::Component {
                component,
                path,
                geometries,
                ..
            } => {
                // 隐式子文档派发期间子组件被临时移进文档对象（见 `with_document_children`）。
                // 布局树里可派发的盒子都在文档之下，因此重放也必须先把它们移回文档。
                if self.uses_implicit_document() {
                    self.with_document_children(|this| {
                        this.dispatch_component_target(component, path, geometries, event)
                    })
                } else {
                    self.dispatch_component_target(component, path, geometries, event)
                }
            }
            MouseTarget::Overlay {
                id,
                path,
                geometries,
                ..
            } => self.dispatch_mouse_to_overlay_path(*id, path, geometries, event),
        }?;
        Some(DispatchOutcome {
            result,
            target: target.clone(),
        })
    }

    /// 组件起点目标的重放（地址链下钻）。
    fn dispatch_component_target(
        &self,
        component: &SharedComponent,
        path: &[usize],
        geometries: &[TuiMouseDispatchTarget],
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        let mut guard = component.borrow_mut();
        dispatch_along_path(&mut *guard, path, geometries, 0, event)
    }

    /// 指定 overlay 的重放（地址链下钻；TS 的 capture 目标重放）。
    fn dispatch_mouse_to_overlay_path(
        &mut self,
        id: usize,
        path: &[usize],
        geometries: &[TuiMouseDispatchTarget],
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        self.base.flush_pending_focus_sync();
        let core = Rc::clone(self.base.core());
        let mut core = core.borrow_mut();
        let component = core.overlay_component_mut(id)?;
        dispatch_along_path(component, path, geometries, 0, event)
    }

    /// `getComponentClickCount(target, x, y)`：组件级多击计数。
    ///
    /// 目标身份（最内层接收者地址）、屏幕坐标都相同且间隔不超过 `DOUBLE_CLICK_INTERVAL_MS`
    /// 时按 1→2→3→1 循环，否则重置为 1；每次都记录本次点击。
    pub(super) fn get_component_click_count(
        &mut self,
        target: &MouseTarget,
        x: isize,
        y: isize,
    ) -> u32 {
        let now = Instant::now();
        let key = target.key();
        let mut state = self.state.borrow_mut();
        let count = match &state.last_component_click {
            Some(previous)
                if now.duration_since(previous.timestamp).as_millis()
                    <= DOUBLE_CLICK_INTERVAL_MS
                    && previous.key == key
                    && previous.x == x
                    && previous.y == y =>
            {
                (previous.count % 3) + 1
            }
            _ => 1,
        };
        state.last_component_click = Some(ComponentClick {
            timestamp: now,
            count,
            key,
            x,
            y,
        });
        count as u32
    }
}
