//! tui-alt-screen.ts：备用屏（全屏）TUI。
//!
//! 持有 [`TuiBase`] 的 overlay/焦点状态机，自己实现视口渲染（布局 → 跟随末尾提示 → overlay
//! 合成 → 高度裁剪 → 选择高亮 → flash → 光标提取 → 行重置 → 全量/差分判定 → WezTerm 三遍
//! 图片 → 写出 → 快照），以及鼠标路由、文本选择、滚动条、搜索与 Kitty 图片缓存。
//!
//! ## 与 TS 的表示差异
//!
//! 1. **隐式子文档**：TS 的 `implicitDocument` 是捕获 `this` 的普通对象（`render`/`handleMouse`
//!    直接调用 `super`）。Rust 无法让组件回调借用宿主，因此用一个 `DocumentComponent`
//!    承载"按 `TuiBase.render`/`handleMouse` 语义渲染子项"的行为：渲染/鼠标派发期间把
//!    `TuiBase.children` 临时移进该文档（`TuiAltScreen::swap_children_into_document`），
//!    结束后再移回。`TuiBase.children` 始终是宿主看到的挂载列表（TS 的 `children` 数组），
//!    [`Tui::children`] 因此可以直接读写、并在 TUI 之间迁移组件（`switchTuiMode`）。
//! 2. **定时器**：TS 的 `setInterval`（选择自动滚动）、`setTimeout`（flash、滚动条自动隐藏）
//!    改成惰性截止时间，由 [`TuiAltScreen::render_decision`] 在宿主渲染循环里轮询/结算
//!    （见 [`crate::flash`]、[`ScrollLayoutState::poll_timers`] 与
//!    `TuiAltScreen::selection_auto_scroll_deadline`）。结算发生在帧开始前（`render_now`），
//!    且不补发重绘请求：一次到期只产生一帧（TS 的定时器回调只 `requestRender()` 一次）。
//! 3. **`copySelection` 回调**：TS 返回 `Promise<boolean | string>`；Rust 渲染器没有执行器，
//!    改为 **完成回调** 模型（[`CopySelectionDone`]）：宿主可以异步完成剪贴板写入，完成时调用
//!    `done(result)`，TuiAltScreen 在那一刻 flash `Copied!`/错误并请求一帧（等同 TS `await`
//!    之后的行为，UI 不阻塞）。同步实现的宿主返回 [`CopySelectionDispatch::Ready`]。
//!    [`TuiAltScreen::copy_active_selection_to_clipboard`] 因此返回
//!    [`CopySelectionStatus`]：同步结果窗口（TS `Promise<boolean>` 的同步快照）或 `Pending`；
//!    需要 TS `await` 的 bool 时用 [`TuiAltScreen::copy_active_selection_to_clipboard_with`]
//!    接收完成回调。
//! 4. **输入入口**：TS 把 `handleViewportInput` 注册成 input listener；Rust 的 listener 是
//!    `'static` 闭包，无法调用 `&mut self` 方法。因此 [`TuiAltScreen::handle_terminal_input`]
//!    先跑视口输入、再交给 [`TuiBase::handle_terminal_input`]（等价于 listener 在聚焦组件之前
//!    运行）。
//! 5. **鼠标焦点解析**：TS 的 `result.target.component` 与 `result.focusTarget` 是组件引用；
//!    Rust 的布局盒子与容器句柄是同一底层组件的不同代理对象，地址不能直接互相解析。这里在
//!    挂载树上按"底层共享组件地址"反查 [`FocusTarget`]（`alt_focus_target_of_address` /
//!    `alt_focus_target_of_shared`），语义等价。鼠标重放目标另用分发链（`MouseDispatchTrace`）
//!    记录**最内层**接收者（见 `tui.rs` 模块文档第 1 条偏差）。
//!
//! ## 谁在驱动
//!
//! - `kiana-interactive/src/tui_renderer.rs` 的 `InteractiveRenderer::Fullscreen` 持有本类型：
//!   轮询循环调用 [`TuiAltScreen::pump_pending_input`]，再由
//!   [`TuiAltScreen::take_render_decision_now`] 判定是否调用 [`Tui::render_now`]。
//! - 终端输入由宿主转交 [`TuiAltScreen::handle_terminal_input`]；停止时调用 [`Tui::stop`]。
//! - 扩展层（`kiana-extensions/src/ui/mod.rs`）通过 `Component::as_any` 向下转型取
//!   [`TuiAltScreen::terminal`]。
//!
//! ## 一次渲染的执行顺序
//!
//! 1. [`TuiAltScreen::render_decision`] 先取 `TuiBase` 的重绘决策，非 `Idle` 时直接返回；
//!    仅当它为 `Idle` 时才检查 flash、选择自动滚动与滚动视图定时器，取最早的 `Wait` 或
//!    返回 `Now`（`TuiBase` 的 `Wait`/`Now` 优先于所有定时器的截止时间）。
//! 2. [`Tui::render_now`] 先把到期的选择自动滚动、flash、滚动条定时器推进到当前时刻，
//!    再调用内部方法 `do_render`。
//! 3. `do_render`：渲染布局帧（搜索选中行变化时重排一次）→ 去掉 OSC 133 区域前缀 →
//!    解析伪光标 → 搜索高亮 → 跟随末尾提示 → overlay 合成 → 只保留底部 `height` 行 →
//!    选择高亮 → flash → 提取光标 → 行重置与按宽度截断 → 与上一帧逐行比较 →
//!    （Kitty）图片缓存处理 → 拼同步输出并写出 → 把本帧记为 `previous_screen`/`current_layout`。
//! 4. 帧内由内部组件触发的重绘请求（`pending_render`）在帧末合并为一次新的重绘请求。
//!
//! ## 输入与鼠标
//!
//! - [`TuiAltScreen::handle_terminal_input`] 先推进选择自动滚动，再按固定顺序跑视口输入
//!   （焦点事件 → 滚轮 → SGR 鼠标 → 其它鼠标序列 → 搜索/翻页/滚动快捷键）；被视口消费的
//!   输入不会交给 `TuiBase`。
//! - 未被消费的输入交给 [`TuiBase::handle_terminal_input`]（终端配色/尺寸回复、输入监听器、
//!   全局调试键、聚焦组件），随后把搜索输入组件排队的 query 交给 `update_search_query`
//!   记录；真正的索引检索与选中项计算在下一帧的 `refresh_search`（`do_render` 内）进行。
//! - 鼠标坐标在解析时统一转成 0 基：SGR 的 `x`/`y` 字段是 1 基（解析时减 1），
//!   X10 兼容格式的字节值减 33 得到 0 基。
//!
//! ## 注意事项
//!
//! - `TuiBase.children` 是宿主看到的挂载列表；渲染与鼠标派发期间它会被临时移进
//!   `DocumentComponent`（`swap_children_into_document`），结束后移回。`with_document_children`
//!   没有 panic guard：闭包 panic 时恢复不会执行，子组件会留在文档里。
//! - 定时器全部是"截止时间 + 宿主轮询"，没有后台线程；到期效果依赖宿主调用
//!   `render_now` / `render_decision` 等入口来推进。
//! - 状态通过 `Rc<RefCell<…>>` 共享，本类型不是 `Send`/`Sync`，只能在 UI 线程使用
//!   （与 `tui.rs` 的单线程前提一致）。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use indexmap::IndexMap;

