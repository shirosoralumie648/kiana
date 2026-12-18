//! Overlay composition and viewport hit testing, plus line and cursor rendering helpers.

use super::{
    FocusTarget, OverlayBounds, RenderedOverlayLayout, TuiBase, TuiMouseDispatchResult,
    TuiMouseDispatchTarget, TuiMouseEvent, dispatch_mouse_event, resolve_overlay_layout,
};

/// 光标位置标记（APC 序列，终端忽略，宽度为 0）。
pub const CURSOR_MARKER: &str = "\x1b_kiana:c\x07";
/// 伪光标起始标记。
pub const FAKE_CURSOR_START: &str = "\x1b_kiana:fc\x07";
/// 伪光标结束标记。
pub const FAKE_CURSOR_END: &str = "\x1b_kiana:/fc\x07";

/// 用伪光标标记包住文本（`renderFakeCursor`）。
pub fn render_fake_cursor(text: &str) -> String {
    format!("{FAKE_CURSOR_START}{text}{FAKE_CURSOR_END}")
}

/// 段重置：SGR 重置 + 关闭 OSC 8 链接（TS `SEGMENT_RESET`）。
pub const SEGMENT_RESET: &str = "\x1b[0m\x1b]8;;\x07";

/// `compositeTuiLine(baseLine, overlayLine, startCol, overlayWidth, totalWidth)`：
/// 把 overlay 行合成到基线的固定列区间：overlay 内容从 `startCol` 开始**左对齐**，右侧
/// 补空格到 `overlayWidth`；基线中该区间之外的列原样保留（ANSI 状态由 `extract_segments`
/// 延续），总宽超出 `totalWidth` 时整行按列截断。
///
/// 基行是图片行时原样返回（图片行不能按列切分）。
pub fn composite_tui_line(
    base_line: &str,
    overlay_line: &str,
    start_col: isize,
    overlay_width: usize,
    total_width: usize,
) -> String {
    if crate::terminal_image::is_image_line(base_line) {
        return base_line.to_string();
    }

    // 阶段 1：把基线按 [0, start) / [start, start+overlay_width) / 之后 三段切开；
    // `strict_after = true` 要求 after 只收完整落在区间内的字素，避免半个宽字符。
    let start = usize::try_from(start_col).unwrap_or(0);
    let after_start = start + overlay_width;
    let after_len = total_width.saturating_sub(after_start);
    let base = crate::text::extract_segments(base_line, start, after_start, after_len, true);
    // 阶段 2：overlay 行按列宽裁剪；三段各自补齐到目标宽度（TS 的 max(0, …) 公式）。
    let overlay = crate::text::slice_with_width(overlay_line, 0, overlay_width, true);
    let before_pad = start.saturating_sub(base.before_width);
    let overlay_pad = overlay_width.saturating_sub(overlay.width);
    let actual_before_width = start.max(base.before_width);
    let actual_overlay_width = overlay_width.max(overlay.width);
    let after_target = total_width.saturating_sub(actual_before_width + actual_overlay_width);
    let after_pad = after_target.saturating_sub(base.after_width);
    let result = format!(
        "{}{}{SEGMENT_RESET}{}{}{SEGMENT_RESET}{}{}",
        base.before,
        " ".repeat(before_pad),
        overlay.text,
        " ".repeat(overlay_pad),
        base.after,
        " ".repeat(after_pad),
    );
    // 阶段 3：宽字素的边界误差可能让总宽超出 total_width，按 TS 的兜底再整行裁剪一次。
    if crate::text::visible_width(&result) <= total_width {
        result
    } else {
        crate::text::slice_by_column(&result, 0, total_width, true)
    }
}

struct RenderedOverlay {
    id: usize,
    overlay_lines: Vec<String>,
    row: usize,
    col: isize,
    width: usize,
}

