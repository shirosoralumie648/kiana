//! `tui.ts`：组件协议、鼠标事件、overlay、`TUI` 门面。
//!
//! 这是 `kiana-tui` 对外最重要的类型契约：`kiana-tools`（渲染器）、`kiana-interactive`（组件）、
//! `kiana-ext-api`（扩展 UI 上下文）都只依赖本模块的类型。
//!
//! ## 与 TS 的对应关系
//!
//! | TS | Rust |
//! |---|---|
//! | `interface Component` | [`Component`] trait（对象安全，`&mut self`） |
//! | `interface Focusable` | [`Focusable`] trait |
//! | `class Container` | [`Container`] |
//! | `interface TUI extends Component` | [`Tui`] trait |
//! | `interface OverlayHandle` | [`OverlayHandle`] trait（`show_overlay` 返回 `Box<dyn OverlayHandle>`） |
//! | `OverlayOptions` / `OverlayAnchor` / `OverlayMargin` / `SizeValue` | 同名类型 |
//! | `dispatchMouseEvent` / `retargetMouseEvent` | [`dispatch_mouse_event`] / [`retarget_mouse_event`] |
//! | `CURSOR_MARKER` / `FAKE_CURSOR_*` / `renderFakeCursor` | 同名常量与函数 |
//!
//! ## 与 TS 的三处有意偏差（实现时必须遵守）
//!
//! 1. **`dispatchMouseEvent` 不返回组件引用**。TS 的返回值带 `target.component`，Rust 里那会是
//!    `&mut dyn Component`，与容器的 `&mut self` 借用冲突。这里把命中的组件记成**地址**
//!    （[`MouseFocusTarget::Address`]），最外层分发者再用 [`TuiBase::focus_target_of_address`]
//!    解析成 [`FocusTarget`]（索引/ID）；几何信息在 [`TuiMouseDispatchResult`] 里。
//! 2. **`OverlayHandle` 是 trait**。TS 是匿名对象；Rust 由具体 TUI 实现提供结构体。
//! 3. **`Component` 不要求 `Send`**。整个 TUI 在单线程上运行（与 TS 的事件循环一致）；
//!    需要跨线程投递输入时用 `tokio::sync::mpsc` 把数据送回 UI 线程。
//!
//! 所有 `number` 字段在 TS 里都是 f64；坐标与尺寸在 Rust 里用 `usize`/`isize`，
//! 需要保留小数的（overlay 偏移、百分比）用 `f64`。TS 的 `Math.floor` 位置必须显式 `floor`。
//!
//! ## 本模块的内部结构（阅读顺序）
//!
//! 1. 组件协议：[`Component`]（渲染/输入/鼠标/容器结构判定）与 [`Focusable`]；
//!    [`Container`] 是最基础的堆叠容器，也是"按子项高度路由鼠标"的参考实现。
//! 2. 鼠标协议：事件结构、[`dispatch_mouse_event`] 与"组件地址"焦点归属
//!    （[`MouseFocusTarget`]），以及备用屏重放用的 `MouseDispatchTrace` 线程局部链。
//! 3. overlay/焦点核心：[`TuiCore`] 保存 overlay 栈与焦点恢复状态机；[`TuiOverlayHandle`]
//!    通过 `Rc<RefCell<TuiCore>>` 操作它，因此句柄可以独立于 [`TuiBase`] 存活。
//! 4. 宿主门面：[`TuiBase`] 持有真实组件树、终端与调度器，负责 `start`/`stop`、输入管线、
//!    渲染节流与终端颜色查询；具体渲染器（`main_screen.rs` / `alt_screen.rs`）持有它并
//!    实现 [`Tui`]。
//! 5. 渲染辅助：[`TuiBase::composite_overlays`] 与 [`composite_tui_line`]、
//!    [`TuiBase::apply_line_resets`]、[`TuiBase::resolve_fake_cursors`]、
//!    [`TuiBase::extract_cursor_position`]，以字符串与几何处理为主。其中
//!    [`TuiBase::composite_overlays`] 入口还会调用 [`TuiBase::flush_pending_focus_sync`]
//!    刷新挂起的焦点标志，并更新 overlay 的 `bounds` 与已渲染布局
//!    （`rendered_overlay_layouts`）；这些函数都不直接写终端。
//!
//! ## 一次输入的路径
//!
//! 1. `Terminal::start` 的输入回调把数据推进 `TuiBase` 的 `pending_input` 队列；宿主循环调用
//!    [`TuiBase::pump_pending_input`] 取出并逐条交给 [`TuiBase::handle_terminal_input`]。
//! 2. `handle_terminal_input` 的顺序固定为：刷新挂起焦点标志 → 终端颜色/明暗回复 →
//!    输入监听器 → cell 尺寸回复 → 调试键 → 修复不可见 overlay 的焦点 → 恢复被阻塞的
//!    overlay 焦点 → 交给聚焦组件。
//! 3. 组件只有在 [`Component::handles_input`] 为真时才收到输入；Kitty 按键释放事件还要求
//!    [`Component::wants_key_release`] 为真。
//!
//! ## 一次渲染的路径
//!
//! 1. [`TuiBase::request_render`] 在 `force = false` 的普通路径只置重绘标志；`force = true`
//!    时先 `reset_render_state()` 再 `request_immediate_render()`，下一次
//!    [`TuiBase::render_decision`] 直接返回 `Now`，绕过节流；普通路径则由它按
//!    [`MIN_RENDER_INTERVAL_MS`] 窗口决定等待或立即渲染。
//! 2. 具体渲染器渲染普通行后依次调用 [`TuiBase::resolve_fake_cursors`]、
//!    [`TuiBase::composite_overlays`]、[`TuiBase::extract_cursor_position`]、
//!    [`TuiBase::apply_line_resets`]；光标标记必须在行尾 reset 之前提取（见
//!    `main_screen.rs` 的模块文档）。
//! 3. 本模块不写终端：输出全部由 `TuiBase::terminal` 的 `Terminal` 实现完成。
//!
//! ## 共享状态与约束
//!
//! - 宿主状态用 `Rc`/`RefCell` 共享（[`TuiBase`]、[`TuiCore`]、overlay 句柄），这些类型
//!   不是 `Send`/`Sync`，必须在创建它们的线程上使用；纯数据的事件/选项结构不受此限。
//! - [`TuiCore`] 是 overlay 与焦点的唯一真相，但真实组件树在 [`TuiBase`] 里；overlay 句柄
//!   改完焦点只更新 `TuiCore` 并置 `focus_dirty`（overlay 组件自身的标志可以立即写），
//!   挂载树里真实组件的标志由 [`TuiBase::flush_pending_focus_sync`] 在下一个入口刷新
//!   （用于对齐 TS 的同步语义）。
//! - [`FocusTarget`] 是位置而非对象引用；[`MountState`] 记录每个目标最近一次对应的组件
//!   地址，用来复现 TS 的引用相等判定；被移出挂载树但仍有焦点的子树保存在 `DetachedFocus`。

