//! 将鼠标动作映射为字符、词和行选择，并处理拖拽自动滚动。
//! 鼠标模块传递选择事件，输入和渲染入口推进自动滚动。

use super::*;

/// 选择粒度（TS `SelectionGranularity`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectionGranularity {
    Character,
    Word,
    Line,
}

/// 多击目标（TS `ClickTarget`）。
pub(super) struct ClickTarget {
    timestamp: Instant,
    count: u8,
    row: usize,
    scroll_view: Option<Rc<dyn ScrollLayoutState>>,
    word_start: usize,
    word_end: usize,
}

/// `getGraphemeCellRange(line, col)` 的起点（负列号视为无效，与 TS 返回 `undefined` 一致）。
pub(super) fn grapheme_start_at(line: &str, col: isize) -> Option<isize> {
    if col < 0 {
        return None;
    }
    get_grapheme_cell_range(line, col as usize).map(|range| range.start as isize)
}

/// `getGraphemeCellRange(line, col)` 的终点（负列号视为无效，与 TS 返回 `undefined` 一致）。
pub(super) fn grapheme_end_at(line: &str, col: isize) -> Option<isize> {
    if col < 0 {
        return None;
    }
    get_grapheme_cell_range(line, col as usize).map(|range| range.end as isize)
}

impl TuiAltScreen {
    // -- 文本选择 ---------------------------------------------------------

    /// `getScrollSelectionPoint(scrollView, x, y)`：把终端坐标映射成滚动视图内容坐标。
    ///
    /// 指针纵向先夹到"盒子 rect ∩ clip ∩ 终端屏幕"的可见范围，再换算成内容行
    /// （`scrollTop + 相对行`，并夹到内容行数内）；横向夹到盒子宽度 - 1。
    /// 没有布局帧、拿不到盒子或盒子/clip 高度为 0 时返回 `None`。
    fn get_scroll_selection_point(
        &self,
        scroll_view: &Rc<dyn ScrollLayoutState>,
        x: isize,
        y: isize,
    ) -> Option<SelectionPoint> {
        let layout = self.state.borrow().current_layout.clone()?;
        let box_ = get_scroll_view_box(&layout, scroll_view)?;
        if box_.rect.height == 0 || box_.clip.height == 0 {
            return None;
        }
        let rows = self.terminal_rows() as isize;
        let visible_top = 0isize.max(box_.rect.y).max(box_.clip.y);
        let visible_bottom = (rows - 1)
            .min(box_.rect.y + box_.rect.height as isize - 1)
            .min(box_.clip.y + box_.clip.height as isize - 1);
        if visible_bottom < visible_top {
            return None;
        }
        let pointer_row = y.clamp(visible_top, visible_bottom);
        let content_length = box_
            .scroll_content_lines
            .as_ref()
            .map(|lines| lines.len())
            .unwrap_or(1);
        let max_content_row = content_length.saturating_sub(1);
        let row = (scroll_view.scroll_top() as isize + pointer_row - box_.rect.y)
            .clamp(0, max_content_row as isize);
        let col = js_clamp_index(x - box_.rect.x, box_.rect.width as isize - 1);
        Some(SelectionPoint {
            row: row as usize,
            col,
            scroll_view: Some(Rc::clone(scroll_view)),
            boundary: false,
        })
    }

    /// `getSelectionPoint(event, scrollView?)`。
    ///
    /// 给了滚动视图且能映射时用内容坐标（用于跨行选择）；否则退化成终端屏幕坐标
    /// （行/列都夹到终端尺寸 - 1，带 `scroll_view: None` 的普通点）。
    fn get_selection_point(
        &self,
        event: &SgrMouseEvent,
        scroll_view: Option<&Rc<dyn ScrollLayoutState>>,
    ) -> SelectionPoint {
        if let Some(scroll_view) = scroll_view
            && let Some(point) = self.get_scroll_selection_point(scroll_view, event.x, event.y)
        {
            return point;
        }
        let row = js_clamp_index(event.y, self.terminal_rows() as isize - 1);
        let col = js_clamp_index(event.x, self.terminal_columns() as isize - 1);
        SelectionPoint::plain(row, col)
    }