use crate::alt_screen_search::{
    AltScreenSearchComponent, AltScreenSearchIndex, AltScreenSearchMatch,
    get_alt_screen_search_match_key,
};
use crate::components::scroll_view::{ScrollView, ScrollViewFollow, ScrollViewOptions};
use crate::components::stack::{SharedHandle, wrap_child};
use crate::flash::AltScreenFlashContainer;
use crate::keybindings::get_keybindings;
use crate::keys::is_key_release;
use crate::layout::{
    LayoutBox, LayoutFrame, ScrollbarGeometry, get_layout_boxes_at, get_scroll_view_box,
    get_scroll_views_at, get_scrollbar_geometry, get_scrollbar_geometry_with, render_layout_frame,
};
use crate::layout_node::{ScrollLayoutState, ScrollViewControl, SharedComponent};
use crate::terminal_image::{
    ImageProtocol, TerminalCapabilities, delete_all_kitty_images, delete_all_kitty_placements,
    delete_kitty_image, get_capabilities, get_kitty_image_placement,
    get_kitty_image_placement_rows, is_image_line, set_capabilities,
};
use crate::text::{
    AnsiCode, extract_ansi_code, get_grapheme_cell_range, get_osc8_link_at_column,
    get_word_segments, slice_by_column, strip_terminal_sequences, trim_end_js, trim_js,
    truncate_to_width, visible_width,
};
use crate::tui::{
    CURSOR_MARKER, Component, FocusPath, FocusTarget, Focusable, MouseDispatchTrace,
    MouseFocusTarget, OverlayAnchor, OverlayHandle, OverlayMarginValue, OverlayOptions,
    RenderDecision, SizeValue, Tui, TuiBase, TuiInputListener, TuiInputListenerResult,
    TuiLifecycleHooks, TuiMode, TuiMouseButton, TuiMouseDispatchTarget, TuiMouseEvent,
    TuiMouseEventResult, TuiMouseEventType, TuiStopOptions, ViewportTui,
    begin_mouse_dispatch_trace, composite_tui_line, dispatch_mouse_event, retarget_mouse_event,
    take_mouse_dispatch_trace,
};
use crate::wheel::{WheelScrollAccelerator, WheelScrollLines};

