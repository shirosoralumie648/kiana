use std::cell::RefCell;

use super::focus_tree::collect_component_addresses;
use super::{Component, FocusTarget, TuiBase};

/// 归一化后的鼠标事件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TuiMouseEventType {
    Press,
    Release,
    Move,
    Drag,
    Click,
    Wheel,
}

/// 鼠标按键。`None` 用于移动与滚轮。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TuiMouseButton {
    Left,
    Middle,
    Right,
    None,
}

/// 归一化到单元格的鼠标事件；坐标从 0 开始。
///
/// TS 里 `x`/`y` 是相对接收组件的坐标，`screenX`/`screenY` 是终端绝对坐标，
/// `width`/`height` 是接收组件的当前边界。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuiMouseEvent {
    #[serde(rename = "type")]
    pub event_type: TuiMouseEventType,
    pub button: TuiMouseButton,
    /// 相对接收组件的坐标。
    pub x: isize,
    pub y: isize,
    /// 终端绝对坐标。
    pub screen_x: isize,
    pub screen_y: isize,
    /// 接收组件的当前宽度（单元格）。
    pub width: usize,
    /// 接收组件的当前高度（单元格）。
    pub height: usize,
    /// Shift 修饰键状态。
    pub shift: bool,
    /// Alt 修饰键状态。
    pub alt: bool,
    /// Ctrl 修饰键状态。
    pub ctrl: bool,
    /// 逻辑行数；负值向上滚。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wheel_delta: Option<f64>,
    /// `type == "click"` 时的连击次数。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_count: Option<u32>,
}

impl TuiMouseEvent {
    /// 复制事件并把坐标换算到 `target` 的局部坐标（`retargetMouseEvent`）。
    pub fn retarget(&self, target: &TuiMouseDispatchTarget) -> TuiMouseEvent {
        let mut next = self.clone();
        next.x = self.screen_x - target.origin_x;
        next.y = self.screen_y - target.origin_y;
        next.width = target.width;
        next.height = target.height;
        next
    }
}

/// 组件对鼠标事件的响应。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TuiMouseEventResult {
    /// 停止冒泡并抑制渲染器的兜底行为。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handled: Option<bool>,
    /// 后续 drag/release 路由到本组件；隐含 handled。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<bool>,
    /// 请求键盘焦点；隐含 handled。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<bool>,
    /// 显式请求/抑制一次渲染。move 与 release 默认 false，其余默认 true。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<bool>,
    /// `focus == true` 时，键盘焦点应交给谁（TS `TuiMouseDispatchResult.focusTarget`）。
    ///
    /// 转发型容器（把事件交给嵌套子控件、自己再转发按键的那种）在 `focus` 冒泡上来时把它
    /// 改成自己的 [`MouseFocusTarget::Address`]，避免把焦点交给一个随时可能被容器移除的
    /// 嵌套控件。`None` 与 `SelfComponent` 只出现在未经 [`dispatch_mouse_event`] 的结果里，
    /// 由调用方按"交给收到事件的那个组件"解释。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_target: Option<MouseFocusTarget>,
}

/// 鼠标焦点归属（TS `focusTarget: Component`）。
///
/// TS 的 `focusTarget` 是组件引用；Rust 的返回值不能携带 `&mut dyn Component`，因此在
/// [`dispatch_mouse_event`] 里把接收者记成它的**组件地址**（[`MouseFocusTarget::Address`]），
/// 由最外层分发者（它知道整棵树）解析成 [`FocusTarget`]。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum MouseFocusTarget {
    /// 焦点交给返回该结果的组件本身（TS `focusTarget: this`，仅用于未经分发的裸结果）。
    #[default]
    SelfComponent,
    /// 组件地址（`dispatch_mouse_event` 的接收者）：TS `result.target.component` /
    /// 转发结果里的 `focusTarget`。最外层分发者用 [`TuiBase::focus_target_of_address`] 解析。
    Address(usize),
    /// 显式目标（调用方已经知道索引/overlay id）。
    Explicit(FocusTarget),
}

impl MouseFocusTarget {
    /// 结合"本次分发的接收者"解析成具体焦点目标。
    ///
    /// [`MouseFocusTarget::Address`] 需要整棵树才能解析，这里退回 `dispatched`；
    /// 真正的解析在 [`TuiBase::apply_mouse_focus_result`] 里完成。
    pub fn resolve(self, dispatched: FocusTarget) -> FocusTarget {
        match self {
            MouseFocusTarget::SelfComponent | MouseFocusTarget::Address(_) => dispatched,
            MouseFocusTarget::Explicit(target) => target,
        }
    }
}