    /// `getSelectionSourceLine(point)`：选择点所在行的**原始**行（含 SGR）。
    ///
    /// 滚动视图内的点优先读该视图盒子的 `scroll_content_lines`（按内容行号），
    /// 读不到时退回上一帧屏幕行；行号越界返回空串。
    fn get_selection_source_line(&self, point: &SelectionPoint) -> String {
        if let Some(scroll_view) = point.scroll_view.as_ref() {
            let layout = self.state.borrow().current_layout.clone();
            if let Some(layout) = layout
                && let Some(box_) = get_scroll_view_box(&layout, scroll_view)
                && let Some(lines) = box_.scroll_content_lines.as_ref()
            {
                return lines.get(point.row).cloned().unwrap_or_default();
            }
        }
        self.state
            .borrow()
            .previous_screen
            .get(point.row)
            .cloned()
            .unwrap_or_default()
    }

    /// `getWordSelection(point)`。
    ///
    /// 把源行按词段切分并累加显示列范围；点击列落在哪一段就选中那段。`selectable` 包含
    /// 普通词段与连接符字符（`TERMINAL_WORD_SELECTION_JOINERS`）；相邻两段都可选且至少一段
    /// 是连接符时合并，因此 `a/b`、`x-y` 这类路径/标识符会被整段选中。点击不在任何段上
    /// （例如空行）返回 `None`。
    fn get_word_selection(&self, point: &SelectionPoint) -> Option<SelectionRange> {
        let line = strip_terminal_sequences(&self.get_selection_source_line(point));
        struct Segment {
            start: usize,
            end: usize,
            selectable: bool,
            joiner: bool,
        }
        let mut segments: Vec<Segment> = Vec::new();
        let mut start = 0usize;
        for segment in get_word_segments(&line) {
            let end = start + visible_width(&segment.segment);
            let joiner = TERMINAL_WORD_SELECTION_JOINERS.contains(&segment.segment.as_str());
            segments.push(Segment {
                start,
                end,
                selectable: segment.is_word_like || joiner,
                joiner,
            });
            start = end;
        }
        let clicked = segments
            .iter()
            .position(|segment| point.col >= segment.start && point.col < segment.end)?;
        let can_join = |left: &Segment, right: &Segment| {
            left.selectable && right.selectable && (left.joiner || right.joiner)
        };
        // 从点击段向两侧扩展，直到不满足连接条件；返回值是排他终点（`boundary: true`）。
        let mut selection_start = segments[clicked].start;
        let mut selection_end = segments[clicked].end;
        let mut index = clicked;
        while index > 0 && can_join(&segments[index - 1], &segments[index]) {
            selection_start = segments[index - 1].start;
            index -= 1;
        }
        let mut index = clicked;
        while index < segments.len() - 1 && can_join(&segments[index], &segments[index + 1]) {
            selection_end = segments[index + 1].end;
            index += 1;
        }
        Some(SelectionRange {
            start: SelectionPoint {
                row: point.row,
                col: selection_start,
                scroll_view: point.scroll_view.clone(),
                boundary: false,
            },
            end: SelectionPoint {
                row: point.row,
                col: selection_end,
                scroll_view: point.scroll_view.clone(),
                boundary: true,
            },
        })
    }

    /// `getLineSelection(point)`：整行选择，区间为 `[0, 可见宽度)`（终点排他）。
    fn get_line_selection(&self, point: &SelectionPoint) -> SelectionRange {
        let width = visible_width(&self.get_selection_source_line(point));
        SelectionRange {
            start: SelectionPoint {
                row: point.row,
                col: 0,
                scroll_view: point.scroll_view.clone(),
                boundary: false,
            },
            end: SelectionPoint {
                row: point.row,
                col: width,
                scroll_view: point.scroll_view.clone(),
                boundary: true,
            },
        }
    }

    /// `updateSelectionFocus(point)`。
    ///
    /// 字符模式直接移动焦点。词/行模式下以 `selection_initial_range` 为基准扩展：目标区间在
    /// 初始区间之前时，锚点取初始区间终点、焦点取目标区间起点；否则锚点取初始起点、焦点取
    /// 目标终点。这样无论向哪侧拖动，选区都覆盖"初始选中的词/行"到"当前词/行"。
    fn update_selection_focus(&mut self, point: &SelectionPoint) {
        let mut state = self.state.borrow_mut();
        if state.selection_granularity == SelectionGranularity::Character
            || state.selection_initial_range.is_none()
        {
            state.selection_focus = Some(point.clone());
            return;
        }
        let granularity = state.selection_granularity;
        let initial = state
            .selection_initial_range
            .clone()
            .expect("checked above");
        drop(state);
        let range = if granularity == SelectionGranularity::Word {
            self.get_word_selection(point)
        } else {
            Some(self.get_line_selection(point))
        };
        let Some(range) = range else {
            return;
        };
        let target_before_initial = range.start.row < initial.start.row
            || (range.start.row == initial.start.row && range.start.col < initial.start.col);
        let mut state = self.state.borrow_mut();
        if target_before_initial {
            state.selection_anchor = Some(initial.end.clone());
            state.selection_focus = Some(range.start);
        } else {
            state.selection_anchor = Some(initial.start.clone());
            state.selection_focus = Some(range.end);
        }
    }

