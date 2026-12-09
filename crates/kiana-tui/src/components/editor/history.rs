//! 管理提示词历史、浏览位置和进入历史前的草稿。
//! 根据视觉行判断方向键是否可以进入历史浏览。

use crate::text::trim_js;

use super::Editor;
use super::editing::CursorPlacement;

impl Editor {
    // ------------------------------------------------------------------
    // 历史
    // ------------------------------------------------------------------

    /// `addToHistory(text)`。
    ///
    /// 按 JS 的空白集合 trim；空串忽略；与**最近一条**相同则忽略（更早的重复仍可加入，
    /// 见 `tests/editor.rs` 的 history 用例）。历史从头插入，最多保留 100 条，超出时丢
    /// 最旧的一条。最近一条在 `history[0]`，所以上下浏览的索引 0 是最近输入。
    pub fn add_to_history(&mut self, text: &str) {
        let trimmed = trim_js(text);
        if trimmed.is_empty() {
            return;
        }
        if self.history.first().is_some_and(|first| first == trimmed) {
            return;
        }
        self.history.insert(0, trimmed.to_string());
        if self.history.len() > 100 {
            self.history.pop();
        }
    }

    /// `isEditorEmpty()`。
    pub(super) fn is_editor_empty(&self) -> bool {
        self.state.lines.len() == 1 && self.state.lines[0].is_empty()
    }

    pub(super) fn is_on_first_visual_line(&self) -> bool {
        let visual_lines = self.build_visual_line_map(self.last_width);
        self.find_current_visual_line(&visual_lines) == 0
    }

    pub(super) fn is_on_last_visual_line(&self) -> bool {
        let visual_lines = self.build_visual_line_map(self.last_width);
        self.find_current_visual_line(&visual_lines) + 1 == visual_lines.len()
    }

    /// `navigateHistory(direction)`：Up(-1) 使索引增，Down(1) 使索引减。
    ///
    /// `history_index = -1` 表示“未浏览”，0 是最近一条，越往上索引越大。第一次从 -1 进入
    /// 历史时把当前编辑内容存进 `history_draft` 并 push 快照；回到 -1 时恢复草稿（没有草稿
    /// 则清空文本）。越过两端（`< -1` 或 `>= len`）是 no-op。Up 时光标放行首、Down 时放
    /// 行尾。
    pub(super) fn navigate_history(&mut self, direction: isize) {
        self.last_action = None;
        if self.history.is_empty() {
            return;
        }

        let new_index = self.history_index - direction;
        if new_index < -1 || new_index >= self.history.len() as isize {
            return;
        }

        if self.history_index == -1 && new_index >= 0 {
            self.push_undo_snapshot();
            self.history_draft = Some(self.state.clone());
        }

        self.history_index = new_index;

        if self.history_index == -1 {
            let draft = self.history_draft.take();
            if let Some(draft) = draft {
                self.state = draft;
                self.preferred_visual_col = None;
                self.snapped_from_cursor_col = None;
                self.scroll_offset = 0;
                self.emit_change();
            } else {
                self.set_text_internal("", CursorPlacement::End);
            }
        } else {
            let text = self
                .history
                .get(self.history_index as usize)
                .cloned()
                .unwrap_or_default();
            let placement = if direction == -1 {
                CursorPlacement::Start
            } else {
                CursorPlacement::End
            };
            self.set_text_internal(&text, placement);
        }
    }

    /// `exitHistoryBrowsing()`。
    ///
    /// 只把 `history_index` 置 -1、丢弃草稿；不修改当前文本（与“按 Esc 退出历史但保留
    /// 当前条目”一致）。
    pub(super) fn exit_history_browsing(&mut self) {
        self.history_index = -1;
        self.history_draft = None;
    }
}
