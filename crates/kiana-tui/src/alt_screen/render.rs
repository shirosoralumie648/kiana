//! 生成视口帧，管理 Kitty 图片缓存、提示与 flash 合成及差分写出。
//! 备用屏的渲染和生命周期入口调用这里的帧处理与清理方法。

use super::*;

impl TuiAltScreen {
    // -- 渲染调度 ---------------------------------------------------------

    /// 宿主渲染循环入口（TS `TuiBase.requestRender()` 的 `nextTick(scheduleRender)`）。
    ///
    /// 宿主只能通过本方法查询调度决策（[`TuiBase`] 由 `TuiAltScreen` 独占）。除了
    /// `TuiBase` 的重绘标志外，这里还统一驱动 TS 里那些 **`setTimeout`/`setInterval` +
    /// `requestRender()`** 的定时器；Rust 侧没有执行器，改由宿主轮询：
    ///
    /// - flash 到期（[`crate::flash::AltScreenFlashContainer`] 的 `setTimeout`）→ 到期渲染；
    /// - 滚动条自动隐藏（`ScrollView` 的 `setTimeout`，见
    ///   [`ScrollLayoutState::poll_timers`]）→ 到期渲染；
    /// - 选择自动滚动（TS 的 `setInterval(50ms)`）→ 每 50 ms 渲染一次。
    ///
    /// 任意一个定时器到期都返回 `Now`；未到期时返回最早的 `Wait`，让宿主在被唤醒后重新查询。
    /// `Wait` 的单位是毫秒（`RenderDecision::Wait(f64)`）。
    ///
    /// 优先处理已请求的帧；空闲时检查 flash、选择自动滚动和滚动视图定时器，并用
    /// [`ScrollLayoutState::poll_timers`] 结算到期状态。最后合并终端粘贴恢复的截止时间，
    /// 让宿主及时轮询。
    ///
    /// 因此，只有走定时器分支时才应把本方法当作"推进定时器"的入口，而不是纯查询。
    pub fn render_decision(&mut self) -> RenderDecision {
        let decision = self.base.frame_decision();
        if !matches!(decision, RenderDecision::Idle) {
            return self.base.with_paste_wakeup(decision);
        }
        let now = Instant::now();
        let mut next_deadline: Option<Instant> = None;
        let mut merge = |deadline: Instant| {
            next_deadline = Some(next_deadline.map_or(deadline, |current| current.min(deadline)));
        };
        if let Some(deadline) = self.state.borrow().flashes.borrow().next_deadline() {
            merge(deadline);
        }
        if let Some(deadline) = self.selection_auto_scroll_deadline() {
            merge(deadline);
        }
        for scroll_view in self.layout_scroll_views() {
            let timers = scroll_view.poll_timers();
            if timers.settled {
                // 定时器刚好到期（TS 的 setTimeout 回调），必须渲染一帧。
                return RenderDecision::Now;
            }
            if let Some(deadline) = timers.next_deadline {
                merge(deadline);
            }
        }
        let decision = match next_deadline {
            Some(deadline) if deadline <= now => RenderDecision::Now,
            Some(deadline) => {
                RenderDecision::Wait(deadline.saturating_duration_since(now).as_secs_f64() * 1000.0)
            }
            None => RenderDecision::Idle,
        };
        self.base.with_paste_wakeup(decision)
    }

    /// 选择自动滚动的下一个 tick 时刻（TS `setInterval(() => this.autoScrollSelection(), 50)`）。
    fn selection_auto_scroll_deadline(&self) -> Option<Instant> {
        let state = self.state.borrow();
        if state.selection_auto_scroll_direction == 0 {
            return None;
        }
        state
            .selection_auto_scroll_last_tick
            .map(|last| last + Duration::from_millis(AUTO_SCROLL_INTERVAL_MS))
    }

    /// 当前布局树里的全部滚动视图（按出现顺序去重）。
    pub(super) fn layout_scroll_views(&self) -> Vec<Rc<dyn ScrollLayoutState>> {
        let layout = self.state.borrow().current_layout.clone();
        let Some(layout) = layout else {
            return Vec::new();
        };
        let mut views = Vec::new();
        collect_layout_scroll_views(&layout.root, &mut HashSet::new(), &mut views);
        views
    }

    /// 把 `requestRender` 回调装到布局树里的每个滚动视图上（TS 每次 `updateLayout` 都覆盖）。
    fn install_scroll_request_render(&self, layout: &LayoutFrame, callback: &Rc<dyn Fn()>) {
        let mut views = Vec::new();
        collect_layout_scroll_views(&layout.root, &mut HashSet::new(), &mut views);
        for scroll_view in views {
            scroll_view.set_request_render(Some(Rc::clone(callback)));
        }
    }