use std::cell::RefCell;
use std::rc::Rc;

use crate::terminal_colors::Terminal;
use crate::terminal_image::{CellDimensions, get_capabilities, set_cell_dimensions};

mod color_query;
mod component;
mod focus_tree;
mod input;
mod interface;
mod lifecycle;
mod mouse;
mod overlay;
mod overlay_focus;
mod overlay_layout;
mod overlay_stack;
mod render;
mod render_schedule;

use color_query::PendingTerminalColorQuery;
use focus_tree::with_component_mut_at_path;

pub use color_query::{TERMINAL_COLOR_QUERY, TERMINAL_PALETTE_SIZE, TerminalColorSchemeListener};
pub use component::{Component, Focusable, is_focusable};
pub use focus_tree::MountState;
pub(crate) use focus_tree::{ComponentKey, component_key};
pub use interface::{
    ExtensionTui, Tui, TuiMode, TuiStopOptions, VIEWPORT_TUI, ViewportTui, is_viewport_tui,
};
pub use lifecycle::TuiLifecycleHooks;
pub(crate) use mouse::{MouseDispatchTrace, begin_mouse_dispatch_trace, take_mouse_dispatch_trace};
pub use mouse::{
    MouseFocusTarget, TuiMouseButton, TuiMouseDispatchResult, TuiMouseDispatchTarget,
    TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType, dispatch_mouse_event,
    retarget_mouse_event,
};
pub use overlay::{
    OverlayAnchor, OverlayBounds, OverlayEntry, OverlayHandle, OverlayMargin, OverlayMarginValue,
    OverlayOptions, OverlayUnfocusOptions, RenderedOverlayLayout, SizeValue, TuiOverlayHandle,
};
pub use overlay_focus::{
    OverlayBlockedFocusResume, OverlayFocusRestorePolicy, OverlayFocusRestoreState,
};
pub use overlay_layout::{ResolvedOverlayLayout, resolve_overlay_layout};
pub use render::{
    CURSOR_MARKER, FAKE_CURSOR_END, FAKE_CURSOR_START, SEGMENT_RESET, composite_tui_line,
    render_fake_cursor,
};
pub use render_schedule::{
    MIN_RENDER_INTERVAL_MS, NoopTimer, RenderDecision, Timer, monotonic_clock,
};