    /// `getClickCount(point, word)`。
    ///
    /// 多击计数：与上次点击同一行、同一滚动视图、同一词边界且间隔不超过
    /// `DOUBLE_CLICK_INTERVAL_MS` 时按 1→2→3→1 循环，否则为 1。`word` 为 `None` 时不计数
    /// 且清空 `last_click`（空行上的点击不会形成多击）。
    fn get_click_count(&mut self, point: &SelectionPoint, word: Option<&SelectionRange>) -> u8 {
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        let mut count = 1u8;
        if let (Some(word), Some(previous)) = (word, state.last_click.as_ref())
            && now.duration_since(previous.timestamp).as_millis() <= DOUBLE_CLICK_INTERVAL_MS
            && previous.row == point.row
            && same_scroll_view(&previous.scroll_view, &point.scroll_view)
            && previous.word_start == word.start.col
            && previous.word_end == word.end.col
        {
            count = (previous.count % 3) + 1;
        }
        state.last_click = word.map(|word| ClickTarget {
            timestamp: now,
            count,
            row: point.row,
            scroll_view: point.scroll_view.clone(),
            word_start: word.start.col,
            word_end: word.end.col,
        });
        count
    }

    /// `updateSelectionAutoScroll(event)`：根据指针相对滚动视图可见范围的位置设置自动滚动
    /// 方向（在/高于顶部 → -1，在/低于底部 → 1，内部 → 0 并停止），同时记录指针位置；
    /// 第一次进入滚动状态时启动 tick 时钟。缺少锚点/布局/盒子或盒子高度为 0 时停止。
    fn update_selection_auto_scroll(&mut self, event: &SgrMouseEvent) {
        let scroll_view = self
            .state
            .borrow()
            .selection_anchor
            .as_ref()
            .and_then(|anchor| anchor.scroll_view.clone());
        let Some(scroll_view) = scroll_view else {
            self.state.borrow_mut().stop_selection_auto_scroll();
            return;
        };
        let layout = self.state.borrow().current_layout.clone();
        let Some(layout) = layout else {
            self.state.borrow_mut().stop_selection_auto_scroll();
            return;
        };
        let Some(box_) = get_scroll_view_box(&layout, &scroll_view) else {
            self.state.borrow_mut().stop_selection_auto_scroll();
            return;
        };
        if box_.rect.height == 0 || box_.clip.height == 0 {
            self.state.borrow_mut().stop_selection_auto_scroll();
            return;
        }
        let rows = self.terminal_rows() as isize;
        let visible_top = 0isize.max(box_.rect.y).max(box_.clip.y);
        let visible_bottom = (rows - 1)
            .min(box_.rect.y + box_.rect.height as isize - 1)
            .min(box_.clip.y + box_.clip.height as isize - 1);
        {
            let mut state = self.state.borrow_mut();
            state.selection_drag_pointer = Some((event.x, event.y));
            state.selection_auto_scroll_direction = if event.y <= visible_top {
                -1
            } else if event.y >= visible_bottom {
                1
            } else {
                0
            };
            if state.selection_auto_scroll_direction == 0 {
                state.stop_selection_auto_scroll();
                return;
            }
            if state.selection_auto_scroll_last_tick.is_none() {
                state.selection_auto_scroll_last_tick = Some(Instant::now());
            }
        }
    }