impl TuiMouseEventResult {
    /// `handled || capture || focus`——TS `dispatchMouseEvent` 的「吞掉事件」判定。
    pub fn stops_propagation(&self) -> bool {
        self.handled == Some(true) || self.capture == Some(true) || self.focus == Some(true)
    }
}

/// 命中的组件几何信息。TS 还带 `component` 引用；Rust 侧由调用方用 [`FocusTarget`] 表达。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuiMouseDispatchTarget {
    /// 组件左上角的终端绝对列。
    pub origin_x: isize,
    /// 组件左上角的终端绝对行。
    pub origin_y: isize,
    /// 组件宽度（单元格）。
    pub width: usize,
    /// 组件高度（单元格）。
    pub height: usize,
}

/// 分发结果。`handled` 恒为 true。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuiMouseDispatchResult {
    /// 命中且事件已被吞掉；本模块构造的结果固定为 true。
    pub handled: bool,
    /// 命中的 overlay 根组件矩形（终端绝对坐标）。TS 在子组件转发时 `target` 指向**最内层**
    /// 组件；Rust 的冻结结果不保留该信息，[`TuiBase::dispatch_mouse_to_overlay`] 只填
    /// overlay 根组件的 `layout` 几何。
    pub target: TuiMouseDispatchTarget,
    /// 结果里 `focus == true` 时，焦点应交给承载事件的容器（TS 的 `focusTarget`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_target: Option<FocusTarget>,
}

/// 一次 `dispatchMouseEvent` 调用的接收者记录（TS `result.target` 的组件 + 几何）。
///
/// TS 的 `TuiMouseDispatchResult.target.component` 是**最内层**产生结果的组件；Rust 的冻结
/// 结果类型不携带组件引用，备用屏渲染器（`alt_screen.rs`）用本记录在分发后还原它：
/// 每次 `dispatch_mouse_event` 返回结果时按**由内向外**的顺序压栈，最后一条是分发起点。
#[derive(Debug, Clone, Copy)]
pub(crate) struct MouseDispatchTrace {
    /// 接收者组件地址（`&mut dyn Component` 的数据指针）。
    pub address: usize,
    /// 该层的几何（若该层自己产生结果，就是 TS 的 `result.target`）。
    pub target: TuiMouseDispatchTarget,
}

thread_local! {
    /// 当前分发链（`Some` = 正在记录）。只由需要 target 链路的调用方开启。
    static MOUSE_DISPATCH_TRACE: RefCell<Option<Vec<MouseDispatchTrace>>> = const { RefCell::new(None) };
}

/// 开始记录一次最外层鼠标分发的接收者链（`alt_screen.rs` 用）。
pub(crate) fn begin_mouse_dispatch_trace() {
    MOUSE_DISPATCH_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
}

/// 结束记录并按**最内层优先**返回接收者链（未开启记录时为空）。
pub(crate) fn take_mouse_dispatch_trace() -> Vec<MouseDispatchTrace> {
    MOUSE_DISPATCH_TRACE.with(|trace| trace.borrow_mut().take().unwrap_or_default())
}

