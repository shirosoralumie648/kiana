//! 生成编辑器文本、滚动边框和补全菜单的终端布局。
//! 将鼠标坐标转换为候选条目或文本光标位置。

use crate::text::{slice_by_column, visible_width};
use crate::tui::{
    Component, TuiMouseButton, TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType,
    render_fake_cursor,
};

use super::utf16::{utf16_len, utf16_prefix, utf16_slice, utf16_suffix};
use super::{BorderRenderFn, CURSOR_MARKER, Editor, word_wrap_line};

// ============================================================================
// 滚动指示边框
// ============================================================================

/// `createScrollBorder(direction, hiddenLineCount, width)`。
///
/// 按可用宽度依次尝试三种形态：
/// 1. 标签（` ↑ N more `，前后各一空格）外还能余出 2 列：标签居中，两侧用 `─` 填满；
/// 2. 放得下左对齐的 `indicator`（`─── ↑ N more `）：右侧补 `─`；
/// 3. 都放不下：把 `indicator` 按列宽截到 `width - visible_width(ellipsis)` 后拼 `...`，
///    保证不切坏宽字符。
///
/// `width == 0` 时返回空串。返回的是未着色文本；调用方
/// [`Editor::base_top_border`]/[`Editor::base_bottom_border`] 再统一着色。
fn create_scroll_border(direction: &str, hidden_line_count: usize, width: usize) -> String {
    let available_width = width;
    let label = format!(" {direction} {hidden_line_count} more ");
    let label_width = visible_width(&label);
    if label_width + 2 <= available_width {
        let left_width = (available_width - label_width) / 2;
        return format!(
            "{}{}{}",
            "─".repeat(left_width),
            label,
            "─".repeat(available_width - left_width - label_width)
        );
    }

    let indicator = format!("─── {direction} {hidden_line_count} more ");
    let remaining = available_width.saturating_sub(visible_width(&indicator));
    // `remaining >= 0` 在 usize 上恒真（JS 的 `availableWidth - visibleWidth(indicator)` 可能为负，
    // 此时 `remaining >= 0` 为 false，落到省略号分支）。
    if visible_width(&indicator) <= available_width {
        return format!("{indicator}{}", "─".repeat(remaining));
    }

    let ellipsis: String = "...".chars().take(available_width).collect();
    let indicator_width = available_width.saturating_sub(visible_width(&ellipsis));
    format!(
        "{}{}",
        slice_by_column(&indicator, 0, indicator_width, true),
        ellipsis
    )
}

/// 一条布局行（TS `LayoutLine`）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct LayoutLine {
    text: String,
    has_cursor: bool,
    cursor_pos: Option<usize>,
}

impl Editor {
    /// TS `protected renderTopBorder` 的覆写点。
    ///
    /// `Some` 时替代默认上边框渲染；`None` 恢复默认实现。回调参数见 [`BorderRenderFn`]。
    pub fn set_top_border_renderer(&mut self, renderer: Option<BorderRenderFn>) {
        self.top_border_renderer = renderer;
    }

    /// TS `protected renderBottomBorder` 的覆写点。
    ///
    /// `Some` 时替代默认下边框渲染；`None` 恢复默认实现。
    pub fn set_bottom_border_renderer(&mut self, renderer: Option<BorderRenderFn>) {
        self.bottom_border_renderer = renderer;
    }

    /// `getPaddingX()`。
    pub fn get_padding_x(&self) -> usize {
        self.padding_x
    }

    /// `setPaddingX(padding)`。
    ///
    /// 非法值按 0；只有值真的变化时才请求重绘。渲染时实际使用的 padding 还会被
    /// `(width - 1) / 2` 限制（见 [`Editor::render_editor`]）。
    pub fn set_padding_x(&mut self, padding: f64) {
        let new_padding = if padding.is_finite() {
            padding.max(0.0).floor() as usize
        } else {
            0
        };
        if self.padding_x != new_padding {
            self.padding_x = new_padding;
            self.tui.request_render();
        }
    }

    // ------------------------------------------------------------------
    // render
    // ------------------------------------------------------------------

    /// Default top border, used by custom border renderers for composition.
    pub fn base_top_border(&self, width: usize, hidden_line_count: usize) -> String {
        let border = if hidden_line_count > 0 {
            create_scroll_border("↑", hidden_line_count, width)
        } else {
            "─".repeat(width)
        };
        (self.border_color)(&border)
    }