impl TuiBase {
    /// `compositeOverlays(lines, termWidth, termHeight)`（`docs/wiki/reference/spec/tui-core.md` §2.9.12）。
    pub fn composite_overlays(
        &mut self,
        lines: Vec<String>,
        term_width: usize,
        term_height: usize,
    ) -> Vec<String> {
        // 渲染入口：overlay handle 可能刚改过焦点（TS 的 handle 同步改组件属性），先刷新
        // `focused` 标志，保证本次渲染（含 CURSOR_MARKER 的选择）看到与 TS 相同的状态。
        self.flush_pending_focus_sync();
        if !self.core.borrow().has_overlay_entries() {
            self.core
                .borrow_mut()
                .set_rendered_overlay_layouts(Vec::new());
            return lines;
        }
        let mut result = lines;
        self.core.borrow_mut().reset_overlay_bounds();

        let mut rendered: Vec<RenderedOverlay> = Vec::new();
        let mut min_lines_needed = result.len();

        // 阶段 1：收集可见 overlay 并按 focus_order 升序排列。合成时按该顺序叠加，
        // focus_order 更大的最后画，因此视觉上位于最前。
        let mut visible_ids: Vec<(usize, u64)> = {
            let core = self.core.borrow();
            core.overlay_stack
                .iter()
                .filter(|entry| core.is_overlay_visible(entry))
                .map(|entry| (entry.id, entry.focus_order))
                .collect()
        };
        visible_ids.sort_by_key(|(_, focus_order)| *focus_order);

        // 阶段 2：逐个渲染 overlay。第一次布局解析只需要 width/max_height（高度传 0），
        // 等实际渲染出行数后，再用真实高度解析 row/col。
        for (id, _) in visible_ids {
            let entry = self.render_overlay(id, term_width, term_height);
            min_lines_needed = min_lines_needed.max(entry.row + entry.overlay_lines.len());
            rendered.push(entry);
        }

        self.core.borrow_mut().set_rendered_overlay_layouts(
            rendered
                .iter()
                .map(|entry| RenderedOverlayLayout {
                    id: entry.id,
                    row: entry.row,
                    // `row`/`col` 已在上面按单元格向零取整；命中测试的坐标本来就是整格。
                    col: entry.col.max(0) as usize,
                    width: entry.width,
                    height: entry.overlay_lines.len(),
                })
                .collect(),
        );

        // 阶段 3：把画布补到至少覆盖终端高度与最低的 overlay 底边。overlay 的 row 相对
        // "底对齐视口"计算（`viewport_start = 总高 - 终端高`），而不是相对整块画布顶部。
        let working_height = result.len().max(term_height).max(min_lines_needed);
        while result.len() < working_height {
            result.push(String::new());
        }
        let viewport_start = working_height.saturating_sub(term_height);

        // 按 focus_order 升序叠加：后合成的行会覆盖先合成行在同一列区间的内容。
        for entry in &rendered {
            for (index, overlay_line) in entry.overlay_lines.iter().enumerate() {
                let target = viewport_start + entry.row + index;
                if target >= result.len() {
                    continue;
                }
                let truncated = if crate::text::visible_width(overlay_line) > entry.width {
                    crate::text::slice_by_column(overlay_line, 0, entry.width, true)
                } else {
                    overlay_line.clone()
                };
                result[target] = composite_tui_line(
                    &result[target],
                    &truncated,
                    entry.col,
                    entry.width,
                    term_width,
                );
            }
        }
        result
    }