// TS `tui.ts:209` 的独立再导出 `export { visibleWidth };`（模块级 API，`index.ts` 走
// `./utils.ts` 自己那份；这里镜像 tui 模块，不影响 index 的 176 个符号计数）。
pub use crate::text::visible_width;

/// 键盘输入监听器的返回值：`consume` 阻止后续处理，`data` 替换这段输入。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiInputListenerResult {
    /// `Some(true)` 时终止输入处理（后续监听器与聚焦组件都收不到这段输入）。
    pub consume: Option<bool>,
    /// 用返回的字符串替换当前输入；多个监听器按注册顺序链式替换。
    pub data: Option<String>,
}

/// 键盘输入监听器。
pub type TuiInputListener = Box<dyn FnMut(&str) -> Option<TuiInputListenerResult>>;

/// 监听器句柄（`addInputListener` 的返回值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputListenerId(pub usize);

/// 容器组件（TS `Container`）：按顺序垂直堆叠子组件，并把鼠标事件按子项高度路由。
///
/// TS 的 `mouseLayout` 缓存（上一轮渲染的宽度与子项高度）在 Rust 里保留为
/// [`Container::mouse_layout`]，语义相同：宽度未变时复用，避免重复 `render`。
///
/// 与 TS 的一处表示差异：TS 的缓存项持有**组件引用**，所以 `removeChild` 之后旧条目仍指向
/// 被移除的组件（`children.splice` 不动 `mouseLayout`，`tui.ts:360-370`）。Rust 无法在缓存里
/// 存 `&mut` 引用，这里用**稳定的子项 id**（[`Container::child_ids`]，只增不减、与组件同生命周期
/// 绑定到槽位）代替引用，使排在被删子项之后的条目仍解析到正确的组件、被删子项自己的行不再命中
/// 任何组件——后者与 TS 的"命中已移除组件"在可观察行为上等价（该组件已不在树中，事件无副作用）。
#[derive(Default)]
pub struct Container {
    pub children: Vec<Box<dyn Component>>,
    /// 与 `children` 平行的稳定 id（由 `Container::next_child_id` 递增分配）。
    pub child_ids: Vec<u64>,
    /// `(width, [(child_id, height)])`；仅用于鼠标路由。
    pub mouse_layout: Option<(usize, Vec<(u64, usize)>)>,
    next_child_id: u64,
}

// ============================================================================
// TuiBase：overlay / 焦点状态机 / 渲染调度 / 输入分发（TS `TuiBase`）
// ============================================================================

