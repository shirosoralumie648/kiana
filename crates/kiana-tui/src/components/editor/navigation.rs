//! 维护视觉行映射并处理光标定位、翻页和字符跳转。
//! 纵向移动时保持目标视觉列，并处理跨行的字素边界。

use crate::text::{get_grapheme_segmenter, visible_width};

use super::segments::is_paste_marker;
use super::utf16::{
    utf16_index_of, utf16_last_index_of, utf16_len, utf16_prefix, utf16_slice, utf16_suffix,
};
use super::{Editor, JumpDirection, VisualLine, word_wrap_line};

fn cursor_at_display_column(text: &str, column: usize) -> (usize, usize) {
    let mut start = 0;
    for grapheme in get_grapheme_segmenter().segment(text) {
        let end = start + visible_width(grapheme.segment);
        if column < end {
            return (grapheme.index, column - start);
        }
        start = end;
    }
    (utf16_len(text), 0)
}

fn visual_line_wraps(visual_lines: &[VisualLine], index: usize) -> bool {
    visual_lines
        .get(index + 1)
        .is_some_and(|next| next.logical_line == visual_lines[index].logical_line)
}

/// `char === character`（TS 的整串比较）。
///
/// 把 `candidate` 编码成 UTF-8 后与整个 `character` 比较，所以多字符字符串（如 `"ab"`）
/// 永远不相等；只有单个字符的 UTF-8 表示与它逐字节相同才返回 true。
pub(super) fn char_equals(candidate: char, character: &str) -> bool {
    let mut buffer = [0u8; 4];
    candidate.encode_utf8(&mut buffer) == character
}

impl Editor {
    // ------------------------------------------------------------------
    // 视觉行 / 光标移动
    // ------------------------------------------------------------------

    /// `buildVisualLineMap(width)`：把每个逻辑行映射为一条或多条视觉行。
    ///
    /// 空行产出一条 `length: 0` 的视觉行（光标可以停在这里）；可见宽度不超过 `width` 的
    /// 行产出一条；超宽行用 [`word_wrap_line`] 切分。`start_col`/`length` 是逻辑行内的
    /// UTF-16 区间，`length` 为 0 只出现在空行。
    ///
    /// `width` 必须与渲染时的布局宽度一致（即 `last_width`），否则鼠标命中与上下移动会
    /// 与实际显示错位。
    pub(super) fn build_visual_line_map(&self, width: usize) -> Vec<VisualLine> {
        let mut visual_lines: Vec<VisualLine> = Vec::new();

        for (i, line) in self.state.lines.iter().enumerate() {
            let line = line.as_str();
            let line_vis_width = visible_width(line);
            if line.is_empty() {
                visual_lines.push(VisualLine {
                    logical_line: i,
                    start_col: 0,
                    length: 0,
                });
            } else if line_vis_width <= width {
                visual_lines.push(VisualLine {
                    logical_line: i,
                    start_col: 0,
                    length: utf16_len(line),
                });
            } else {
                let segments = self.segment_graphemes(line);
                let chunks = word_wrap_line(line, width, Some(&segments));
                for chunk in chunks {
                    visual_lines.push(VisualLine {
                        logical_line: i,
                        start_col: chunk.start_index,
                        length: chunk.end_index - chunk.start_index,
                    });
                }
            }
        }

        visual_lines
    }

    /// `findVisualLineAt(visualLines, line, col)`。
    ///
    /// 返回包含 `(line, col)` 的视觉段下标。`col` 等于段尾（`start + length`）时只匹配该
    /// 逻辑行的**最后一个**视觉段（行尾光标属于最后一段）；没有段匹配时回退到最后一个
    /// 视觉段的下标（防御性行为，正常状态不会发生）。
    fn find_visual_line_at(&self, visual_lines: &[VisualLine], line: usize, col: usize) -> usize {
        for (i, visual_line) in visual_lines.iter().enumerate() {
            if visual_line.logical_line != line {
                continue;
            }
            let offset = col as isize - visual_line.start_col as isize;
            let is_last_segment_of_line = i + 1 == visual_lines.len()
                || visual_lines[i + 1].logical_line != visual_line.logical_line;
            if offset >= 0
                && ((offset as usize) < visual_line.length
                    || (is_last_segment_of_line && offset as usize == visual_line.length))
            {
                return i;
            }
        }
        visual_lines.len().saturating_sub(1)
    }

