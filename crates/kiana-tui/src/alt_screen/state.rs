//! 保存备用屏渲染快照、布局、搜索与鼠标手势的共享状态。
//! 备用屏各功能模块及生命周期钩子共用此状态。

use super::*;

// ---------------------------------------------------------------------------
// 内部状态
// ---------------------------------------------------------------------------

/// 共享状态（TuiAltScreen 与生命周期钩子共用）。
///
/// TS 的钩子是子类方法（可直接访问全部字段）；Rust 的钩子对象无法借用宿主，因此把钩子
/// 需要的渲染/选择状态放进 `Rc<RefCell<AltState>>`。
///
/// 字段按用途分组：
/// - 渲染快照：`previous_screen` 及其宽高用于逐行差分与全量重绘判定；`current_layout` 是最近
///   一帧的布局帧，滚动、搜索、选择、滚动条都从它取盒子和内容行；`last_document` 是退出备用屏
///   时写到主屏的内容。
/// - 终端/图片：`alt_screen_active` 表示是否已进入备用屏；`uploaded_kitty_images` 的迭代顺序
///   就是淘汰顺序（命中会移到末尾，见 `prepare_kitty_screen`）。
/// - 文本选择：`selection_anchor` 与 `selection_focus` 两点确定区间；`selection_granularity`
///   与 `selection_initial_range` 支持双击/三击后拖动扩展；`selection_press_active` 表示左键
///   按下尚未松开。
/// - 鼠标手势：`mouse_capture`（组件在结果里请求 capture）与 `mouse_press_target`（当前按下的
///   组件目标）优先于 overlay/布局命中测试。
/// - 搜索：`active_search` 持有搜索 overlay 与索引；`pending_query` 是输入组件回调排队的查询，
///   避免在组件回调期间再次借用 `TuiAltScreen`。
/// - 定时器：`pending_render` 只做同一帧内的重绘合并；真正唤醒宿主的是 `TuiBase.renderRequested`。
pub(super) struct AltState {
    /// 上一帧写出的最终行（差分基准；没有滚动视图时也是选择文本的来源）。
    pub(super) previous_screen: Vec<String>,
    pub(super) screen_selection: Vec<crate::selection_metadata::SelectionMetadata>,
    /// 退出备用屏且不保留屏幕时写出的文档行（主屏恢复内容）。
    pub(super) last_document: Vec<String>,
    pub(super) previous_screen_width: usize,
    pub(super) previous_screen_height: usize,
    /// 显式布局根的布局句柄；`None` 表示使用隐式子文档。
    pub(super) layout_root_shared: Option<SharedComponent>,
    /// 最近一帧的布局帧（尚未渲染或刚被重置时为 `None`）。
    pub(super) current_layout: Option<LayoutFrame>,
    pub(super) alt_screen_active: bool,
    pub(super) mouse_enabled: bool,
    pub(super) image_protocol: Option<ImageProtocol>,
    /// iTerm2 协议下进入备用屏时暂存、退出时恢复的能力（见 `before_terminal_start_alt`）。
    pub(super) saved_capabilities: Option<TerminalCapabilities>,
    /// 已上传的 Kitty 图片缓存；`IndexMap` 的插入顺序用于 LRU 淘汰。
    pub(super) uploaded_kitty_images: IndexMap<u64, CachedKittyImage>,
    pub(super) selection_anchor: Option<SelectionPoint>,
    pub(super) selection_focus: Option<SelectionPoint>,
    pub(super) selection_granularity: SelectionGranularity,
    /// 双击/三击选中的初始区间；拖动时以它为基准向两侧扩展。
    pub(super) selection_initial_range: Option<SelectionRange>,
    pub(super) last_click: Option<ClickTarget>,
    /// 自动滚动期间最后一次指针位置（自动滚动 tick 用它重新计算焦点）。
    pub(super) selection_drag_pointer: Option<(isize, isize)>,
    /// 自动滚动方向：-1 向上、1 向下、0 停止。
    pub(super) selection_auto_scroll_direction: i8,
    /// 上一次自动滚动 tick 的时刻；`None` 表示时钟尚未启动。
    pub(super) selection_auto_scroll_last_tick: Option<Instant>,
    pub(super) selection_press_active: bool,
    pub(super) scrollbar_drag: Option<ScrollbarDrag>,
    scrollbar_hover: Option<Rc<dyn ScrollLayoutState>>,
    /// 上一帧合成的"跟随末尾提示"矩形（鼠标命中测试用；每帧先清空再记录）。
    pub(super) scroll_to_end_indicator_rect: Option<ScrollToEndIndicatorRect>,
    pub(super) active_search: Option<ActiveSearch>,
    /// 搜索输入组件的回调排队到下一次输入分发末尾的查询。
    pub(super) pending_query: Option<String>,
    /// 按下位置命中的 OSC 8 URL（仅字符粒度按下时记录）；松开且未拖动时激活。
    pub(super) pressed_url: Option<String>,
    pub(super) selection_dragged: bool,
    /// 组件请求 capture 后的重放目标（后续事件直接投递给它）。
    pub(super) mouse_capture: Option<MouseTarget>,
    /// 本次按下的组件目标（松开时据此合成 Click）。
    pub(super) mouse_press_target: Option<MouseTarget>,
    pub(super) mouse_press_point: Option<(isize, isize)>,
    pub(super) mouse_press_moved: bool,
    pub(super) last_component_click: Option<ComponentClick>,
    /// 帧内合并用的重绘标志（只影响 `do_render` 末尾是否再排一帧）。
    pub(super) pending_render: Rc<Cell<bool>>,
    pub(super) flashes: Rc<RefCell<AltScreenFlashContainer>>,
}