/// 焦点对象：顶层容器子项、嵌套子项或 overlay。
///
/// TS 的 `focusTarget` 是组件引用（可以是任意深度的嵌套组件，`setFocus(editor)` 在
/// `tui.addChild(container)` 之后依然有效）。Rust 用索引表达：
/// - [`FocusTarget::Component`]：`TuiBase::children` 的下标（最常用，语义与骨架一致）；
/// - [`FocusTarget::Path`]：从顶层子项开始的下标路径（`Component { index }` 等价于长度为 1 的
///   路径），用于聚焦 `Container` 里的嵌套控件（`tui.ts` 的 `containsComponent` 递归语义）；
/// - [`FocusTarget::LayoutRoot`]：布局根（`TuiAltScreen.setLayoutRoot`，`tui-alt-screen.ts:328`）
///   内部的目标；空路径表示布局根本身。TS 里 `setLayoutRoot(new VStack([...editor...]))`
///   之后 `setFocus(editor)` 仍然有效（`test/tui-alt-screen.test.ts:780-810`）。
/// - [`FocusTarget::Overlay`]：overlay 栈项的稳定 id。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FocusTarget {
    Component { index: usize },
    Path { path: FocusPath },
    LayoutRoot { path: FocusPath },
    Overlay { id: usize },
}

/// 焦点路径的最大深度（超过时聚焦仍可用，但裁剪到该深度）。
pub const FOCUS_PATH_MAX_DEPTH: usize = 16;

/// 从顶层子项开始的固定容量下标路径（保持 `Copy`，以便 [`FocusTarget`] 维持 `Copy`）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub struct FocusPath {
    indices: [u32; FOCUS_PATH_MAX_DEPTH],
    depth: u8,
}

impl FocusPath {
    /// 空路径：在 [`FocusTarget::LayoutRoot`] 里表示布局根本身。
    pub fn root() -> Self {
        FocusPath::default()
    }

    /// 由下标切片构造；空切片返回 `None`（空路径请用 [`FocusPath::root`]）。超长路径截断到
    /// [`FOCUS_PATH_MAX_DEPTH`]（保留前缀），单个下标超出 `u32` 时饱和为 `u32::MAX`。
    pub fn new(indices: &[usize]) -> Option<Self> {
        if indices.is_empty() {
            return None;
        }
        let mut path = FocusPath::default();
        let depth = indices.len().min(FOCUS_PATH_MAX_DEPTH);
        for (slot, index) in path.indices.iter_mut().zip(&indices[..depth]) {
            *slot = u32::try_from(*index).unwrap_or(u32::MAX);
        }
        path.depth = depth as u8;
        Some(path)
    }

    /// 路径下标。
    pub fn indices(&self) -> &[u32] {
        &self.indices[..usize::from(self.depth)]
    }

    /// 去掉最后一节（根路径返回 `None`）。
    pub fn parent(&self) -> Option<FocusPath> {
        let depth = usize::from(self.depth);
        if depth <= 1 {
            return None;
        }
        let mut path = *self;
        path.depth = (depth - 1) as u8;
        Some(path)
    }

    /// 在末尾追加一节（超深时返回 `None`）。
    pub fn child(&self, index: usize) -> Option<FocusPath> {
        let depth = usize::from(self.depth);
        if depth >= FOCUS_PATH_MAX_DEPTH {
            return None;
        }
        let mut path = *self;
        path.indices[depth] = u32::try_from(index).ok()?;
        path.depth = (depth + 1) as u8;
        Some(path)
    }
}

impl From<usize> for FocusPath {
    fn from(index: usize) -> Self {
        FocusPath::new(&[index]).expect("单元素路径总是有效")
    }
}