    /// 惰性推进选择自动滚动（TS `setInterval(..., 50)` 的等价物）。
    ///
    /// 按"距上次 tick 经过了多少个 50 ms"补算步数（上限 200 步，避免长时间停顿后一次
    /// 循环过多），逐行滚动并重新计算焦点；滚动视图已到边界（`scroll_by` 原样返回方向值）
    /// 或锚点消失时停止。
    pub(super) fn advance_selection_auto_scroll(&mut self) {
        let (direction, pointer, last_tick) = {
            let state = self.state.borrow();
            (
                state.selection_auto_scroll_direction,
                state.selection_drag_pointer,
                state.selection_auto_scroll_last_tick,
            )
        };
        if direction == 0 {
            return;
        }
        let Some(last_tick) = last_tick else {
            return;
        };
        let elapsed = Instant::now().duration_since(last_tick).as_millis() as u64;
        let steps = (elapsed / AUTO_SCROLL_INTERVAL_MS).min(200) as usize;
        if steps == 0 {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.selection_auto_scroll_last_tick =
                Some(last_tick + Duration::from_millis(AUTO_SCROLL_INTERVAL_MS * steps as u64));
        }
        let Some(pointer) = pointer else {
            self.state.borrow_mut().stop_selection_auto_scroll();
            return;
        };
        for _ in 0..steps {
            let Some(scroll_view) = self
                .state
                .borrow()
                .selection_anchor
                .as_ref()
                .and_then(|anchor| anchor.scroll_view.clone())
            else {
                self.state.borrow_mut().stop_selection_auto_scroll();
                return;
            };
            let remaining = scroll_view
                .scroll_view_control()
                .map(|control| control.scroll_by(direction as f64))
                .unwrap_or(0.0);
            if remaining == direction as f64 {
                self.state.borrow_mut().stop_selection_auto_scroll();
                return;
            }
            if let Some(point) = self.get_scroll_selection_point(&scroll_view, pointer.0, pointer.1)
            {
                self.update_selection_focus(&point);
            }
        }
        self.request_render(false);
    }