    fn render_overlay(&self, id: usize, term_width: usize, term_height: usize) -> RenderedOverlay {
        let (width, max_height) = {
            let core = self.core.borrow();
            let index = core.overlay_index(id).expect("可见 overlay 在栈中");
            let layout = resolve_overlay_layout(
                core.overlay_stack[index].options.as_ref(),
                0,
                term_width,
                term_height,
            );
            (layout.width, layout.max_height)
        };
        // TS 把 width 原样交给 `component.render(width)`（可能带小数）；Rust 的渲染宽度
        // 是 usize，按 JS 的下标/长度语义向零取整。
        let render_width = if width.is_finite() && width > 0.0 {
            width.trunc() as usize
        } else {
            0
        };
        let render_result = {
            let mut core = self.core.borrow_mut();
            let index = core.overlay_index(id).expect("可见 overlay 在栈中");
            core.overlay_stack[index].component.render(render_width)
        };
        let mut overlay_lines = self.resolve_fake_cursors(render_result);
        // `overlayLines.slice(0, maxHeight)`：`slice` 对小数做 ToIntegerOrInfinity（截断）。
        if let Some(max_height) = max_height {
            let max_height = if max_height.is_finite() && max_height > 0.0 {
                max_height.trunc() as usize
            } else {
                0
            };
            if overlay_lines.len() > max_height {
                overlay_lines.truncate(max_height);
            }
        }
        let (row_f, col_f) = {
            let core = self.core.borrow();
            let index = core.overlay_index(id).expect("可见 overlay 在栈中");
            let layout = resolve_overlay_layout(
                core.overlay_stack[index].options.as_ref(),
                overlay_lines.len(),
                term_width,
                term_height,
            );
            (layout.row, layout.col)
        };
        let row = if row_f.is_finite() && row_f > 0.0 {
            row_f.trunc() as usize
        } else {
            0
        };
        let col = if col_f.is_finite() {
            col_f.trunc() as isize
        } else {
            0
        };
        let width = if width.is_finite() && width > 0.0 {
            width.trunc() as usize
        } else {
            0
        };
        {
            let mut core = self.core.borrow_mut();
            let index = core.overlay_index(id).expect("可见 overlay 在栈中");
            core.overlay_stack[index].bounds = Some(OverlayBounds {
                row,
                col: col.max(0) as usize,
                width,
                height: overlay_lines.len(),
            });
        }
        RenderedOverlay {
            id,
            overlay_lines,
            row,
            col,
            width,
        }
    }

    /// `dispatchMouseToOverlay(event)`：按最近一次渲染的 overlay 边界做命中测试。
    ///
    /// 从视觉最前（`focus_order` 最大，即 `rendered_overlay_layouts` 的末尾）往前找，第一个
    /// 包含 `screen_x`/`screen_y` 的 overlay 会把事件改写成局部坐标后交给
    /// [`dispatch_mouse_event`]。返回 `(是否命中 overlay 区域, 分发结果)`：命中即消费这次
    /// 鼠标事件，即使组件返回 `None`（结果也为 `None`），调用方不应再把它交给普通子项。
    pub fn dispatch_mouse_to_overlay(
        &mut self,
        event: &TuiMouseEvent,
    ) -> (bool, Option<TuiMouseDispatchResult>) {
        // 鼠标入口：先把 handle 路径挂起的 `focused` 标志刷到组件（同 TS 的同步语义）。
        self.flush_pending_focus_sync();
        let layouts = self.core.borrow().rendered_overlay_layouts().to_vec();
        for layout in layouts.iter().rev() {
            if event.screen_x < layout.col as isize
                || event.screen_x >= (layout.col + layout.width) as isize
                || event.screen_y < layout.row as isize
                || event.screen_y >= (layout.row + layout.height) as isize
            {
                continue;
            }
            let mut core = self.core.borrow_mut();
            let Some(index) = core.overlay_index(layout.id) else {
                continue;
            };
            let mut component_event = event.clone();
            component_event.x = event.screen_x - layout.col as isize;
            component_event.y = event.screen_y - layout.row as isize;
            component_event.width = layout.width;
            component_event.height = layout.height;
            let result = dispatch_mouse_event(
                core.overlay_stack[index].component.as_mut(),
                &component_event,
            );
            return match result {
                Some(result) => {
                    let focus_target = if result.focus == Some(true) {
                        Some(FocusTarget::Overlay { id: layout.id })
                    } else {
                        None
                    };
                    (
                        true,
                        Some(TuiMouseDispatchResult {
                            handled: true,
                            target: TuiMouseDispatchTarget {
                                origin_x: layout.col as isize,
                                origin_y: layout.row as isize,
                                width: layout.width,
                                height: layout.height,
                            },
                            focus_target,
                        }),
                    )
                }
                None => (true, None),
            };
        }
        (false, None)
    }

