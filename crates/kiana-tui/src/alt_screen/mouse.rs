//! 处理视口鼠标事件、滚轮和滚动条手势，并解析终端鼠标序列。
//! 输入模块调用这里的解析和路由入口，组件事件由分发模块投递。

use super::*;

/// A decoded SGR mouse report in zero-based terminal cells.
#[derive(Debug, Clone, Copy)]
pub struct SgrMouseEvent {
    /// Encoded button, modifiers and motion flags.
    pub button: i64,
    /// Column, or -1 for an invalid zero coordinate.
    pub x: isize,
    /// Row, or -1 for an invalid zero coordinate.
    pub y: isize,
    /// Lower-case final byte in a release report.
    pub release: bool,
}

/// 滚轮事件（TS `WheelEvent`）。
#[derive(Debug, Clone, Copy)]
pub(super) struct WheelEvent {
    pub(super) direction: i8,
    pub(super) x: isize,
    pub(super) y: isize,
    pub(super) button: i64,
}

/// 滚动条拖动（TS `ScrollbarDrag`）。
#[derive(Clone)]
pub(super) struct ScrollbarDrag {
    scroll_view: Rc<dyn ScrollLayoutState>,
    grab_offset: isize,
}

/// 滚动条命中（TS `ScrollbarTarget`）。
struct ScrollbarTarget {
    scroll_view: Rc<dyn ScrollLayoutState>,
    geometry: ScrollbarGeometry,
}

/// 跳到底部指示器矩形（TS `ScrollToEndIndicatorRect`）。
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollToEndIndicatorRect {
    pub(super) row: usize,
    pub(super) column: isize,
    pub(super) width: usize,
}

impl TuiAltScreen {
    /// `handleMouseEvent(raw)`（`docs/wiki/reference/spec/tui-core.md` §2.13.8）。
    ///
    /// 事件类型：`m` 结尾 = Release；motion 位（32）为真时，低两位为 3（无按键）是 Move，
    /// 否则是 Drag；其余都是 Press。有 capture 或按下目标时走"重放"分支，否则依次尝试
    /// 搜索按钮、overlay、跟随末尾提示、滚动条、布局组件，最后才轮到右键粘贴与文本选择。
    pub(super) fn handle_mouse_event(&mut self, raw: SgrMouseEvent) {
        let is_motion = raw.button & 32 != 0;
        let event_type = if raw.release {
            TuiMouseEventType::Release
        } else if is_motion {
            if Self::decode_mouse_button(raw.button) == TuiMouseButton::None {
                TuiMouseEventType::Move
            } else {
                TuiMouseEventType::Drag
            }
        } else {
            TuiMouseEventType::Press
        };
        let event = self.create_mouse_event(event_type, raw.button, raw.x, raw.y, None, None);

        let captured = self.state.borrow().mouse_capture.clone();
        let press_target = self.state.borrow().mouse_press_target.clone();
        // 重放分支：capture 优先于按下目标。松开时若指针从未移动且仍停在按下点，额外合成
        // 一次 Click 并按同一目标重放；无论结果如何都清空组件手势。
        if let Some(target) = captured.or(press_target) {
            {
                let mut state = self.state.borrow_mut();
                if let Some((px, py)) = state.mouse_press_point
                    && (raw.x != px || raw.y != py)
                {
                    state.mouse_press_moved = true;
                    state.last_component_click = None;
                }
            }
            let mut render = false;
            if let Some(result) = self.dispatch_mouse_to_target(&event, &target) {
                render = self.apply_mouse_dispatch_result(&event, &result);
            }
            if raw.release {
                let should_click = {
                    let state = self.state.borrow();
                    !state.mouse_press_moved && state.mouse_press_point == Some((raw.x, raw.y))
                };
                if should_click {
                    let click_count = self.get_component_click_count(&target, raw.x, raw.y);
                    let click_event = self.create_mouse_event(
                        TuiMouseEventType::Click,
                        raw.button,
                        raw.x,
                        raw.y,
                        None,
                        Some(click_count),
                    );
                    if let Some(result) = self.dispatch_mouse_to_target(&click_event, &target)
                        && self.apply_mouse_dispatch_result(&click_event, &result)
                    {
                        render = true;
                    }
                }
                self.state.borrow_mut().clear_component_mouse_gesture();
            }
            if render {
                self.request_render(false);
            }
            return;
        }

        // 未抓取时：搜索 overlay 的导航按钮最先处理（它只认按钮命中，未命中返回 false 继续）。
        if self.handle_search_mouse_event(&raw) {
            return;
        }

        // 其次 overlay（最上层优先）；overlay 未命中才轮到跟随末尾提示与滚动条。
        // overlay 命中时清滚动条 hover；滚动条拖动中不要更新 hover。
        let (overlay_hit, overlay_result) = self.dispatch_mouse_to_overlay(&event);
        if !overlay_hit {
            if self.handle_scroll_to_end_indicator_mouse_event(&raw) {
                return;
            }
            let scrollbar_handled = self.handle_scrollbar_mouse_event(&raw);
            if self.state.borrow().scrollbar_drag.is_none() {
                self.update_scrollbar_hover(raw.x, raw.y);
            }
            if scrollbar_handled {
                return;
            }
        } else {
            self.state.borrow_mut().stop_scrollbar_hover();
        }

        // 最后是布局组件。收到 Press 时清空文本选择并记录按下目标/位置，后续 Drag 与
        // Release（含合成的 Click）都重放到这个目标。
        let result = overlay_result.or(if overlay_hit {
            None
        } else {
            self.dispatch_mouse_to_layout(&event)
        });
        if let Some(result) = result {
            let render = self.apply_mouse_dispatch_result(&event, &result);
            if event_type == TuiMouseEventType::Press {
                self.state.borrow_mut().clear_text_selection();
                let mut state = self.state.borrow_mut();
                state.mouse_press_target = Some(result.target.clone());
                state.mouse_press_point = Some((raw.x, raw.y));
                state.mouse_press_moved = false;
            }
            if render {
                self.request_render(false);
            }
            return;
        }

        // 没有组件接住：先试右键粘贴（仅 win32 且非 VS Code 终端），否则交给文本选择。
        if self.handle_right_click_paste(&raw) {
            return;
        }
        self.handle_selection_mouse_event(&raw);
    }