impl AltState {
    pub(super) fn new(flashes: Rc<RefCell<AltScreenFlashContainer>>, mouse_enabled: bool) -> Self {
        AltState {
            previous_screen: Vec::new(),
            screen_selection: Vec::new(),
            last_document: Vec::new(),
            previous_screen_width: 0,
            previous_screen_height: 0,
            layout_root_shared: None,
            current_layout: None,
            alt_screen_active: false,
            mouse_enabled,
            image_protocol: None,
            saved_capabilities: None,
            uploaded_kitty_images: IndexMap::new(),
            selection_anchor: None,
            selection_focus: None,
            selection_granularity: SelectionGranularity::Character,
            selection_initial_range: None,
            last_click: None,
            selection_drag_pointer: None,
            selection_auto_scroll_direction: 0,
            selection_auto_scroll_last_tick: None,
            selection_press_active: false,
            scrollbar_drag: None,
            scrollbar_hover: None,
            scroll_to_end_indicator_rect: None,
            active_search: None,
            pending_query: None,
            pressed_url: None,
            selection_dragged: false,
            mouse_capture: None,
            mouse_press_target: None,
            mouse_press_point: None,
            mouse_press_moved: false,
            last_component_click: None,
            pending_render: Rc::new(Cell::new(false)),
            flashes,
        }
    }

    /// `stopSelectionAutoScroll()`。
    pub(super) fn stop_selection_auto_scroll(&mut self) {
        self.selection_auto_scroll_direction = 0;
        self.selection_auto_scroll_last_tick = None;
        self.selection_drag_pointer = None;
    }

    /// `clearTextSelection()`。
    pub(super) fn clear_text_selection(&mut self) {
        self.stop_selection_auto_scroll();
        self.selection_press_active = false;
        self.selection_anchor = None;
        self.selection_focus = None;
        self.selection_granularity = SelectionGranularity::Character;
        self.selection_initial_range = None;
        self.pressed_url = None;
        self.selection_dragged = false;
    }

    /// `clearComponentMouseGesture()`。
    pub(super) fn clear_component_mouse_gesture(&mut self) {
        self.mouse_capture = None;
        self.mouse_press_target = None;
        self.mouse_press_point = None;
        self.mouse_press_moved = false;
    }

    /// `setScrollbarHover(scrollView)`：同一滚动视图时无操作；切换时先把旧视图的
    /// `scrollbarActive` 置 false，再给新视图置 true。
    pub(super) fn set_scrollbar_hover(&mut self, scroll_view: Option<Rc<dyn ScrollLayoutState>>) {
        let same = match (&self.scrollbar_hover, &scroll_view) {
            (None, None) => true,
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            _ => false,
        };
        if same {
            return;
        }
        if let Some(previous) = self.scrollbar_hover.take()
            && let Some(control) = previous.scroll_view_control()
        {
            control.set_scrollbar_active(false);
        }
        self.scrollbar_hover = scroll_view;
        if let Some(current) = self.scrollbar_hover.as_ref()
            && let Some(control) = current.scroll_view_control()
        {
            control.set_scrollbar_active(true);
        }
    }

    /// `stopScrollbarHover()`。
    pub(super) fn stop_scrollbar_hover(&mut self) {
        self.set_scrollbar_hover(None);
    }

    /// `stopScrollbarDrag()`。
    pub(super) fn stop_scrollbar_drag(&mut self) {
        self.scrollbar_drag = None;
    }
}