    /// 宿主决定渲染时调用（`TuiBase.takeRenderDecisionNow` 的等价物 + flash 到期唤醒）。
    ///
    /// 返回 `true` 表示现在应当调用 [`Tui::render_now`]。
    ///
    /// 与 [`TuiBase::take_render_decision_now`] 的区别：后者只认 `TuiBase` 的重绘标志；这里在
    /// 它为假时还会查询定时器，若为 `Now` 则调用 [`TuiBase::begin_render_now`] 消费一次
    /// （清重绘标志并更新 `lastRenderAt`，维持 16 ms 节流窗口）。
    pub fn take_render_decision_now(&mut self) -> bool {
        if self.base.take_render_decision_now() {
            return true;
        }
        if matches!(self.render_decision(), RenderDecision::Now) {
            self.base.begin_render_now(false);
            return true;
        }
        false
    }

    /// `resetRenderState()`（override）：丢弃上一帧快照与布局，使下一帧走全量重绘。
    pub(super) fn reset_render_state_alt(&mut self) {
        let mut state = self.state.borrow_mut();
        state.previous_screen = Vec::new();
        state.screen_selection.clear();
        state.previous_screen_width = 0;
        state.previous_screen_height = 0;
        state.current_layout = None;
    }

    /// `compositeScrollToEndIndicator(screen, layout, width)`。
    ///
    /// 每帧先清空上一帧的点击矩形；只有主滚动视图配置了 `followEnd` 且当前**不在**末尾、
    /// 且有回调时才绘制。标签居中放在视口最后一行，宽度同时受 clip 与滚动条列限制，
    /// 绘制成功时记录矩形供 `handle_scroll_to_end_indicator_mouse_event` 命中。
    fn composite_scroll_to_end_indicator(
        &mut self,
        screen: Vec<String>,
        layout: &LayoutFrame,
        width: usize,
    ) -> Vec<String> {
        self.state.borrow_mut().scroll_to_end_indicator_rect = None;
        let Some(indicator) = self.scroll_to_end_indicator.clone() else {
            return screen;
        };
        let scroll_view = layout
            .primary_scroll_view
            .clone()
            .unwrap_or_else(|| Rc::clone(&self.implicit_state));
        let follow_end = scroll_view
            .scroll_view_control()
            .map(ScrollViewControl::follow_end)
            .unwrap_or(false);
        let is_following_end = scroll_view
            .scroll_view_control()
            .map(ScrollViewControl::is_following_end)
            .unwrap_or(false);
        if !follow_end || is_following_end {
            return screen;
        }
        let Some(box_) = get_scroll_view_box(layout, &scroll_view) else {
            return screen;
        };
        let clip = box_.clip;
        if clip.width == 0 || clip.height == 0 {
            return screen;
        }
        let row = clip.y + clip.height as isize - 1;
        if row < 0 || row as usize >= screen.len() || is_image_line(&screen[row as usize]) {
            return screen;
        }
        let scrollbar_column = get_scrollbar_geometry(box_).map(|geometry| geometry.column);
        let label = truncate_to_width(&indicator(), clip.width, "", false);
        let label_width = visible_width(&label);
        let column = clip.x + ((clip.width as isize - label_width as isize) / 2);
        let right_edge = scrollbar_column.unwrap_or(clip.x + clip.width as isize);
        let available_width = (right_edge - column).max(0) as usize;
        let text = truncate_to_width(&label, available_width, "", false);
        let text_width = visible_width(&text);
        if text_width == 0 {
            return screen;
        }
        let mut result = screen;
        let base_line = result[row as usize].clone();
        result[row as usize] = composite_tui_line(&base_line, &text, column, text_width, width);
        self.state.borrow_mut().scroll_to_end_indicator_rect = Some(ScrollToEndIndicatorRect {
            row: row as usize,
            column,
            width: text_width,
        });
        result
    }