    /// `findCurrentVisualLine(visualLines)`。
    pub(super) fn find_current_visual_line(&self, visual_lines: &[VisualLine]) -> usize {
        self.find_visual_line_at(visual_lines, self.state.cursor_line, self.state.cursor_col)
    }

    /// `moveCursor(deltaLine, deltaCol)`。
    ///
    /// `delta_line` 按**视觉行**移动（先重建 `last_width` 下的视觉行映射），`delta_col`
    /// 按字素左右移动并可跨逻辑行。`delta_col > 0` 且已在末行末列时只记录
    /// `preferred_visual_col`，不改变光标；两端越界都是 no-op。移动后若补全菜单可见，会
    /// 按新位置重新请求。
    pub(super) fn move_cursor(&mut self, delta_line: isize, delta_col: isize) {
        self.last_action = None;
        let visual_lines = self.build_visual_line_map(self.last_width);
        let current_visual_line = self.find_current_visual_line(&visual_lines);

        if delta_line != 0 {
            let target_visual_line = current_visual_line as isize + delta_line;

            if target_visual_line >= 0 && (target_visual_line as usize) < visual_lines.len() {
                self.move_to_visual_line(
                    &visual_lines,
                    current_visual_line,
                    target_visual_line as usize,
                );
            }
        }

        if delta_col != 0 {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let current_line_len = utf16_len(&current_line);

            if delta_col > 0 {
                // 右移一个 grapheme。
                if self.state.cursor_col < current_line_len {
                    let after_cursor = utf16_suffix(&current_line, self.state.cursor_col);
                    let graphemes = self.segment_graphemes(&after_cursor);
                    let first_len = graphemes
                        .first()
                        .map_or(1, |segment| utf16_len(&segment.segment));
                    let col = self.state.cursor_col + first_len;
                    self.set_cursor_col(col);
                } else if self.state.cursor_line < self.state.lines.len() - 1 {
                    self.state.cursor_line += 1;
                    self.set_cursor_col(0);
                } else {
                    // 末行末位：记住列，供上下移动使用。
                    if let Some(&current_vl) = visual_lines.get(current_visual_line) {
                        self.preferred_visual_col =
                            Some(self.visual_column_at(current_vl, self.state.cursor_col));
                    }
                }
            } else {
                // 左移一个 grapheme。
                if self.state.cursor_col > 0 {
                    let before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
                    let graphemes = self.segment_graphemes(&before_cursor);
                    let last_len = graphemes
                        .last()
                        .map_or(1, |segment| utf16_len(&segment.segment));
                    let col = self.state.cursor_col - last_len;
                    self.set_cursor_col(col);
                } else if self.state.cursor_line > 0 {
                    self.state.cursor_line -= 1;
                    let prev_line = self
                        .state
                        .lines
                        .get(self.state.cursor_line)
                        .cloned()
                        .unwrap_or_default();
                    let col = utf16_len(&prev_line);
                    self.set_cursor_col(col);
                }
            }
        }

        if self.autocomplete_state.is_some() {
            self.update_autocomplete();
        }
    }

    fn visual_column_at(&self, line: VisualLine, cursor_col: usize) -> usize {
        visible_width(&utf16_slice(
            &self.state.lines[line.logical_line],
            line.start_col,
            cursor_col,
        ))
    }