    /// TS `super.renderBottomBorder(width, hiddenLineCount)`。
    ///
    /// 与 [`Editor::base_top_border`] 相同，只是滚动指示方向为 `↓`。
    pub fn base_bottom_border(&self, width: usize, hidden_line_count: usize) -> String {
        let border = if hidden_line_count > 0 {
            create_scroll_border("↓", hidden_line_count, width)
        } else {
            "─".repeat(width)
        };
        (self.border_color)(&border)
    }

    fn render_top_border(&self, width: usize, hidden_line_count: usize) -> String {
        let base = self.base_top_border(width, hidden_line_count);
        match &self.top_border_renderer {
            Some(renderer) => renderer(width, hidden_line_count, self.border_color.as_ref(), &base),
            None => base,
        }
    }

    fn render_bottom_border(&self, width: usize, hidden_line_count: usize) -> String {
        if self.focused {
            let scroll = if hidden_line_count == 0 {
                String::new()
            } else {
                format!(" ↓ {hidden_line_count}")
            };
            if let Some(preview) = self.paste_preview(width.saturating_sub(visible_width(&scroll)))
            {
                return (self.border_color)(&format!("{preview}{scroll}"));
            }
        }
        let base = self.base_bottom_border(width, hidden_line_count);
        match &self.bottom_border_renderer {
            Some(renderer) => renderer(width, hidden_line_count, self.border_color.as_ref(), &base),
            None => base,
        }
    }

    /// `layoutText(contentWidth)`：逻辑行 → 视觉行。
    ///
    /// - 空文档（一行且为空）产出一条带光标的空行；否则每个逻辑行至少一条。
    /// - 行宽不超过 `content_width` 时原样一条；超宽时用 [`word_wrap_line`] 切分（分段带
    ///   paste marker 原子信息）。
    /// - 光标归属：当前行的**最后一块**接受 `cursor_col == end_index` 的行尾位置，其余块用
    ///   半开区间 `[start, end)`；`cursor_pos` 换算成块内相对偏移。
    ///
    /// `LayoutLine.text` 是显示文本（不含边框/padding），`cursor_pos` 是 UTF-16 相对偏移；
    /// [`Editor::render_editor`] 再按它切出伪光标。
    fn layout_text(&self, content_width: usize) -> Vec<LayoutLine> {
        let mut layout_lines: Vec<LayoutLine> = Vec::new();

        if self.state.lines.is_empty()
            || (self.state.lines.len() == 1 && self.state.lines[0].is_empty())
        {
            layout_lines.push(LayoutLine {
                text: String::new(),
                has_cursor: true,
                cursor_pos: Some(0),
            });
            return layout_lines;
        }

        for (i, line) in self.state.lines.iter().enumerate() {
            let line = line.as_str();
            let is_current_line = i == self.state.cursor_line;
            let line_visible_width = visible_width(line);

            if line_visible_width <= content_width {
                if is_current_line {
                    layout_lines.push(LayoutLine {
                        text: line.to_string(),
                        has_cursor: true,
                        cursor_pos: Some(self.state.cursor_col),
                    });
                } else {
                    layout_lines.push(LayoutLine {
                        text: line.to_string(),
                        has_cursor: false,
                        cursor_pos: None,
                    });
                }
            } else {
                let segments = self.segment_graphemes(line);
                let chunks = word_wrap_line(line, content_width, Some(&segments));

                for (chunk_index, chunk) in chunks.iter().enumerate() {
                    let cursor_pos = self.state.cursor_col;
                    let is_last_chunk = chunk_index == chunks.len() - 1;

                    let mut has_cursor_in_chunk = false;
                    let mut adjusted_cursor_pos = 0usize;

                    if is_current_line {
                        if is_last_chunk {
                            // 最后一块必须接受“行尾”位置（cursor_col == end_index），
                            // 否则光标停在行尾时没有块认领它。
                            has_cursor_in_chunk = cursor_pos >= chunk.start_index;
                            adjusted_cursor_pos = cursor_pos.saturating_sub(chunk.start_index);
                        } else {
                            has_cursor_in_chunk =
                                cursor_pos >= chunk.start_index && cursor_pos < chunk.end_index;
                            if has_cursor_in_chunk {
                                adjusted_cursor_pos = cursor_pos - chunk.start_index;
                                // 防御性夹取：相对偏移不能超过块文本长度。
                                let text_len = utf16_len(&chunk.text);
                                if adjusted_cursor_pos > text_len {
                                    adjusted_cursor_pos = text_len;
                                }
                            }
                        }
                    }

                    if has_cursor_in_chunk {
                        layout_lines.push(LayoutLine {
                            text: chunk.text.clone(),
                            has_cursor: true,
                            cursor_pos: Some(adjusted_cursor_pos),
                        });
                    } else {
                        layout_lines.push(LayoutLine {
                            text: chunk.text.clone(),
                            has_cursor: false,
                            cursor_pos: None,
                        });
                    }
                }
            }
        }

        layout_lines
    }