    /// `compositeFlashes(screen, width, height)`。
    ///
    /// flash 行按底部对齐取最后 `height` 行（多余的上方条目丢弃），屏幕不足 `height` 时
    /// 补空行；每条消息右对齐合成到对应行，宽度为 0 的行跳过。
    fn composite_flashes(&self, screen: Vec<String>, width: usize, height: usize) -> Vec<String> {
        let flash_lines_all = self.state.borrow().flashes.borrow_mut().render(width);
        let flash_lines: Vec<String> = if flash_lines_all.len() > height {
            flash_lines_all[flash_lines_all.len() - height..].to_vec()
        } else {
            flash_lines_all
        };
        if flash_lines.is_empty() {
            return screen;
        }
        let mut result = screen;
        while result.len() < height {
            result.push(String::new());
        }
        for (row, line) in flash_lines.iter().enumerate() {
            let flash_width = visible_width(line);
            if flash_width == 0 {
                continue;
            }
            let base_line = result[row].clone();
            result[row] = composite_tui_line(
                &base_line,
                line,
                width as isize - flash_width as isize,
                flash_width,
                width,
            );
        }
        result
    }

    // -- 渲染 -------------------------------------------------------------

    /// `doRender()`（`spec/tui-core.md` §2.13.12，逐句）。
    ///
    /// 渲染路径中唯一真正写终端的地方：布局 → 高亮/合成 → 差分 → 写出 → 记录快照。
    pub(super) fn do_render(&mut self) {
        // 已停止或未进入备用屏时渲染是空操作；两者任一为真都不写终端。
        if self.base.stopped.get() || !self.state.borrow().alt_screen_active {
            return;
        }
        let width = self.terminal_columns().max(1);
        let height = self.terminal_rows().max(1);

        // 有显式布局根时用它；否则用包住隐式子文档的滚动视图。
        let root = self
            .state
            .borrow()
            .layout_root_shared
            .clone()
            .unwrap_or_else(|| Rc::clone(&self.implicit_root));
        let uses_implicit_document = self.uses_implicit_document();
        let pending = Rc::clone(&self.state.borrow().pending_render);
        // 布局器只借用调用期的 `&dyn Fn()`，而滚动视图需要 `'static` 回调；这里每次渲染
        // 重新构造一个，同时置帧内 pending 与宿主可见的 renderRequested。搜索不借用这个
        // 回调：它通过 TuiBase 的 request_render 请求重绘。
        let request_render: Rc<dyn Fn()> = {
            let pending = Rc::clone(&pending);
            let render_requested = Rc::clone(&self.render_requested);
            Rc::new(move || {
                pending.set(true);
                render_requested.set(true);
            })
        };
        // 隐式文档渲染期间子组件必须位于文档对象里（TS `implicitDocument` 直接读 `this.children`）。
        if uses_implicit_document {
            self.swap_children_into_document();
        }
        let render_layout = || {
            crate::selection_metadata::capture(|| {
                render_layout_frame(
                    Rc::clone(&root),
                    width as f64,
                    height as f64,
                    request_render.as_ref(),
                )
            })
        };
        let mut next_layout = render_layout();
        self.install_scroll_request_render(&next_layout, &request_render);
        // 搜索的选中项可能改变滚动位置：`refresh_search` 返回 true 时只重排一次（不循环）。
        if self.refresh_search(&next_layout) {
            next_layout = render_layout();
            self.install_scroll_request_render(&next_layout, &request_render);
        }
        if uses_implicit_document {
            self.restore_children_from_document();
        }

        // 先解析伪光标再高亮/合成：它们只跟踪 SGR。
        let layout_lines: Vec<String> = next_layout
            .lines
            .iter()
            .map(|line| strip_osc133_zone_prefix(line))
            .collect();
        let mut screen = self.base.resolve_fake_cursors(layout_lines);
        screen = self.apply_search_highlights(screen, &next_layout);
        screen = self.composite_scroll_to_end_indicator(screen, &next_layout, width);
        let (composite, screen_selection) = self.composite_selection(screen, &next_layout);
        screen = composite;
        screen = self.composite_flashes(screen, width, height);

        // 光标提取要在行重置/截断之前：它扫描最后 `height` 行里最后一个 `CURSOR_MARKER`，
        // 返回其可见列并删除标记；没有标记时隐藏硬件光标。
        let cursor_pos = self.base.extract_cursor_position(&mut screen, height);
        screen = self
            .base
            .apply_line_resets(screen)
            .into_iter()
            .map(|line| {
                if is_image_line(&line) || visible_width(&line) <= width {
                    line
                } else {
                    slice_by_column(&line, 0, width, true)
                }
            })
            .collect();

        // 取上一帧快照：首帧或尺寸变化 → 全量重绘；`changed_rows` 逐行比较处理后的最终行。
        let (previous_screen, previous_width, previous_height, image_protocol) = {
            let state = self.state.borrow();
            (
                state.previous_screen.clone(),
                state.previous_screen_width,
                state.previous_screen_height,
                state.image_protocol,
            )
        };
        let full_redraw =
            previous_screen.is_empty() || previous_width != width || previous_height != height;
        let changed_rows: Vec<bool> = screen
            .iter()
            .enumerate()
            .map(|(row, line)| Some(line) != previous_screen.get(row))
            .collect();
        // 图片行本身或它原来所在的行发生变化 → 图片锚点需要重画。
        let image_anchors_need_redraw = screen.iter().enumerate().any(|(row, line)| {
            changed_rows[row]
                && (is_image_line(line)
                    || is_image_line(previous_screen.get(row).map(String::as_str).unwrap_or("")))
        });
        let term_program = std::env::var("TERM_PROGRAM")
            .map(|value| value.to_lowercase())
            .unwrap_or_default();
        // TS `Boolean(process.env.WEZTERM_PANE)`：变量存在但为空串时为 false。
        let is_wez_term = std::env::var("WEZTERM_PANE").is_ok_and(|value| !value.is_empty())
            || term_program == "wezterm";
        // WezTerm + Kitty 的额外条件：锚点行没变，但图片放置区覆盖的某行变了，也要重画图片。
        let image_cells_need_redraw = !image_anchors_need_redraw
            && is_wez_term
            && image_protocol == Some(ImageProtocol::Kitty)
            && changed_rows.iter().any(|changed| *changed)
            && screen.iter().enumerate().any(|(row, line)| {
                let Some(placement_rows) = get_kitty_image_placement_rows(line) else {
                    return false;
                };
                (row..row + placement_rows)
                    .any(|covered| changed_rows.get(covered).copied().unwrap_or(false))
            });
        let images_need_redraw = image_anchors_need_redraw || image_cells_need_redraw;
        let redraw_images = full_redraw || images_need_redraw;
        let had_uploaded_kitty_images = !self.state.borrow().uploaded_kitty_images.is_empty();
        // 只有"要重画图片且协议是 Kitty"时才走缓存处理：`prepared_lines` 把传输代次未变的
        // 图片行替换成图片放置给出的 `replacement_line`，`evicted_image_deletion` 是淘汰
        // 图片的删除序列。
        let (prepared_lines, evicted_image_deletion) =
            if redraw_images && image_protocol == Some(ImageProtocol::Kitty) {
                self.prepare_kitty_screen(screen.clone())
            } else {
                (screen.clone(), String::new())
            };

        let mut buffer = String::from(BEGIN_SYNCHRONIZED_OUTPUT);
        // 全量重绘：先删图片再清屏。Kitty 且缓存非空时只删 placements；否则调用
        // `delete_kitty_images()`（Kitty 无缓存时删除全部图片，非 Kitty 协议不产生删除序列，
        // 依赖随后清屏）。局部重绘但图片需要重画时，iTerm2 用清屏、Kitty 删全部 placements。
        if full_redraw {
            self.base.full_redraw_count += 1;
            let clear_images =
                if image_protocol == Some(ImageProtocol::Kitty) && had_uploaded_kitty_images {
                    delete_all_kitty_placements()
                } else {
                    self.delete_kitty_images()
                };
            buffer.push_str(&clear_images);
            buffer.push_str("\x1b[2J");
        } else if images_need_redraw {
            if image_protocol == Some(ImageProtocol::Iterm2) {
                buffer.push_str("\x1b[2J");
            } else if image_protocol == Some(ImageProtocol::Kitty) {
                buffer.push_str(&delete_all_kitty_placements());
            }
        }
        buffer.push_str(&evicted_image_deletion);

        // 某行是否需要重写：非全量、非图片重画、且最终行与上一帧相同则跳过。
        let row_unchanged = |row: usize| {
            !full_redraw && !images_need_redraw && screen.get(row) == previous_screen.get(row)
        };
        // WezTerm + Kitty + 屏幕含图片行：图片分三遍写——先清所有变更行，再写非图片行，
        // 最后写图片行（图片在文本之后定位）。
        let draw_kitty_images_last = redraw_images
            && image_protocol == Some(ImageProtocol::Kitty)
            && screen.iter().any(|line| is_image_line(line))
            && is_wez_term;
        if draw_kitty_images_last {
            // 第一遍：清空所有变更行。
            for row in 0..height {
                if row_unchanged(row) {
                    continue;
                }
                buffer.push_str(&format!("\x1b[{};1H\x1b[2K", row + 1));
            }
            // 第二遍：写非图片行。
            for row in 0..height {
                if row_unchanged(row) {
                    continue;
                }
                if prepared_lines
                    .get(row)
                    .map(|line| is_image_line(line))
                    .unwrap_or(false)
                {
                    continue;
                }
                buffer.push_str(&format!(
                    "\x1b[{};1H{}",
                    row + 1,
                    prepared_lines.get(row).cloned().unwrap_or_default()
                ));
            }
            // 第三遍：写图片行。
            for row in 0..height {
                if row_unchanged(row) {
                    continue;
                }
                if !prepared_lines
                    .get(row)
                    .map(|line| is_image_line(line))
                    .unwrap_or(false)
                {
                    continue;
                }
                buffer.push_str(&format!(
                    "\x1b[{};1H{}",
                    row + 1,
                    prepared_lines.get(row).cloned().unwrap_or_default()
                ));
            }
        } else {
            // 常规路径：逐行定位、清行、写内容；未变化的行跳过。
            for row in 0..height {
                if row_unchanged(row) {
                    continue;
                }
                buffer.push_str(&format!(
                    "\x1b[{};1H\x1b[2K{}",
                    row + 1,
                    prepared_lines.get(row).cloned().unwrap_or_default()
                ));
            }
        }

        // 光标定位：终端行列从 1 开始，列夹到 `width` 内；没有标记时隐藏硬件光标，
        // 有标记时按 `show_hardware_cursor` 决定显示/隐藏（逻辑光标用反色模拟）。
        if let Some((cursor_row, cursor_col)) = cursor_pos {
            buffer.push_str(&format!(
                "\x1b[{};{}H",
                cursor_row + 1,
                (width - 1).min(cursor_col) + 1
            ));
            buffer.push_str(if self.base.get_show_hardware_cursor() {
                "\x1b[?25h"
            } else {
                "\x1b[?25l"
            });
        } else {
            buffer.push_str("\x1b[?25l");
        }
        buffer.push_str(END_SYNCHRONIZED_OUTPUT);
        self.terminal_write(&buffer);

        // 写出之后才更新快照：下一次差分以本次实际写出的行为基准。
        {
            let mut state = self.state.borrow_mut();
            state.previous_screen = screen;
            state.screen_selection = screen_selection;
            state.previous_screen_width = width;
            state.previous_screen_height = height;
            state.current_layout = Some(next_layout);
        }
        // 渲染期间内部组件可能请求过重绘：清掉帧内标志，合并成一次新的宿主重绘请求，
        // 而不是在本次帧里递归渲染。
        if pending.get() {
            pending.set(false);
            self.base.request_render(false);
        }
    }
}