    /// `routeWheel(event, delta)`。
    ///
    /// 按"最深滚动视图优先"分发滚轮增量（`get_scroll_views_at` 的顺序）：增量被某个视图全部
    /// 消费（剩余为 0）或该视图采用 `Overscroll::Contain` 时停止，否则继续向外层视图传递；
    /// 还有剩余且主滚动视图不在刚才的链里时，把它交给主滚动视图。最后更新滚动条 hover 并
    /// 请求一帧。
    pub(super) fn route_wheel(&mut self, event: &WheelEvent, delta: f64) {
        let mut remaining = delta;
        let mut seen: Vec<Rc<dyn ScrollLayoutState>> = Vec::new();
        let layout = self.state.borrow().current_layout.clone();
        if let Some(layout) = layout {
            for scroll_view in get_scroll_views_at(&layout, event.x, event.y) {
                seen.push(Rc::clone(&scroll_view));
                if let Some(control) = scroll_view.scroll_view_control() {
                    remaining = control.scroll_by(remaining);
                }
                if remaining == 0.0
                    || scroll_view.overscroll() == crate::layout_node::Overscroll::Contain
                {
                    break;
                }
            }
        }
        let primary = self.primary_scroll_state();
        if remaining != 0.0
            && !seen.iter().any(|seen| Rc::ptr_eq(seen, &primary))
            && let Some(control) = primary.scroll_view_control()
        {
            control.scroll_by(remaining);
        }
        self.update_scrollbar_hover(event.x, event.y);
        self.request_render(false);
    }

    /// `handleRightClickPaste(event)`。
    ///
    /// 只有同时满足：宿主提供了回调、平台是 win32、`TERM_PROGRAM` 不是 vscode、不是松开事件、
    /// 按键码为 2（右键）时才触发；触发时按 best-effort 调用（panic 被吞掉）并返回 `true`。
    fn handle_right_click_paste(&mut self, event: &SgrMouseEvent) -> bool {
        let Some(handler) = self.on_right_click_paste.clone() else {
            return false;
        };
        let term_program = std::env::var("TERM_PROGRAM")
            .map(|value| value.to_lowercase())
            .unwrap_or_default();
        if self.platform() != "win32"
            || term_program == "vscode"
            || event.release
            || event.button != 2
        {
            return false;
        }
        // 剪贴板粘贴是尽力而为（TS `try { this.onRightClickPaste() } catch {}`）。
        run_best_effort(|| handler());
        true
    }

    /// `handleScrollToEndIndicatorMouseEvent(event)`：左键按在上一帧记录的提示矩形内时
    /// 滚到底部。矩形由 `composite_scroll_to_end_indicator` 每帧写入。
    fn handle_scroll_to_end_indicator_mouse_event(&mut self, event: &SgrMouseEvent) -> bool {
        let rect = self.state.borrow().scroll_to_end_indicator_rect;
        let Some(rect) = rect else {
            return false;
        };
        if event.release || event.button & 32 != 0 || event.button & 3 != 0 {
            return false;
        }
        if event.y != rect.row as isize
            || event.x < rect.column
            || event.x >= rect.column + rect.width as isize
        {
            return false;
        }
        self.scroll_to_bottom();
        true
    }