    /// 按终端显示列对齐，再转回字素边界上的 UTF-16 光标偏移。
    /// 已吸附的位置保留原显示列；向下移动时跳过粘贴标记的续行。
    fn move_to_visual_line(
        &mut self,
        visual_lines: &[VisualLine],
        current_visual_line: usize,
        target_visual_line: usize,
    ) {
        let Some(current_vl) = visual_lines.get(current_visual_line).copied() else {
            return;
        };
        let Some(target_vl) = visual_lines.get(target_visual_line).copied() else {
            return;
        };

        let current_visual_col = if let Some((snapped, cell_offset)) = self.snapped_from_cursor_col
        {
            let index = self.find_visual_line_at(visual_lines, current_vl.logical_line, snapped);
            self.visual_column_at(visual_lines[index], snapped) + cell_offset
        } else {
            self.visual_column_at(current_vl, self.state.cursor_col)
        };

        let target_chunk = utf16_slice(
            &self.state.lines[target_vl.logical_line],
            target_vl.start_col,
            target_vl.start_col + target_vl.length,
        );
        // 软换行段的结束列属于下一段。
        let source_max_visual_col = self
            .visual_column_at(current_vl, current_vl.start_col + current_vl.length)
            .saturating_sub(usize::from(visual_line_wraps(
                visual_lines,
                current_visual_line,
            )));
        let target_max_visual_col = visible_width(&target_chunk).saturating_sub(usize::from(
            visual_line_wraps(visual_lines, target_visual_line),
        ));
        let move_to_visual_col = self.compute_vertical_move_column(
            current_visual_col,
            source_max_visual_col,
            target_max_visual_col,
        );
        let (offset, cell_offset) = cursor_at_display_column(&target_chunk, move_to_visual_col);
        let target_col = target_vl.start_col + offset;
        let logical_line = &self.state.lines[target_vl.logical_line];
        let marker = if !self.pastes.is_empty() && logical_line.contains("[paste #") {
            self.segment_graphemes(logical_line)
                .into_iter()
                .take_while(|segment| segment.index <= target_col)
                .find(|segment| {
                    is_paste_marker(&segment.segment)
                        && target_col < segment.index + utf16_len(&segment.segment)
                })
        } else {
            None
        };

        if let Some(marker) = &marker
            && marker.index < target_vl.start_col
            && target_visual_line > current_visual_line
        {
            let marker_end = marker.index + utf16_len(&marker.segment);
            let mut next = target_visual_line + 1;
            while visual_lines.get(next).is_some_and(|line| {
                line.logical_line == target_vl.logical_line && line.start_col < marker_end
            }) {
                next += 1;
            }
            if next < visual_lines.len() {
                self.move_to_visual_line(visual_lines, current_visual_line, next);
                return;
            }
        }

        self.state.cursor_line = target_vl.logical_line;
        self.state.cursor_col = marker.map_or(target_col, |segment| segment.index);
        self.snapped_from_cursor_col = (self.state.cursor_col != target_col || cell_offset != 0)
            .then_some((target_col, cell_offset));
    }

    /// `computeVerticalMoveColumn(currentVisualCol, sourceMaxVisualCol, targetMaxVisualCol)`。
    ///
    /// 粘性列决策表（行为契约，调整需同步回归测试）：
    ///
    /// | P | S | T | U | 场景 | Set Preferred | Move To |
    /// |---|---|---|---|---|---|---|
    /// | 0 | * | 0 | - | 开始导航，目标够长 | null | current |
    /// | 0 | * | 1 | - | 开始导航，目标更短 | current | target end |
    /// | 1 | 0 | 0 | 0 | 被夹取，目标容得下 preferred | null | preferred |
    /// | 1 | 0 | 0 | 1 | 被夹取，目标更长但仍容不下 preferred | keep | target end |
    /// | 1 | 0 | 1 | - | 被夹取，目标更短 | keep | target end |
    /// | 1 | 1 | 0 | - | 重排后，目标容得下当前列 | null | current |
    /// | 1 | 1 | 1 | - | 重排后，目标比当前列短 | current | target end |
    fn compute_vertical_move_column(
        &mut self,
        current_visual_col: usize,
        source_max_visual_col: usize,
        target_max_visual_col: usize,
    ) -> usize {
        let has_preferred = self.preferred_visual_col.is_some(); // P
        let cursor_in_middle = current_visual_col < source_max_visual_col; // S
        let target_too_short = target_max_visual_col < current_visual_col; // T

        if !has_preferred || cursor_in_middle {
            if target_too_short {
                // Cases 2 and 7
                self.preferred_visual_col = Some(current_visual_col);
                return target_max_visual_col;
            }

            // Cases 1 and 6
            self.preferred_visual_col = None;
            return current_visual_col;
        }

        let preferred = self.preferred_visual_col.expect("checked is_some");
        let target_cant_fit_preferred = target_max_visual_col < preferred; // U
        if target_too_short || target_cant_fit_preferred {
            // Cases 4 and 5
            return target_max_visual_col;
        }

        // Case 3
        self.preferred_visual_col = None;
        preferred
    }