/// 剥掉行首的一个或多个 OSC 133 区域标记（`OSC133_ZONE_PREFIX`）。
///
/// 标记形如 `\x1b]133;A` / `B` / `C`，以 BEL（`\x07`）或 ST（`\x1b\\`）结尾；只剥离行首
/// 连续出现的这几种标记，遇到其它标签或没有合法终止符就停止，剩余内容原样返回。
pub(super) fn strip_osc133_zone_prefix(line: &str) -> String {
    let mut rest = line;
    while let Some(after_prefix) = rest.strip_prefix("\x1b]133;") {
        let mut chars = after_prefix.char_indices();
        let Some((_, tag)) = chars.next() else {
            break;
        };
        if !matches!(tag, 'A' | 'B' | 'C') {
            break;
        }
        let after_tag = &after_prefix[tag.len_utf8()..];
        if let Some(next) = after_tag.strip_prefix('\x07') {
            rest = next;
            continue;
        }
        if let Some(next) = after_tag.strip_prefix("\x1b\\") {
            rest = next;
            continue;
        }
        break;
    }
    rest.to_string()
}

/// 深度优先收集布局盒树里的滚动视图（按出现顺序去重）。
///
/// 去重键是 `ScrollLayoutState` 的 `Rc` 指针：同一个 `ScrollView` 可能通过共享句柄在布局树
/// 里出现多次（每个布局条目各有一个 `LayoutNode::Scroll`），它们指向同一滚动状态，因此只
/// 收集/处理一次。
fn collect_layout_scroll_views(
    box_: &LayoutBox,
    seen: &mut HashSet<usize>,
    out: &mut Vec<Rc<dyn ScrollLayoutState>>,
) {
    if let Some(scroll_view) = box_.scroll_view.as_ref() {
        let key = Rc::as_ptr(scroll_view) as *const () as usize;
        if seen.insert(key) {
            out.push(Rc::clone(scroll_view));
        }
    }
    for child in &box_.children {
        collect_layout_scroll_views(child, seen, out);
    }
}