/// overlay 与焦点的共享状态。
///
/// TS 里 `OverlayHandle` 是捕获 `this` 的闭包，`hide()` / `focus()` / `unfocus()` 都调用
/// `this.setFocus(...)`，由后者直接改**任何**组件的 `focused` 属性（`tui.ts:672-680`）。
/// Rust 的冻结签名 `show_overlay(&mut self) -> Box<dyn OverlayHandle>` 不允许 handle 借用
/// `TuiBase`，所以这段状态放进 `Rc<RefCell<TuiCore>>` 共享；handle 改完焦点后置脏位
/// （[`TuiCore::take_focus_dirty`]），由宿主下一次进入 [`TuiBase`] 时经
/// [`TuiBase::flush_pending_focus_sync`] 把 `focused` 写回真实组件。所有会改动焦点的
/// `TuiBase` 入口（`set_focus` / `show_overlay` / `hide_overlay` / `handle_terminal_input` /
/// [`TuiBase::pump_pending_input`]）都会先刷新，因此任何入口之后观察到的焦点标志都是最新的。
pub struct TuiCore {
    overlay_stack: Vec<OverlayEntry>,
    focus_order_counter: u64,
    next_overlay_id: usize,
    focused: Option<FocusTarget>,
    overlay_focus_restore: OverlayFocusRestoreState,
    rendered_overlay_layouts: Vec<RenderedOverlayLayout>,
    /// 挂载状态：`isComponentMounted`（TS `getMountedRoots()` + `containsComponent`）。
    ///
    /// `addresses` 是当前挂载树里**所有**组件的地址（顶层 + 递归进 `Container` 的子项，
    /// 以及子类 hook 追加的根，如 alt screen 的 `layoutRoot`）；`focus_addresses` 记录每个
    /// [`FocusTarget`] 最近一次被聚焦时对应组件的地址，用来复现 TS 的**引用相等**身份判定
    /// （`FocusTarget` 只是索引，子项被移除/替换后同一个索引可能指向另一个组件）。
    mount: Rc<RefCell<MountState>>,
    /// 终端尺寸的**实时**读取（`isOverlayVisible` 每次读 `terminal.columns/rows`）。
    terminal_size: Rc<dyn Fn() -> (usize, usize)>,
    /// 渲染请求标志（与 `TuiBase` 的调度器共享）。
    render_requested: Rc<std::cell::Cell<bool>>,
    /// `hideCursor()` 的等价物（`TuiBase` 注入）。
    hide_cursor: Rc<dyn Fn()>,
    /// 是否已 `stop()`（与 `TuiBase` 共享）：`hideTerminalCursor()` 只在运行期写终端。
    stopped: Rc<std::cell::Cell<bool>>,
    /// 焦点变更后尚未把 `focused` 标志刷到真实组件上（overlay handle 置位，
    /// `TuiBase::flush_pending_focus_sync` 消费）。
    focus_dirty: bool,
    /// 焦点代次：每次 `setFocusInternal` 自增。`TuiBase` 用它判断"脱离焦点"是否仍然有效
    /// （TS 的 `focusedComponent` 只在 `setFocus` 时被替换）。
    focus_epoch: u64,
}

/// "已脱离挂载树但仍持有焦点"的子树（TS `focusedComponent` 的引用语义）。
///
/// TS 的 `removeChild` / `clear` 只改 `children` 数组，`focusedComponent` 仍指向被删组件：
/// 后续 `handleTerminalInput` 继续投递给它，`focused` 标志也保持不变。Rust 的
/// [`FocusTarget`] 是下标/路径，无法直接表示"不在树里的对象"，因此删除聚焦子树时把它
/// 原样保留在这里，输入分发与标志刷新都以它为准（见 [`TuiBase::reconcile_focus_after_removal`]）。
struct DetachedFocus {
    /// 被移出挂载树的子树（TS 里仍被外部引用，因此不会被回收）。
    component: Box<dyn Component>,
    /// 焦点在该子树里的下标路径（空 = 子树根）。
    path: Vec<u32>,
    /// 脱离时的焦点代次；焦点一旦被重新设置（[`TuiCore::focus_epoch`] 改变）即失效。
    epoch: u64,
}