    /// `getScrollbarTargetAt(x, y, includeHiddenAuto)`。
    ///
    /// 有任意 overlay 时禁用滚动条命中；否则按"最深滚动视图优先"找第一个指针正好位于
    /// 滚动条列、且落在轨道纵向范围内的视图。`include_hidden_auto` 决定 `auto` 模式下
    /// 当前隐藏的滚动条是否算命中。
    fn get_scrollbar_target_at(
        &self,
        x: isize,
        y: isize,
        include_hidden_auto: bool,
    ) -> Option<ScrollbarTarget> {
        if self.base.has_overlay() {
            return None;
        }
        let layout = self.state.borrow().current_layout.clone()?;
        for scroll_view in get_scroll_views_at(&layout, x, y) {
            let box_ = get_scroll_view_box(&layout, &scroll_view);
            let geometry = box_.and_then(|box_| {
                if include_hidden_auto {
                    get_scrollbar_geometry_with(box_, true)
                } else {
                    get_scrollbar_geometry(box_)
                }
            });
            if let Some(geometry) = geometry
                && x == geometry.column
                && y >= geometry.track_top
                && y < geometry.track_top + geometry.track_height as isize
            {
                return Some(ScrollbarTarget {
                    scroll_view,
                    geometry,
                });
            }
        }
        None
    }

    /// `updateScrollbarHover(x, y)`。
    fn update_scrollbar_hover(&mut self, x: isize, y: isize) {
        let next = self
            .get_scrollbar_target_at(x, y, true)
            .map(|target| target.scroll_view);
        self.state.borrow_mut().set_scrollbar_hover(next);
    }

    /// `scrollScrollbarToPointer(scrollView, geometry, pointerY, grabOffset)`。
    ///
    /// 拇指可移动距离为 0（内容不超过视口）时直接滚到顶部；否则按"拇指位移 / 可移动距离"
    /// 的比例映射到 `max_scroll_top`，用 `Math.round` 语义取整；`disable_follow` 传 false。
    fn scroll_scrollbar_to_pointer(
        &self,
        scroll_view: &Rc<dyn ScrollLayoutState>,
        geometry: &ScrollbarGeometry,
        pointer_y: isize,
        grab_offset: isize,
    ) {
        let max_thumb_offset = geometry.track_height as isize - geometry.thumb_height as isize;
        let thumb_offset =
            (pointer_y - geometry.track_top - grab_offset).clamp(0, max_thumb_offset.max(0));
        let scroll_top = if max_thumb_offset == 0 {
            0.0
        } else {
            js_round(
                (thumb_offset as f64 / max_thumb_offset as f64) * geometry.max_scroll_top as f64,
            )
        };
        if let Some(control) = scroll_view.scroll_view_control() {
            control.scroll_to(scroll_top, false);
        }
    }

    /// `handleScrollbarMouseEvent(event)`。
    ///
    /// 拖动中消费所有事件（松开结束拖动，其余按当前布局重算几何并让拇指跟随指针）；
    /// 未拖动时只处理左键按下，且命中判定不包含 `auto` 模式下隐藏的滚动条。
    fn handle_scrollbar_mouse_event(&mut self, event: &SgrMouseEvent) -> bool {
        let drag = self.state.borrow().scrollbar_drag.clone();
        if let Some(drag) = drag {
            if event.release {
                self.state.borrow_mut().stop_scrollbar_drag();
                return true;
            }
            let layout = self.state.borrow().current_layout.clone();
            let geometry = layout
                .as_ref()
                .and_then(|layout| get_scroll_view_box(layout, &drag.scroll_view))
                .and_then(get_scrollbar_geometry);
            if let Some(geometry) = geometry {
                self.scroll_scrollbar_to_pointer(
                    &drag.scroll_view,
                    &geometry,
                    event.y,
                    drag.grab_offset,
                );
            }
            return true;
        }

        // 只接受左键按下：松开、motion 或其它按键都不归滚动条。
        if event.release || event.button & 32 != 0 || event.button & 3 != 0 {
            return false;
        }
        let Some(target) = self.get_scrollbar_target_at(event.x, event.y, false) else {
            return false;
        };
        // 开始拖动前清空文本选择与多击记录（滚动条拖动与文本选择互斥）。
        {
            let mut state = self.state.borrow_mut();
            state.stop_selection_auto_scroll();
            state.selection_press_active = false;
            state.selection_anchor = None;
            state.selection_focus = None;
            state.selection_granularity = SelectionGranularity::Character;
            state.selection_initial_range = None;
            state.last_click = None;
            state.pressed_url = None;
            state.selection_dragged = false;
        }
        self.state
            .borrow_mut()
            .set_scrollbar_hover(Some(Rc::clone(&target.scroll_view)));
        // 按在拇指上：抓取偏移 = 按下点相对拇指顶部的距离；按在轨道空白：抓取偏移取拇指
        // 高度的一半（视觉效果是把拇指中心对齐指针），并先把拇指跳过去，再进入拖动。
        let on_thumb = event.y >= target.geometry.thumb_top
            && event.y < target.geometry.thumb_top + target.geometry.thumb_height as isize;
        let grab_offset = if on_thumb {
            event.y - target.geometry.thumb_top
        } else {
            target.geometry.thumb_height as isize / 2
        };
        if !on_thumb {
            self.scroll_scrollbar_to_pointer(
                &target.scroll_view,
                &target.geometry,
                event.y,
                grab_offset,
            );
        }
        self.state.borrow_mut().scrollbar_drag = Some(ScrollbarDrag {
            scroll_view: target.scroll_view,
            grab_offset,
        });
        true
    }
}