    /// `handleSelectionMouseEvent(event)`（`docs/wiki/reference/spec/tui-core.md` §2.13.9）。
    ///
    /// 只处理左键（兼容松开事件按键码为 3 的编码）。三个分支：
    /// - 松开：结束本次按下，判断是否算单击（未拖动且落点不变），依次尝试激活 OSC 8 链接、
    ///   把 Click 派发给组件、按 `copyOnSelect` 复制；
    /// - motion（bit 5）：扩展选区并更新自动滚动方向；
    /// - 按下：建立新选区（多击决定字符/词/行粒度），并记录按下点的 OSC 8 URL。
    pub(super) fn handle_selection_mouse_event(&mut self, event: &SgrMouseEvent) {
        let button = event.button & 3;
        if button != 0 && !(event.release && button == 3) {
            return;
        }
        let anchor_scroll_view = self
            .state
            .borrow()
            .selection_anchor
            .as_ref()
            .and_then(|anchor| anchor.scroll_view.clone());
        let point = self.get_selection_point(event, anchor_scroll_view.as_ref());

        // 松开分支：本次没按下过（例如按下发生在组件上）就直接忽略。
        if event.release {
            if !self.state.borrow().selection_press_active {
                return;
            }
            {
                let mut state = self.state.borrow_mut();
                state.selection_press_active = false;
                state.stop_selection_auto_scroll();
            }
            let anchor = self.state.borrow().selection_anchor.clone();
            let Some(anchor) = anchor else {
                return;
            };
            self.update_selection_focus(&point);
            // 单击判定：从未拖动，且落点（行/列/是否同一滚动视图）与按下点完全一致。
            let is_click = !self.state.borrow().selection_dragged
                && same_scroll_view(&anchor.scroll_view, &point.scroll_view)
                && anchor.row == point.row
                && anchor.col == point.col;
            let clicked_url = if is_click {
                self.state.borrow().pressed_url.clone()
            } else {
                None
            };
            self.state.borrow_mut().pressed_url = None;
            // 单击命中 OSC 8 链接：清空选择后激活链接（best-effort），不再复制或派发点击。
            if let Some(url) = clicked_url
                && let Some(open_url) = self.open_url.clone()
            {
                {
                    let mut state = self.state.borrow_mut();
                    state.selection_anchor = None;
                    state.selection_focus = None;
                }
                // URL 激活是尽力而为（TS `try { this.openUrl(...) } catch {}`）。
                run_best_effort(|| open_url(&url));
                self.request_render(false);
                return;
            }
            // 普通单击：合成 Click 事件先给 overlay/布局组件；任一接收就清空选择并返回，
            // 不再进入复制分支。
            if is_click {
                let click_count = self
                    .state
                    .borrow()
                    .last_click
                    .as_ref()
                    .map(|click| click.count as u32)
                    .unwrap_or(1);
                let click_event = self.create_mouse_event(
                    TuiMouseEventType::Click,
                    event.button,
                    event.x,
                    event.y,
                    None,
                    Some(click_count),
                );
                let (overlay_hit, overlay_result) = self.dispatch_mouse_to_overlay(&click_event);
                let result = overlay_result.or(if overlay_hit {
                    None
                } else {
                    self.dispatch_mouse_to_layout(&click_event)
                });
                if let Some(result) = result {
                    let render = self.apply_mouse_dispatch_result(&click_event, &result);
                    self.state.borrow_mut().clear_text_selection();
                    if render {
                        self.request_render(false);
                    }
                    return;
                }
            }
            // 没有被组件消费的单击：按 `copyOnSelect` 复制选区文本（空选区不复制）。
            if self.copy_on_select {
                let text = self.get_active_selection_text();
                if let Some(text) = text {
                    self.copy_text_to_clipboard(&text, None);
                }
            }
            self.request_render(false);
            return;
        }

        // motion 分支：必须已有激活的按下手势与锚点；标记拖动并清掉多击/URL 记录。
        if event.button & 32 != 0 {
            if !self.state.borrow().selection_press_active
                || self.state.borrow().selection_anchor.is_none()
            {
                return;
            }
            {
                let mut state = self.state.borrow_mut();
                state.selection_dragged = true;
                state.last_click = None;
                state.pressed_url = None;
            }
            self.update_selection_focus(&point);
            self.update_selection_auto_scroll(event);
            self.request_render(false);
            return;
        }

        // 按下分支：开始新的选择手势。没有 overlay 时把锚点绑定到指针下最深的滚动视图
        // （选择内容坐标才能跨行）；双击选中词、三击选中行，其余为字符粒度。
        self.state.borrow_mut().stop_selection_auto_scroll();
        self.state.borrow_mut().selection_press_active = true;
        let scroll_view = {
            let has_overlay = self.base.has_overlay();
            let layout = self.state.borrow().current_layout.clone();
            if !has_overlay && let Some(layout) = layout {
                get_scroll_views_at(&layout, event.x, event.y)
                    .into_iter()
                    .next()
            } else {
                None
            }
        };
        let anchor = self.get_selection_point(event, scroll_view.as_ref());
        let word = self.get_word_selection(&anchor);
        let click_count = self.get_click_count(&anchor, word.as_ref());
        let range = if click_count == 2 {
            word.clone()
        } else if click_count == 3 {
            Some(self.get_line_selection(&anchor))
        } else {
            None
        };
        {
            let mut state = self.state.borrow_mut();
            state.selection_granularity = match (&range, click_count) {
                (Some(_), 2) => SelectionGranularity::Word,
                (Some(_), 3) => SelectionGranularity::Line,
                _ => SelectionGranularity::Character,
            };
            state.selection_initial_range = range.clone();
            state.selection_anchor = Some(
                range
                    .as_ref()
                    .map(|range| range.start.clone())
                    .unwrap_or_else(|| anchor.clone()),
            );
            state.selection_focus = Some(
                range
                    .as_ref()
                    .map(|range| range.end.clone())
                    .unwrap_or_else(|| anchor.clone()),
            );
            state.selection_dragged = false;
        }
        let pressed_url = if range.is_some() {
            None
        } else {
            let row = js_clamp_index(event.y, self.terminal_rows() as isize - 1);
            let col = js_clamp_index(event.x, self.terminal_columns() as isize - 1);
            let line = self
                .state
                .borrow()
                .previous_screen
                .get(row)
                .cloned()
                .unwrap_or_default();
            get_osc8_link_at_column(&line, col)
        };
        self.state.borrow_mut().pressed_url = pressed_url;
        self.request_render(false);
    }
}

/// `Math.max(0, Math.min(max, value))`（TS 的选择点/点击列坐标夹取）。
///
/// `max < 0`（宽度/行数为 0）时 TS 得到 0；直接对 isize 调 `clamp` 会因 `min > max` panic，
/// 因此用 `min` 再 `max` 的两步写法。返回值总是落在 `[0, max.max(0)]`。
fn js_clamp_index(value: isize, max: isize) -> usize {
    value.min(max).max(0) as usize
}