/// TUI 基类（TS `TuiBase`）：overlay 栈、焦点状态机、渲染调度与输入分发。
///
/// 具体渲染器（`TuiMainScreen` / `TuiAltScreen`）持有本结构，在自己的 `doRender` 里调用
/// [`TuiBase::composite_overlays`]、[`TuiBase::apply_line_resets`]、
/// [`TuiBase::extract_cursor_position`]、[`TuiBase::resolve_fake_cursors`]，并实现 `Tui` trait。
pub struct TuiBase {
    /// 终端（与 overlay handle 共享）。
    pub terminal: Rc<RefCell<Box<dyn Terminal>>>,
    /// 顶层子组件（TS `children`）。
    pub children: Vec<Box<dyn Component>>,
    /// 布局根（TS `TuiAltScreen.layoutRoot`）。设置后它**取代** `children` 成为唯一的挂载根，
    /// 与 `tui-alt-screen.ts:339` 的 `getMountedRoots()` 一致；由 [`TuiBase::set_layout_root`] 维护。
    /// 主屏 TUI 永远不设置它。
    pub layout_root: Option<Box<dyn Component>>,
    /// 生命周期钩子（TS 的 `beforeTerminalStart` 等 protected 覆写点）。
    hooks: Option<Rc<RefCell<Box<dyn TuiLifecycleHooks>>>>,
    /// 退出恢复处理器是否已注册（对应 TS `process.on("exit", …)` 的挂/摘）。
    exit_restore_registered: bool,
    /// overlay 与焦点共享状态。
    core: Rc<RefCell<TuiCore>>,
    /// 调试键（Shift+Ctrl+D）回调。
    pub on_debug: Option<Box<dyn FnMut()>>,
    /// 硬件光标开关（`setShowHardwareCursor`）。
    pub show_hardware_cursor: bool,
    render_color_mode: crate::accessibility::RenderColorMode,
    prefer_hardware_cursor: bool,
    /// 内容收缩时是否清空多余行。
    pub clear_on_shrink: bool,
    /// 累计全量重绘次数（`fullRedraws`）。
    pub full_redraw_count: u64,
    /// 是否已 `stop()`。
    ///
    /// `TuiCore`（overlay/焦点状态机）也读它来决定 `hideTerminalCursor()` 是否真的写终端
    /// （TS `tui.ts:868` 的 `if (!this.stopped) this.terminal.hideCursor()`），因此经
    /// [`TuiBase::core`] 与具体渲染器共享。
    pub stopped: Rc<std::cell::Cell<bool>>,
    /// 调试/崩溃日志目录。
    pub log_directory: Option<String>,
    /// 终端明暗方案通知是否开启。
    pub terminal_color_scheme_notifications_enabled: bool,
    input_listeners: Vec<(InputListenerId, TuiInputListener)>,
    next_listener_id: usize,
    terminal_color_scheme_listeners: Vec<TerminalColorSchemeListener>,
    next_scheme_listener_id: usize,
    /// 未决颜色查询（与 [`TuiBase::query_terminal_colors_with_late_reply`] 返回的 future 共享）。
    pending_terminal_color_queries: Rc<RefCell<Vec<PendingTerminalColorQuery>>>,
    next_color_query_id: usize,
    render_requested: Rc<std::cell::Cell<bool>>,
    paste_wakeup: crate::stdin::PasteWakeup,
    /// Unified single-threaded motion scheduler (`TUI_MOTION_SPEC`).
    motion_scheduler: Rc<crate::motion::MotionScheduler>,
    immediate_render_scheduled: bool,
    last_render_at: f64,
    timer: Box<dyn Timer>,
    clock: Box<dyn Fn() -> f64>,
    /// `setCellDimensions` 的默认接收方（TS `consumeCellSizeResponse` 无条件调用的
    /// `terminal-image.ts` 里的 `setCellDimensions`）。
    ///
    /// TS 的 `TuiBase` 直接 import 该函数；Rust 侧保留注入点是为了便于测试替换，但**默认
    /// 已指向 `terminal_image::set_cell_dimensions`**——否则 `CSI 6;h;w t` 回复会被消费却
    /// 永远不更新全局单元格尺寸。宿主自行赋值可覆盖。
    pub cell_size_handler: Option<Box<dyn FnMut(usize, usize)>>,
    /// `getCapabilities().images` 的默认来源（TS `queryCellSize` 的 `if (!getCapabilities().images) return`）。
    ///
    /// 默认指向 `terminal_image::get_capabilities`，因此两个 TUI 类无需各自注入；宿主赋值可覆盖。
    pub images_capability: Option<Box<dyn Fn() -> bool>>,
    /// 终端输入队列（`Terminal::start` 的回调把数据推进来）。
    pending_input: Rc<RefCell<Vec<String>>>,
    /// overlay 栈变化时调用的渲染请求回调（实际渲染由具体 TUI 的循环负责）。
    redraw_requested: usize,
    /// 被移出挂载树但仍持有焦点的子树（TS `focusedComponent` 的引用语义）。
    detached_focus: Option<DetachedFocus>,
}