    /// `pageScroll(direction)`。
    ///
    /// 页大小是 `max(5, floor(terminal_rows * 0.3))`，与可见行上限 `max_visible_lines`
    /// 使用同一公式。目标视觉行夹到文档首尾后走
    /// `move_to_visual_line`，因此保留粘性列与原子段吸附语义。`direction` 为 -1/1。
    pub(super) fn page_scroll(&mut self, direction: isize) {
        self.last_action = None;
        let terminal_rows = self.tui.rows();
        let page_size = ((terminal_rows as f64 * 0.3).floor() as isize).max(5);

        let visual_lines = self.build_visual_line_map(self.last_width);
        let current_visual_line = self.find_current_visual_line(&visual_lines);
        let target_visual_line = (current_visual_line as isize + direction * page_size)
            .clamp(0, visual_lines.len().saturating_sub(1) as isize)
            as usize;

        self.move_to_visual_line(&visual_lines, current_visual_line, target_visual_line);
    }

    /// `jumpToChar(char, direction)`。
    ///
    /// 当前行前向从 `cursor_col + 1` 开始找、后向从 `cursor_col - 1` 开始找；找不到就逐行
    /// 向外扩展，直到文档首/尾。**不环绕**：到边界仍未找到时光标不动。匹配是按 UTF-16
    /// 码元子串比较（`utf16_index_of` / `utf16_last_index_of`），大小写敏感。
    pub(super) fn jump_to_char(&mut self, target: &str, direction: JumpDirection) {
        self.last_action = None;
        let is_forward = direction == JumpDirection::Forward;
        let lines = &self.state.lines;

        let cursor_line = self.state.cursor_line;
        let end: isize = if is_forward { lines.len() as isize } else { -1 };
        let step: isize = if is_forward { 1 } else { -1 };

        let mut line_index = cursor_line as isize;
        while line_index != end {
            let line = lines.get(line_index as usize).cloned().unwrap_or_default();
            let is_current_line = line_index as usize == cursor_line;

            let found = if is_forward {
                let search_from = if is_current_line {
                    Some(self.state.cursor_col + 1)
                } else {
                    None
                };
                utf16_index_of(&line, target, search_from.unwrap_or(0))
            } else {
                let search_from = if is_current_line {
                    Some(self.state.cursor_col.saturating_sub(1))
                } else {
                    None
                };
                utf16_last_index_of(&line, target, search_from)
            };

            if let Some(index) = found {
                self.state.cursor_line = line_index as usize;
                self.set_cursor_col(index);
                return;
            }

            line_index += step;
        }
    }

    /// `setCursorCol(col)`：清空粘性列。
    ///
    /// 多数水平移动/编辑造成的光标改变走这里，避免 `preferred_visual_col` 残留导致下一次
    /// 上下移动跳回旧列；垂直移动另由 `move_to_visual_line` 维护 `snapped_from_cursor_col`。
    /// 但并非所有路径都经过它：`delete_yanked_text` 的多行分支直接写 `state.cursor_col`
    /// （TS 的 `deleteYankedText` 对应路径调用 `setCursorCol`，会清粘性列，见
    /// `docs/wiki/reference/spec/tui-components.md`）；`undo` 与历史草稿恢复整体替换 `state`，其中 `undo` 只清
    /// `preferred_visual_col`（与 TS 相同），历史草稿恢复两者都清。
    pub(super) fn set_cursor_col(&mut self, col: usize) {
        self.state.cursor_col = col;
        self.preferred_visual_col = None;
        self.snapped_from_cursor_col = None;
    }

    /// `moveToLineStart()`。
    pub(super) fn move_to_line_start(&mut self) {
        self.last_action = None;
        self.set_cursor_col(0);
    }

    /// `moveToLineEnd()`。
    pub(super) fn move_to_line_end(&mut self) {
        self.last_action = None;
        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        let col = utf16_len(&current_line);
        self.set_cursor_col(col);
    }
}