    /// Keep the transcript visible when the terminal is split horizontally.
    fn max_visible_lines(&self) -> usize {
        let rows = self.tui.rows();
        match rows {
            0..=5 => 1,
            6..=11 => 2,
            12..=17 => 3,
            _ => (rows.saturating_mul(3) / 10).max(5),
        }
    }

    /// Render the text, borders and completions within the current terminal dimensions.
    pub fn render_editor(&mut self, width: usize) -> Vec<String> {
        self.tick();

        let max_padding = width.saturating_sub(1) / 2;
        let padding_x = self.padding_x.min(max_padding);
        let content_width = width.saturating_sub(padding_x * 2).max(1);

        let layout_width = content_width
            .saturating_sub(usize::from(padding_x == 0))
            .max(1);

        self.last_width = layout_width;

        let layout_lines = self.layout_text(layout_width);
        let max_visible_lines = self.max_visible_lines();

        let cursor_line_index = layout_lines
            .iter()
            .position(|line| line.has_cursor)
            .unwrap_or(0);

        if cursor_line_index < self.scroll_offset {
            self.scroll_offset = cursor_line_index;
        } else if cursor_line_index >= self.scroll_offset + max_visible_lines {
            self.scroll_offset = cursor_line_index + 1 - max_visible_lines;
        }

        let max_scroll_offset = layout_lines.len().saturating_sub(max_visible_lines);
        self.scroll_offset = self.scroll_offset.min(max_scroll_offset);

        let visible_end = (self.scroll_offset + max_visible_lines).min(layout_lines.len());
        let visible_lines = &layout_lines[self.scroll_offset..visible_end];
        self.rendered_visible_line_count = visible_lines.len();

        let mut result: Vec<String> = Vec::new();
        let left_padding = " ".repeat(padding_x);
        let right_padding = left_padding.clone();

        let terminal_rows = self.tui.rows();
        let border_rows = usize::from(terminal_rows >= 3);
        if border_rows != 0 {
            result.push(self.render_top_border(width, self.scroll_offset));
        }

        let emit_cursor_marker = self.focused;

        for layout_line in visible_lines {
            let mut display_text = layout_line.text.clone();
            let mut line_visible_width = visible_width(&layout_line.text);
            let mut cursor_in_padding = false;

            if layout_line.has_cursor
                && let Some(cursor_pos) = layout_line.cursor_pos
            {
                let before = utf16_prefix(&display_text, cursor_pos);
                let after = utf16_suffix(&display_text, cursor_pos);

                let marker = if emit_cursor_marker {
                    CURSOR_MARKER
                } else {
                    ""
                };

                if !after.is_empty() {
                    // 光标落在某个字素上：用高亮版本替换它（不新增字符，宽度不变）。
                    let after_graphemes = self.segment_graphemes(&after);
                    let first_grapheme = after_graphemes
                        .first()
                        .map(|segment| segment.segment.clone())
                        .unwrap_or_default();
                    let rest_after = utf16_suffix(&after, utf16_len(&first_grapheme));
                    let cursor = render_fake_cursor(&first_grapheme);
                    display_text = format!("{before}{marker}{cursor}{rest_after}");
                } else {
                    // 光标在行尾：追加一个高亮空格。
                    let cursor = render_fake_cursor(" ");
                    display_text = format!("{before}{marker}{cursor}");
                    line_visible_width += 1;
                    if line_visible_width > content_width && padding_x > 0 {
                        cursor_in_padding = true;
                    }
                }
            }

            let padding = " ".repeat(content_width.saturating_sub(line_visible_width));
            let line_right_padding = if cursor_in_padding {
                utf16_suffix(&right_padding, 1)
            } else {
                right_padding.clone()
            };

            result.push(format!(
                "{left_padding}{display_text}{padding}{line_right_padding}"
            ));
        }

        if border_rows != 0 {
            let lines_below = layout_lines.len() - (self.scroll_offset + visible_lines.len());
            result.push(self.render_bottom_border(width, lines_below));
        }

        self.append_autocomplete_rows(&mut result, terminal_rows, content_width, &left_padding);
        self.drain_autocomplete_selection();

        result
    }