mod input;
mod kitty;
mod mouse;
mod mouse_capture;
mod mouse_dispatch;
mod proxies;
mod render;
mod search;
mod selection;
mod selection_gesture;
mod state;
mod traits;
mod types;

use kitty::CachedKittyImage;
use mouse::{
    ScrollToEndIndicatorRect, ScrollbarDrag, SgrMouseEvent, is_mouse_sequence,
    parse_sgr_mouse_event, parse_wheel_event, run_best_effort,
};
use mouse_dispatch::{ComponentClick, MouseTarget};
use proxies::{
    ComponentIdentity, DocumentComponent, SharedProxy, find_component_path, focus_path_from,
    shared_identity, shared_value_address,
};
use render::strip_osc133_zone_prefix;
use search::ActiveSearch;
use selection::{SelectionPoint, SelectionRange, same_scroll_view};
use selection_gesture::{ClickTarget, SelectionGranularity, grapheme_end_at, grapheme_start_at};
use state::AltState;
use traits::AltScreenHooks;
pub use types::{
    AltStyleFn, CopySelectionDispatch, CopySelectionDone, CopySelectionFn, CopySelectionResult,
    CopySelectionStatus, OpenUrlFn, RightClickPasteFn, ScrollToEndIndicatorFn,
    SearchNavigationButtonStyle, TuiAltScreenOptions,
};

// ---------------------------------------------------------------------------
// 常量（**逐字**，`spec/tui-core.md` §2.13.1）
// ---------------------------------------------------------------------------