    /// `applyLineResets(lines)`：非图片行补 `normalizeTerminalOutput(line) + SEGMENT_RESET`。
    pub fn apply_line_resets(&self, mut lines: Vec<String>) -> Vec<String> {
        for line in &mut lines {
            if !crate::terminal_image::is_image_line(line) {
                let text = self.render_color_mode.filter_line(line);
                *line = format!(
                    "{}{SEGMENT_RESET}",
                    crate::text::normalize_terminal_output(&text)
                );
            }
        }
        lines
    }

    pub(crate) fn selection_uses_reverse_video(&self) -> bool {
        use crate::accessibility::RenderColorMode;

        matches!(
            self.render_color_mode,
            RenderColorMode::Monochrome | RenderColorMode::Ansi16
        )
    }

    /// `resolveFakeCursors(lines)`：伪光标标记 → 反显；显示硬件光标时丢掉聚焦光标处的伪光标。
    pub fn resolve_fake_cursors(&self, lines: Vec<String>) -> Vec<String> {
        lines
            .into_iter()
            .map(|line| {
                if !line.contains(FAKE_CURSOR_START) {
                    return line;
                }
                let resolved = if self.get_show_hardware_cursor() {
                    strip_focused_fake_cursor(&line)
                } else {
                    line
                };
                resolved
                    .replace(FAKE_CURSOR_START, "\x1b[7m")
                    .replace(FAKE_CURSOR_END, "\x1b[27m")
            })
            .collect()
    }

    /// `extractCursorPosition(lines, height)`：找最后一个 `CURSOR_MARKER`，把它剥掉并返回位置。
    pub fn extract_cursor_position(
        &self,
        lines: &mut [String],
        height: usize,
    ) -> Option<(usize, usize)> {
        let viewport_top = lines.len().saturating_sub(height);
        for row in (viewport_top..lines.len()).rev() {
            let Some(marker_index) = lines[row].find(CURSOR_MARKER) else {
                continue;
            };
            let before = &lines[row][..marker_index];
            let col = crate::text::visible_width(before);
            let mut next = String::with_capacity(lines[row].len());
            next.push_str(before);
            next.push_str(&lines[row][marker_index + CURSOR_MARKER.len()..]);
            lines[row] = next;
            return Some((row, col));
        }
        None
    }
}

/// `line.replace(FOCUSED_FAKE_CURSOR, "$1$2")`：**只替换第一处**。
///
/// TS 的 `FOCUSED_FAKE_CURSOR` 是没有 `g` 标志的正则：
/// `/(\x1b_kiana:c\x07)\x1b_kiana:fc\x07(.*?)(?:\x1b_kiana:\/fc\x07|$)/s`。
/// `String.prototype.replace` 的非全局形式只替换**最左边的一处**匹配：正则引擎从左到右
/// 逐个起点尝试，因此匹配点是"第一个紧跟 `FAKE_CURSOR_START` 的 `CURSOR_MARKER`"——前面
/// 那些后面不跟伪光标的 marker 会被跳过，但匹配**之后**的伪光标对不会被处理。
fn strip_focused_fake_cursor(line: &str) -> String {
    let mut search_from = 0;
    let start = loop {
        let Some(relative) = line[search_from..].find(CURSOR_MARKER) else {
            return line.to_string();
        };
        let start = search_from + relative;
        let after_marker = start + CURSOR_MARKER.len();
        if line[after_marker..].starts_with(FAKE_CURSOR_START) {
            break start;
        }
        search_from = after_marker;
    };
    let after_marker = start + CURSOR_MARKER.len();
    let body_start = after_marker + FAKE_CURSOR_START.len();
    let body_rest = &line[body_start..];
    let end = body_rest.find(FAKE_CURSOR_END).unwrap_or(body_rest.len());
    let mut result = String::with_capacity(line.len());
    result.push_str(&line[..after_marker]);
    result.push_str(&body_rest[..end]);
    if end < body_rest.len() {
        result.push_str(&body_rest[end + FAKE_CURSOR_END.len()..]);
    }
    result
}