    fn append_autocomplete_rows(
        &mut self,
        result: &mut Vec<String>,
        rows: usize,
        width: usize,
        padding: &str,
    ) {
        self.rendered_autocomplete_height = 0;
        let row_limit = if rows < 18 {
            rows.saturating_sub(result.len() + 2)
        } else {
            self.autocomplete_max_visible
        };
        if self.autocomplete_state.is_some()
            && row_limit > 0
            && let Some(list) = &mut self.autocomplete_list
        {
            list.set_max_visible(row_limit.min(self.autocomplete_max_visible));
            let lines = list.render(width);
            self.rendered_autocomplete_height = lines.len();
            result.extend(lines.into_iter().map(|line| {
                let filler = " ".repeat(width.saturating_sub(visible_width(&line)));
                format!("{padding}{line}{filler}{padding}")
            }));
        }
    }

    /// Route editor clicks and convert terminal columns to the editor's text coordinates.
    pub fn handle_mouse_event(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        // 列表区优先：先把坐标换算成 SelectList 的局部坐标（x 去掉 padding，y 去掉
        // 边框与文本区）。
        let border_rows = usize::from(self.tui.rows() >= 3);
        let autocomplete_start_row = self.rendered_visible_line_count + border_rows * 2;
        if self.autocomplete_state.is_some()
            && self.rendered_autocomplete_height > 0
            && let Some(list) = &mut self.autocomplete_list
            && event.y >= autocomplete_start_row as isize
            && event.y < (autocomplete_start_row + self.rendered_autocomplete_height) as isize
        {
            let max_padding = event.width.saturating_sub(1) / 2;
            let padding_x = self.padding_x.min(max_padding);
            let content_width = event.width.saturating_sub(padding_x * 2).max(1);
            let mut list_event = event.clone();
            list_event.x = event.x - padding_x as isize;
            list_event.y = event.y - autocomplete_start_row as isize;
            list_event.width = content_width;
            list_event.height = self.rendered_autocomplete_height;
            let result = list.handle_mouse(&list_event);
            self.drain_autocomplete_selection();
            return result.map(|mut result| {
                result.focus = Some(true);
                result
            });
        }

        if event.event_type != TuiMouseEventType::Click || event.button != TuiMouseButton::Left {
            return None;
        }
        let text_row = event.y - border_rows as isize;
        if text_row < 0 || text_row >= self.rendered_visible_line_count as isize {
            // 边框/列表区之外的点击：吞掉并请求焦点，但不移动光标。
            return Some(TuiMouseEventResult {
                handled: Some(true),
                focus: Some(true),
                ..Default::default()
            });
        }

        let visual_lines = self.build_visual_line_map(self.last_width);
        let visual_line_index = self.scroll_offset as isize + text_row;
        if visual_line_index < 0 {
            return Some(TuiMouseEventResult {
                handled: Some(true),
                focus: Some(true),
                ..Default::default()
            });
        }
        let Some(visual_line) = visual_lines.get(visual_line_index as usize).copied() else {
            return Some(TuiMouseEventResult {
                handled: Some(true),
                focus: Some(true),
                ..Default::default()
            });
        };
        let logical_line = self
            .state
            .lines
            .get(visual_line.logical_line)
            .cloned()
            .unwrap_or_default();
        let chunk_end = visual_line.start_col + visual_line.length;
        let chunk = utf16_slice(&logical_line, visual_line.start_col, chunk_end);
        let max_padding = event.width.saturating_sub(1) / 2;
        let padding_x = self.padding_x.min(max_padding);
        let target_column = (event.x - padding_x as isize).max(0) as usize;
        let mut visible_column = 0usize;
        let mut target_index = utf16_len(&chunk);
        let mut last_grapheme_index = 0usize;
        for grapheme in self.segment_graphemes(&chunk) {
            let next_column = visible_column + visible_width(&grapheme.segment);
            last_grapheme_index = grapheme.index;
            if target_column < next_column {
                target_index = grapheme.index;
                break;
            }
            visible_column = next_column;
        }
        let is_last_segment = visual_line_index as usize + 1 == visual_lines.len()
            || visual_lines
                .get(visual_line_index as usize + 1)
                .is_none_or(|next| next.logical_line != visual_line.logical_line);
        // 在非最后视觉段上，点在行尾（target_index == len）要退到最后一个字素的起点，
        // 否则光标会跑到下一视觉行的行首。
        if !is_last_segment && target_index == utf16_len(&chunk) && !chunk.is_empty() {
            target_index = last_grapheme_index;
        }

        self.state.cursor_line = visual_line.logical_line;
        self.set_cursor_col(visual_line.start_col + target_index);
        self.last_action = None;
        self.exit_history_browsing();
        if self.autocomplete_state.is_some() {
            self.update_autocomplete();
        }
        Some(TuiMouseEventResult {
            handled: Some(true),
            focus: Some(true),
            ..Default::default()
        })
    }
}