const ENTER_ALT_SCREEN: &str = "\x1b[?1049h";
const EXIT_ALT_SCREEN: &str = "\x1b[?1049l";
const DISABLE_AUTOWRAP: &str = "\x1b[?7l";
const ENABLE_AUTOWRAP: &str = "\x1b[?7h";
// 两个启用序列都带 `?1004h`（焦点上报），因此 `FOCUS_IN`/`FOCUS_OUT` 会出现在输入流里；
// `DISABLE_MOUSE` 同时关闭按键、motion、焦点上报与 SGR 扩展。
const ENABLE_BUTTON_MOTION_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1004h\x1b[?1006h";
const ENABLE_ALL_MOTION_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1004h\x1b[?1006h";
const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1004l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
const FOCUS_IN: &str = "\x1b[I";
const FOCUS_OUT: &str = "\x1b[O";
const BEGIN_SYNCHRONIZED_OUTPUT: &str = "\x1b[?2026h";
const END_SYNCHRONIZED_OUTPUT: &str = "\x1b[?2026l";
const PAGE_SCROLL_OVERLAP: usize = 4;
const ALT_WHEEL_SCROLL_MULTIPLIER: f64 = 5.0;
// 不可见 Kitty 图片缓存的上限：条目数、传输字节数、估算解码字节数任一超出即按 LRU 淘汰
// （见 `prepare_kitty_screen`）。
const MAX_CACHED_OFFSCREEN_KITTY_IMAGES: usize = 16;
const MAX_CACHED_OFFSCREEN_KITTY_TRANSMISSION_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHED_OFFSCREEN_KITTY_DECODED_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
const DOUBLE_CLICK_INTERVAL_MS: u128 = 500;
const COPY_ERROR_FLASH_DURATION_MS: f64 = 5000.0;
const AUTO_SCROLL_INTERVAL_MS: u64 = 50;
// iTerm2 默认的"词字符"集合（`/ - + \ ~ _ .` 本身可作为连接符）。
const TERMINAL_WORD_SELECTION_JOINERS: [&str; 7] = ["/", "-", "+", "\\", "~", "_", "."];

// ---------------------------------------------------------------------------
// TuiAltScreen
// ---------------------------------------------------------------------------

/// 带可滚动、应用自管视口的备用屏 TUI（TS `TuiAltScreen`）。
///
/// 职责边界：
/// - 本类型自己实现备用屏进出、布局帧渲染与差分、鼠标路由（搜索按钮 → overlay → 跟随末尾
///   提示/滚动条 → 布局 → 文本选择）、文本选择与复制、搜索 overlay、Kitty 图片缓存。
/// - 子组件列表、overlay 栈、焦点状态机、输入监听器、终端颜色查询与重绘标志都委托
///   [`TuiBase`]；两者仅在 `stop` 阶段通过 `AltScreenHooks`（`beforeTerminalStop` 与退出恢复
///   前缀/后缀）协作，`start` 的进入序列由 `before_terminal_start_alt` 直接写出。钩子只能访问
///   共享状态，不能在 `TuiBase` 借用期间再借用宿主。
pub struct TuiAltScreen {
    /// overlay/焦点/输入/子组件等共用状态机；本类型只在其上增加视口行为。
    base: TuiBase,
    state: Rc<RefCell<AltState>>,
    /// 隐式子文档（TS `implicitDocument` 的替身）；它是 `implicit_root` 里主滚动视图的被滚
    /// 动子组件，渲染/鼠标派发期间临时持有 `TuiBase.children`。
    document: Rc<RefCell<DocumentComponent>>,
    /// 隐式主滚动视图的状态；没有布局根时，滚动/搜索/选择都退回它。
    implicit_state: Rc<dyn ScrollLayoutState>,
    /// 包住隐式滚动视图的布局句柄；没有布局根时作为布局渲染的根。
    implicit_root: SharedComponent,
    /// `TuiBase.renderRequested` 的共享句柄（内部重绘回调与 [`TuiAltScreen::render_decision`] 共用）。
    render_requested: Rc<Cell<bool>>,
    /// 滚轮行数换算器（含 `Auto` 模式的加速状态）。
    wheel_scroll: WheelScrollAccelerator,
    search_match_style: AltStyleFn,
    search_current_match_style: AltStyleFn,
    search_navigation_button_style: SearchNavigationButtonStyle,
    scroll_to_end_indicator: Option<ScrollToEndIndicatorFn>,
    open_url: Option<OpenUrlFn>,
    on_right_click_paste: Option<RightClickPasteFn>,
    copy_on_select: bool,
    input_controls: Box<input::InputControls>,
    /// 测试钩子：覆盖 `process.platform`（TS 测试用 `Object.defineProperty` 改平台）。
    platform_override: Option<String>,
}

impl TuiAltScreen {
    /// `constructor(terminal, showHardwareCursor?, logDirectory?, options = {})`。
    ///
    /// `show_hardware_cursor` / `log_directory` 原样交给 [`TuiBase::new`]；`options` 的缺省值在
    /// 构造时求值一次，之后修改原选项对象不影响本实例。
    ///
    /// 构造会建立：
    /// - 隐式子文档与包住它的主滚动视图（`follow: End`、`primary: true`）：未调用
    ///   [`ViewportTui::set_layout_root`] 时，布局、滚动、搜索都走这条兜底链路；
    /// - 共享的 `renderRequested` 句柄与 flash 容器：内部组件（滚动视图、flash）请求重绘时
    ///   同时置 `pending_render`（帧内合并）与 `TuiBase.renderRequested`（宿主唤醒）；
    /// - `AltScreenHooks`：在 `TuiBase::stop` 的 `beforeTerminalStop` 阶段写退出清理序列；
    /// - `base.images_capability`：查询 cell size 时读 [`get_capabilities`] 的 `images` 字段。
    ///
    /// 选项缺省值：滚轮固定 1 行、鼠标捕获开启、复制选中开启、搜索高亮使用默认 SGR 样式
    /// （见 [`TuiAltScreenOptions`] 各字段）。构造没有错误返回：内部
    /// [`ScrollView::from_shared`] 使用固定的合法选项（垂直轴），只有内部不变量被破坏时才会
    /// panic。
    pub fn new(
        terminal: Box<dyn crate::terminal_colors::Terminal>,
        show_hardware_cursor: Option<bool>,
        log_directory: Option<String>,
        options: TuiAltScreenOptions,
    ) -> Self {
        let mut base = TuiBase::new(terminal, show_hardware_cursor, log_directory);

        // TS 的 `ScrollView` / `AltScreenFlashContainer` / `renderLayoutFrame` 回调都调用
        // `this.requestRender()`。Rust 的 `'static` 闭包不能借用宿主，因此把
        // `TuiBase.renderRequested` 的共享句柄交给它们，让内部重绘请求真正到达宿主的
        // 渲染循环（`pending_render` 只用于同一帧内的合并）。
        let render_requested = base.render_requested_handle();
        let pending_render = Rc::new(Cell::new(false));
        let internal_request_render: Rc<dyn Fn()> = {
            let pending = Rc::clone(&pending_render);
            let render_requested = Rc::clone(&render_requested);
            Rc::new(move || {
                pending.set(true);
                render_requested.set(true);
            })
        };
        let flashes = Rc::new(RefCell::new(AltScreenFlashContainer::new(Rc::clone(
            &internal_request_render,
        ))));
        let state = {
            let mut state = AltState::new(Rc::clone(&flashes), options.mouse.unwrap_or(true));
            state.pending_render = Rc::clone(&pending_render);
            Rc::new(RefCell::new(state))
        };

        // 隐式文档（TS `implicitDocument`）：`TuiBase.children` 保存真实子组件；渲染与鼠标
        // 派发期间临时把子组件移进本对象（见 [`TuiAltScreen::swap_children_into_document`]）。
        let document: Rc<RefCell<DocumentComponent>> =
            Rc::new(RefCell::new(DocumentComponent::new()));
        let document_shared: SharedComponent = document.clone();

        let implicit_scroll_view = ScrollView::from_shared(
            Rc::clone(&document_shared),
            ScrollViewOptions {
                follow: Some(ScrollViewFollow::End),
                primary: Some(true),
                ..Default::default()
            },
        )
        .expect("ScrollView options are valid");
        implicit_scroll_view.set_request_render(Some(Rc::clone(&internal_request_render)));
        let implicit_state: Rc<dyn ScrollLayoutState> = implicit_scroll_view.state();
        let (implicit_root, _implicit_box) = wrap_child(Box::new(implicit_scroll_view));

        // TS 的 `TuiBase.queryCellSize()` 直接读 `getCapabilities().images`；Rust 骨架把它
        // 做成注入点（`images_capability`）。
        base.images_capability = Some(Box::new(|| get_capabilities().images.is_some()));
        base.set_lifecycle_hooks(Box::new(AltScreenHooks {
            state: Rc::clone(&state),
            terminal: Rc::clone(&base.terminal),
        }));

        let wheel_scroll = match options.wheel_scroll_lines {
            None => WheelScrollAccelerator::new(WheelScrollLines::Fixed(1.0), true),
            Some(WheelScrollLines::Auto) => WheelScrollAccelerator::with_platform_default(),
            Some(fixed) => WheelScrollAccelerator::new(fixed, true),
        };
        let search_match_style: AltStyleFn = options
            .search_match_style
            .unwrap_or_else(|| Rc::new(|text: &str| format!("\x1b[4m{text}\x1b[24m")));
        let search_current_match_style: AltStyleFn = options
            .search_current_match_style
            .unwrap_or_else(|| Rc::new(|text: &str| format!("\x1b[1;7m{text}\x1b[22;27m")));
        let search_navigation_button_style: SearchNavigationButtonStyle = options
            .search_navigation_button_style
            .unwrap_or_else(|| Rc::new(|text: &str, _hovered: bool| text.to_string()));
        let copy_on_select = options.copy_on_select.unwrap_or(true);

        TuiAltScreen {
            base,
            state,
            document,
            implicit_state,
            implicit_root,
            render_requested,
            wheel_scroll,
            search_match_style,
            search_current_match_style,
            search_navigation_button_style,
            scroll_to_end_indicator: options.scroll_to_end_indicator,
            open_url: options.open_url,
            on_right_click_paste: options.on_right_click_paste,
            copy_on_select,
            input_controls: Box::new(input::InputControls::new(options.copy_selection)),
            platform_override: None,
        }
    }

    // -- 终端辅助 ---------------------------------------------------------

    fn terminal_columns(&self) -> usize {
        self.base.terminal.borrow().columns()
    }

    fn terminal_rows(&self) -> usize {
        self.base.terminal.borrow().rows()
    }

    fn terminal_write(&self, data: &str) {
        self.base.terminal.borrow_mut().write(data);
    }

    // -- 公开视口 API -----------------------------------------------------

    /// `viewportTop`：主滚动视图的 `scrollTop`（行）。
    ///
    /// 没有布局帧时读隐式滚动视图（初始为 0）。
    pub fn viewport_top(&self) -> usize {
        self.primary_scroll_state().scroll_top()
    }

    /// `isFollowingOutput`：主滚动视图配置了 `followEnd` 且当前确实停在末尾。
    ///
    /// 没有布局帧时读隐式滚动视图；没有控制面的滚动状态返回 `false`。
    pub fn is_following_output(&self) -> bool {
        self.primary_scroll_state()
            .scroll_view_control()
            .map(ScrollViewControl::is_following_end)
            .unwrap_or(false)
    }

    /// `setWheelScrollLines(lines)`：替换换算规则并重置滚轮加速状态（同 TS `setLines` 的
    /// `reset()`），下一次滚轮事件从"单格一行"重新开始计算速度。
    pub fn set_wheel_scroll_lines(&mut self, lines: WheelScrollLines) {
        self.wheel_scroll.set_lines(lines);
    }

    /// `getCopyOnSelect()`。
    pub fn get_copy_on_select(&self) -> bool {
        self.copy_on_select
    }

    /// 测试钩子：宿主可见的重绘请求标志（`TuiBase.renderRequested` 的共享句柄）。
    ///
    /// 用于断言"一次定时器到期只排一帧"：帧内结算不得把标志重新置起。
    #[doc(hidden)]
    pub fn render_requested_handle(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.render_requested)
    }

    /// `setCopyOnSelect(enabled)`。
    pub fn set_copy_on_select(&mut self, enabled: bool) {
        self.copy_on_select = enabled;
    }

    /// 测试钩子：覆盖平台判定（TS 测试直接改 `process.platform`）。
    #[doc(hidden)]
    pub fn set_platform_override(&mut self, platform: Option<&str>) {
        self.platform_override = platform.map(str::to_string);
    }

    /// 当前平台（测试覆盖优先；缺省映射到 Node 的 `process.platform` 命名）。
    fn platform(&self) -> &str {
        self.platform_override
            .as_deref()
            .unwrap_or(if cfg!(windows) {
                "win32"
            } else {
                std::env::consts::OS
            })
    }

    /// 终端句柄（TS 的公开 `terminal` 字段）。
    pub fn terminal(&self) -> &Rc<RefCell<Box<dyn crate::terminal_colors::Terminal>>> {
        &self.base.terminal
    }

    /// 底层 [`TuiBase`]（overlay/焦点/调试状态；与 [`crate::main_screen::TuiMainScreen::base`]
    /// 同形，供 holder 读取 `onDebug` / `hasOverlayEntries`）。
    pub fn base(&self) -> &TuiBase {
        &self.base
    }

    /// 底层 [`TuiBase`] 的可变视图。
    pub fn base_mut(&mut self) -> &mut TuiBase {
        &mut self.base
    }

    /// `fullRedraws`（全量重绘累计次数）。
    pub fn full_redraws(&self) -> u64 {
        self.base.full_redraws()
    }

    /// `setShowHardwareCursor(enabled)`。
    pub fn set_show_hardware_cursor(&mut self, enabled: bool) {
        self.base.set_show_hardware_cursor(enabled);
    }

    /// `getShowHardwareCursor()`。
    pub fn get_show_hardware_cursor(&self) -> bool {
        self.base.get_show_hardware_cursor()
    }

    /// `setClearOnShrink(enabled)`。
    pub fn set_clear_on_shrink(&mut self, enabled: bool) {
        self.base.set_clear_on_shrink(enabled);
    }

    /// `getClearOnShrink()`。
    pub fn get_clear_on_shrink(&self) -> bool {
        self.base.get_clear_on_shrink()
    }

    /// 取出终端输入队列（不分发）。
    pub fn drain_pending_input(&mut self) -> Vec<String> {
        self.base.drain_pending_input()
    }

    /// 进程退出兜底恢复（TS `process.on("exit", exitRestoreHandler)`；宿主在收尾时调用）。
    pub fn run_exit_restore_handler(&mut self) {
        self.base.run_exit_restore_handler();
    }

    /// `getScreenLines()`：最后一帧写出的屏幕行。
    ///
    /// 返回的是 `do_render` 处理后的结果（已做伪光标解析、行重置与按终端宽度截断），不是
    /// 组件的原始 `render` 输出；首次渲染前或强制重绘重置后为空。
    pub fn get_screen_lines(&self) -> Vec<String> {
        self.state.borrow().previous_screen.clone()
    }

    /// `setLayoutRoot(component)`。
    ///
    /// 新布局句柄的值地址与当前保存的句柄相同时直接返回，不做重挂载；改变或清空布局根会
    /// 丢弃 `current_layout` 并请求一帧。`None` 表示回到隐式子文档渲染
    /// （`TuiBase.children`）。
    pub fn set_layout_root_component(&mut self, component: Option<Box<dyn Component>>) {
        let previous_root = self.state.borrow().layout_root_shared.clone();
        let previous_value = previous_root.as_ref().map(shared_value_address);
        let (shared, handle) = match component {
            Some(component) => {
                let (layout_shared, handle) = wrap_child(component);
                let next_value = shared_value_address(&layout_shared);
                if previous_value == Some(next_value) {
                    return;
                }
                (Some(layout_shared), Some(handle))
            }
            None => (None, None),
        };
        self.base.set_layout_root(handle);
        {
            let mut state = self.state.borrow_mut();
            state.layout_root_shared = shared;
            state.current_layout = None;
        }
        self.request_render(false);
    }

    /// `flash(message, durationMs?)`：在屏幕顶部显示一条瞬时消息并请求一帧。
    ///
    /// `duration_ms` 为 `None` 时用 flash 容器的默认 1000 ms；到期由
    /// [`TuiAltScreen::render_decision`] 通过 `next_deadline` 发现并驱动渲染，条目在
    /// `render_now` 的 `settle_expired`（或 flash 容器 `render`）中移除。
    pub fn flash(&mut self, message: &str, duration_ms: Option<f64>) {
        self.state
            .borrow()
            .flashes
            .borrow_mut()
            .flash(message, duration_ms);
        self.base.request_render(false);
    }

    /// 以共享句柄添加子组件（TS 里 `addChild(component)` 之后调用方仍持有同一对象）。
    ///
    /// 用 `SharedProxy` 包装：渲染/输入/鼠标/焦点都转发到底层组件，但代理没有独立的
    /// `focused` 镜像（直接写底层组件），因此调用方持有的句柄与 TUI 看到的是同一组件。
    pub fn add_child_shared(&mut self, component: SharedComponent) {
        self.base.add_child(Box::new(SharedProxy::new(component)));
    }

    /// `scrollBy(lines)`：作用于主滚动视图（没有布局帧时为隐式滚动视图）；正数向下。
    ///
    /// 即使当前没有控制面也会请求一帧。
    pub fn scroll_by(&mut self, lines: isize) {
        let scroll_view = self.primary_scroll_state();
        if let Some(control) = scroll_view.scroll_view_control() {
            control.scroll_by(lines as f64);
        }
        self.request_render(false);
    }

    /// `scrollToTop()`：主滚动视图回到顶部并请求一帧。
    pub fn scroll_to_top(&mut self) {
        let scroll_view = self.primary_scroll_state();
        if let Some(control) = scroll_view.scroll_view_control() {
            control.scroll_to_start();
        }
        self.request_render(false);
    }

    /// `scrollToBottom()`：主滚动视图滚到末尾并请求一帧（跟随末尾的滚动视图借此恢复跟随）。
    pub fn scroll_to_bottom(&mut self) {
        let scroll_view = self.primary_scroll_state();
        if let Some(control) = scroll_view.scroll_view_control() {
            control.scroll_to_end();
        }
        self.request_render(false);
    }

    /// 焦点目标解析（TS 的 `setFocus(component)` 在 Rust 侧的入口）。
    ///
    /// 返回该共享组件在挂载树里的 [`FocusTarget`]；调用方再交给 [`Tui::set_focus`]。
    ///
    /// 查找顺序：显式布局根 → `TuiBase.children`。不搜索隐式子文档——该方法用于宿主代码，
    /// 此时子组件在 `TuiBase.children` 里；布局/鼠标派发期间的文档内查找由
    /// `alt_focus_target_of_shared` 负责。组件未挂载时返回 `None`。
    pub fn focus_target_of_component(&self, component: &SharedComponent) -> Option<FocusTarget> {
        let (value, underlying) = shared_identity(component);
        if let Some(root) = self.base.layout_root.as_ref()
            && let Some(path) = find_component_path(root.as_ref(), value, underlying)
        {
            return Some(FocusTarget::LayoutRoot {
                path: focus_path_from(path),
            });
        }
        for (index, child) in self.base.children.iter().enumerate() {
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

    /// `getPrimaryScrollView()`。
    fn primary_scroll_state(&self) -> Rc<dyn ScrollLayoutState> {
        self.state
            .borrow()
            .current_layout
            .as_ref()
            .and_then(|layout| layout.primary_scroll_view.clone())
            .unwrap_or_else(|| Rc::clone(&self.implicit_state))
    }
}