impl TuiBase {
    /// 构造（TS `constructor(terminal, showHardwareCursor?, logDirectory?)`）。
    pub fn new(
        terminal: Box<dyn Terminal>,
        show_hardware_cursor: Option<bool>,
        log_directory: Option<String>,
    ) -> Self {
        Self::with_shared_terminal(
            Rc::new(RefCell::new(terminal)),
            show_hardware_cursor,
            log_directory,
        )
    }

    pub(crate) fn with_shared_terminal(
        terminal: Rc<RefCell<Box<dyn Terminal>>>,
        show_hardware_cursor: Option<bool>,
        log_directory: Option<String>,
    ) -> Self {
        // `isOverlayVisible` 每次都读**实时**终端尺寸（TS `this.terminal.columns/rows`）。
        let terminal_size: Rc<dyn Fn() -> (usize, usize)> = {
            let terminal = Rc::clone(&terminal);
            Rc::new(move || {
                let terminal = terminal.borrow();
                (terminal.columns(), terminal.rows())
            })
        };
        let render_requested = Rc::new(std::cell::Cell::new(false));
        let hide_terminal = Rc::clone(&terminal);
        let hide_cursor: Rc<dyn Fn()> = Rc::new(move || {
            hide_terminal.borrow_mut().hide_cursor();
        });
        let stopped = Rc::new(std::cell::Cell::new(false));
        let mount = Rc::new(RefCell::new(MountState::default()));
        let core = Rc::new(RefCell::new(TuiCore::new(
            terminal_size,
            Rc::clone(&render_requested),
            hide_cursor,
            Rc::clone(&stopped),
            mount,
        )));
        let accessibility = crate::AccessibilityCapabilities::detect();
        TuiBase {
            terminal,
            children: Vec::new(),
            layout_root: None,
            hooks: None,
            exit_restore_registered: false,
            core,
            on_debug: None,
            show_hardware_cursor: show_hardware_cursor.unwrap_or(true),
            render_color_mode: crate::accessibility::RenderColorMode::detect(
                accessibility.color_policy,
            ),
            prefer_hardware_cursor: accessibility.prefer_hardware_cursor,
            clear_on_shrink: false,
            full_redraw_count: 0,
            stopped,
            log_directory,
            terminal_color_scheme_notifications_enabled: false,
            input_listeners: Vec::new(),
            next_listener_id: 0,
            terminal_color_scheme_listeners: Vec::new(),
            next_scheme_listener_id: 0,
            pending_terminal_color_queries: Rc::new(RefCell::new(Vec::new())),
            next_color_query_id: 0,
            render_requested,
            paste_wakeup: Default::default(),
            motion_scheduler: Rc::new(crate::motion::MotionScheduler::with_real_clock(
                crate::motion::MotionIntensity::default(),
            )),
            immediate_render_scheduled: false,
            last_render_at: 0.0,
            timer: Box::new(NoopTimer),
            clock: Box::new(monotonic_clock),
            // TS `consumeCellSizeResponse` 直接调 `setCellDimensions({ widthPx, heightPx })`；
            // 默认就指向 `terminal-image` 的实现（常量在 `terminal_image` 里）。
            cell_size_handler: Some(Box::new(|width_px, height_px| {
                set_cell_dimensions(CellDimensions {
                    width_px: width_px as f64,
                    height_px: height_px as f64,
                });
            })),
            // TS `queryCellSize` 直接读 `getCapabilities().images`。
            images_capability: Some(Box::new(|| get_capabilities().images.is_some())),
            pending_input: Rc::new(RefCell::new(Vec::new())),
            redraw_requested: 0,
            detached_focus: None,
        }
    }