/// `dispatchMouseEvent`：把事件交给组件，并在命中时补全 target 与 focusTarget。
///
/// Rust 版不返回组件引用（见模块文档第 1 条偏差）：接收者记成它的组件地址
/// （[`MouseFocusTarget::Address`]），最外层分发者用 [`TuiBase::focus_target_of_address`]
/// 解析成 [`FocusTarget`]。TS 的 `"target" in result` 分支（组件已经转发给子组件）用
/// "结果里已经带 `Address`"来识别：转发型组件若有 `handleInput`（[`Component::handles_input`]）
/// 就把焦点收回给自己（`tui.ts:81-104`），否则保持命中子控件的地址。
pub fn dispatch_mouse_event(
    component: &mut dyn Component,
    event: &TuiMouseEvent,
) -> Option<TuiMouseEventResult> {
    let result = component.handle_mouse(event)?;
    // 没有请求焦点/捕获/处理的事件不产生分发结果（TS 同样不设置 target）。
    if !result.stops_propagation() {
        return None;
    }
    let address = component as *const dyn Component as *const () as usize;
    let forwarded = matches!(result.focus_target, Some(MouseFocusTarget::Address(_)));
    // focusTarget 的优先级：显式目标 > 转发结果里子组件的地址 > 当前接收者；未请求焦点
    // （且没有转发结果）时保持 `None`。
    let focus_target = match result.focus_target {
        // 显式目标：Rust 侧扩展，原样保留。
        Some(MouseFocusTarget::Explicit(target)) => Some(MouseFocusTarget::Explicit(target)),
        Some(MouseFocusTarget::Address(target)) if forwarded => {
            if result.focus == Some(true) && component.handles_input() {
                Some(MouseFocusTarget::Address(address))
            } else {
                Some(MouseFocusTarget::Address(target))
            }
        }
        _ if result.focus == Some(true) => Some(MouseFocusTarget::Address(address)),
        // TS 只在 `result.focus` 为真时写入 `focusTarget`。
        _ => None,
    };
    // 记录链路供备用屏重放捕获/按下目标：由内向外压栈，最后一条是分发起点。
    MOUSE_DISPATCH_TRACE.with(|trace| {
        if let Some(entries) = trace.borrow_mut().as_mut() {
            entries.push(MouseDispatchTrace {
                address,
                target: TuiMouseDispatchTarget {
                    origin_x: event.screen_x - event.x,
                    origin_y: event.screen_y - event.y,
                    width: event.width,
                    height: event.height,
                },
            });
        }
    });
    Some(TuiMouseEventResult {
        handled: Some(true),
        focus_target,
        ..result
    })
}

/// `retargetMouseEvent`：为之前命中的 target 重建局部坐标。
pub fn retarget_mouse_event(
    event: &TuiMouseEvent,
    target: &TuiMouseDispatchTarget,
) -> TuiMouseEvent {
    event.retarget(target)
}

impl TuiBase {
    /// `resolveMouseFocusTarget(component)`（`tui.ts:922-930`）：命中组件在某个可见 overlay
    /// 内部时，焦点交给那个 overlay 本身（从栈顶往下找第一个包含它的可见 overlay）。
    pub fn resolve_mouse_focus_target(&self, target: FocusTarget) -> FocusTarget {
        if matches!(target, FocusTarget::Overlay { .. }) {
            return self.core.borrow().resolve_mouse_focus_target(target);
        }
        let Some(address) = self.component_key_of(target) else {
            return target;
        };
        let core = self.core.borrow();
        for entry in core.overlay_stack.iter().rev() {
            if !core.is_overlay_visible(entry) {
                continue;
            }
            let mut addresses = Vec::new();
            collect_component_addresses(entry.component.as_ref(), &mut addresses);
            if addresses.contains(&address) {
                return FocusTarget::Overlay { id: entry.id };
            }
        }
        target
    }

    /// `applyMouseDispatchResult(event, result)` 的焦点部分（`docs/wiki/reference/spec/tui-core.md` §2.13.8）：
    ///
    /// ```text
    /// focusTarget = resolveMouseFocusTarget(result.focusTarget ?? result.target.component)
    /// focusChanged = result.focus === true && getFocusedComponent() !== focusTarget
    /// if (result.focus) setFocus(focusTarget)
    /// ```
    ///
    /// 返回 `focusChanged`；`capture` 与"是否渲染"由调用方（备用屏渲染器）处理。
    /// `fallback_target` 是"命中的组件本身"（`result.target.component` 的 Rust 等价物）：
    /// 结果没带地址（例如调用方直接构造）时才用它。带 [`MouseFocusTarget::Address`] 时按地址
    /// 在挂载树里解析——TS 的 `result.target.component` 是**命中的最内层组件**，不是分发起点。
    pub fn apply_mouse_focus_result(
        &mut self,
        result: &TuiMouseEventResult,
        fallback_target: FocusTarget,
    ) -> bool {
        if result.focus != Some(true) {
            return false;
        }
        let dispatch_target = match result.focus_target {
            Some(MouseFocusTarget::Explicit(target)) => target,
            Some(MouseFocusTarget::Address(address)) => self
                .focus_target_of_address(address)
                .unwrap_or(fallback_target),
            Some(MouseFocusTarget::SelfComponent) | None => fallback_target,
        };
        let focus_target = self.resolve_mouse_focus_target(dispatch_target);
        let changed = self.focused_component() != Some(focus_target);
        self.set_focus(Some(focus_target));
        changed
    }
}