/// `Math.round`（只处理正数；`f64::round` 与之相同）。
fn js_round(value: f64) -> f64 {
    value.round()
}

/// TS 的 `try { callback() } catch {}`：宿主的 best-effort 回调（打开链接、右键粘贴）抛错
/// 只影响该次操作，界面继续；Rust 侧用 `catch_unwind` 吞掉 panic。
pub(super) fn run_best_effort<F: FnOnce()>(callback: F) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
}

/// `/^\x1b\[<(\d+);(\d+);(\d+)([Mm])$/`。
///
/// 三段数字分别是按键码、1 基列、1 基行；返回时坐标转成 0 基。末尾 `M` 表示按下/移动、
/// `m` 表示松开。空串或含非 ASCII 数字段返回 `None`；数值用饱和运算解析（超大值不会溢出）。
pub fn parse_sgr_mouse_event(data: &str) -> Option<SgrMouseEvent> {
    let rest = data.strip_prefix("\x1b[<")?;
    let mut parts = rest.split(';');
    let button = parts.next()?;
    let x = parts.next()?;
    let y_and_final = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let (last, final_char) = {
        let mut chars = y_and_final.chars();
        let last_char = y_and_final.chars().last()?;
        let suffix_len = last_char.len_utf8();
        let digits = &y_and_final[..y_and_final.len() - suffix_len];
        let _ = &mut chars;
        (digits, last_char)
    };
    if !matches!(final_char, 'M' | 'm') {
        return None;
    }
    let parse = |text: &str| -> Option<i64> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let mut value: i64 = 0;
        for byte in text.bytes() {
            value = value
                .saturating_mul(10)
                .saturating_add(i64::from(byte - b'0'));
        }
        Some(value)
    };
    Some(SgrMouseEvent {
        button: parse(button)?,
        x: (parse(x)? - 1) as isize,
        y: (parse(last)? - 1) as isize,
        release: final_char == 'm',
    })
}

/// `parseWheelEvent(data)`。
///
/// 两种编码都支持：SGR（`\x1b[<…M/m`，按键码 bit 6 = 64 表示滚轮）和 X10 兼容的 6 字节
/// 序列（`\x1b[M` + 3 个字节；按键字节减 32 得到按键码，坐标字节减 33 得到 0 基坐标）。
/// 按键码低两位 0 = 上、1 = 下；其它方向（横向滚轮）返回 `None`。`direction` 输出 -1（上）/
/// 1（下）。
pub(super) fn parse_wheel_event(data: &str) -> Option<WheelEvent> {
    if let Some(sgr) = parse_sgr_mouse_event(data) {
        let button = sgr.button;
        if button & 64 == 0 {
            return None;
        }
        let direction = button & 3;
        if direction != 0 && direction != 1 {
            return None;
        }
        return Some(WheelEvent {
            direction: if direction == 0 { -1 } else { 1 },
            x: sgr.x,
            y: sgr.y,
            button,
        });
    }
    let bytes = data.as_bytes();
    if bytes.len() == 6 && data.starts_with("\x1b[M") {
        let button = i64::from(bytes[3]) - 32;
        if button & 64 == 0 {
            return None;
        }
        let direction = button & 3;
        if direction != 0 && direction != 1 {
            return None;
        }
        return Some(WheelEvent {
            direction: if direction == 0 { -1 } else { 1 },
            x: isize::from(bytes[4]) - 33,
            y: isize::from(bytes[5]) - 33,
            button,
        });
    }
    None
}

/// `isMouseSequence(data)`：合法的 SGR 鼠标序列，或 6 字节的 `\x1b[M` 兼容序列。
///
/// 只做长度/前缀判断的分支（`\x1b[M`）即使坐标字节不规范也算鼠标序列；调用方对这类未
/// 识别的鼠标序列同样返回消费，不再交给组件输入。
pub(super) fn is_mouse_sequence(data: &str) -> bool {
    if parse_sgr_mouse_event(data).is_some() {
        return true;
    }
    data.len() == 6 && data.starts_with("\x1b[M")
}