    /// 共享核心状态（测试与具体渲染器使用）。
    pub fn core(&self) -> &Rc<RefCell<TuiCore>> {
        &self.core
    }

    /// Shared unified [`MotionScheduler`](crate::motion::MotionScheduler) attached to this TUI.
    pub fn motion_scheduler(&self) -> Rc<crate::motion::MotionScheduler> {
        Rc::clone(&self.motion_scheduler)
    }

    /// Replace the attached [`MotionScheduler`](crate::motion::MotionScheduler)
    /// (for injecting a deterministic `FakeClock` scheduler in tests or sharing across modes).
    pub fn set_motion_scheduler(&mut self, scheduler: Rc<crate::motion::MotionScheduler>) {
        self.motion_scheduler = scheduler;
    }

    /// Earliest relative wakeup delay (in milliseconds) from the attached
    /// [`MotionScheduler`](crate::motion::MotionScheduler), or `None` when stopped, idle,
    /// hidden, or in `Static` intensity. Returns `Some(0)` when an animation frame is due now.
    pub fn motion_next_deadline_ms(&self) -> Option<u64> {
        if self.stopped.get() {
            return None;
        }
        let deadline_ms = self.motion_scheduler.next_deadline_ms()?;
        let now_ms = self.motion_scheduler.clock().now_ms();
        let remaining_ms = (deadline_ms - now_ms).max(0.0);
        if !remaining_ms.is_finite() {
            return None;
        }
        Some(remaining_ms.ceil().min(u64::MAX as f64) as u64)
    }

    /// 渲染请求标志的共享句柄。
    ///
    /// TS 的 `ScrollView` 在布局时保存 `() => this.requestRender()`、`AltScreenFlashContainer`
    /// 在构造时保存同一回调；Rust 的组件回调是 `'static` 闭包，不能借用宿主，因此把
    /// `TuiBase.renderRequested` 的 `Rc<Cell<bool>>` 交给它们，让回调与
    /// `TuiBase::request_render(false)` 一样置位宿主的调度标志。
    pub fn render_requested_handle(&self) -> Rc<std::cell::Cell<bool>> {
        Rc::clone(&self.render_requested)
    }

    /// `getFocusedComponent`。
    ///
    /// TS 返回组件引用；Rust 的 [`FocusTarget`] 只能表示挂载树里的位置。焦点指向一个已被
    /// 移出挂载树的组件（`DetachedFocus`）时返回 `None`——调用方无法把这个"位置"交给
    /// 另一个 TUI。
    pub fn focused_component(&self) -> Option<FocusTarget> {
        if self.detached_focus_active() {
            return None;
        }
        self.core.borrow().focused()
    }

    /// `hasOverlayEntries`（含隐藏项）。
    pub fn has_overlay_entries(&self) -> bool {
        self.core.borrow().has_overlay_entries()
    }

    /// `fullRedraws`。
    pub fn full_redraws(&self) -> u64 {
        self.full_redraw_count
    }

    /// `getShowHardwareCursor`。
    pub fn get_show_hardware_cursor(&self) -> bool {
        self.show_hardware_cursor || self.prefer_hardware_cursor
    }

    /// `getClearOnShrink`。
    pub fn get_clear_on_shrink(&self) -> bool {
        self.clear_on_shrink
    }

    /// 兼容入口：尺寸由 [`TuiBase::terminal`] 实时读取，这里只记为一次渲染尺寸同步。
    ///
    /// TS 的 `isOverlayVisible` 每次都读 `terminal.columns/rows`（`tui.ts:925-931`），没有缓存；
    /// Rust 侧同样直接读终端，因此本方法不再影响 `visible()` 判定，保留只是为了源码兼容。
    pub fn set_terminal_size(&mut self, _columns: usize, _rows: usize) {}
}

#[cfg(test)]
mod tests;
