//! 保存并恢复文本、光标及附件的撤销快照。
//! 实现删除环内容的粘回与轮换。

use super::utf16::{utf16_len, utf16_prefix, utf16_suffix};
use super::{Editor, EditorSnapshot, LastAction};

impl Editor {
    // ------------------------------------------------------------------
    // kill ring / 撤销
    // ------------------------------------------------------------------

    /// `yank()`。
    ///
    /// 把 kill ring 最新一条插入光标处；push 撤销快照，并把 `last_action` 置为 `Yank`，
    /// 供随后的 `yank_pop` 判断。环为空时 no-op。
    pub(super) fn yank(&mut self) {
        if self.kill_ring.is_empty() {
            return;
        }

        self.push_undo_snapshot();

        let text = self.kill_ring.peek().unwrap_or("").to_string();
        self.insert_yanked_text(&text);

        self.last_action = Some(LastAction::Yank);
    }

    /// `yankPop()`。
    ///
    /// 仅在上一个动作是 `LastAction::Yank` 且环内至少两条时生效：删除上次插入的文本、
    /// 旋转 kill ring、再插入新的环顶。连续 Alt+Y 会继续旋转，直到其它动作打断
    /// （`last_action` 被清空）。
    pub(super) fn yank_pop(&mut self) {
        if self.last_action != Some(LastAction::Yank) || self.kill_ring.len() <= 1 {
            return;
        }

        self.push_undo_snapshot();

        self.delete_yanked_text();

        self.kill_ring.rotate();

        let text = self.kill_ring.peek().unwrap_or("").to_string();
        self.insert_yanked_text(&text);

        self.last_action = Some(LastAction::Yank);
    }

    /// `insertYankedText(text)`。
    ///
    /// 单行文本插在光标处；多行文本把第一行拼到光标前、最后一行拼到光标后，中间行整行
    /// 插入，光标落在最后一行的插入内容之后。会 `emit_change`，但不 push 快照（调用方
    /// `yank`/`yank_pop` 已经 push）。
    fn insert_yanked_text(&mut self, text: &str) {
        self.exit_history_browsing();
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();

        if lines.len() == 1 {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let before = utf16_prefix(&current_line, self.state.cursor_col);
            let after = utf16_suffix(&current_line, self.state.cursor_col);
            self.state.lines[self.state.cursor_line] = format!("{before}{text}{after}");
            let col = self.state.cursor_col + utf16_len(text);
            self.set_cursor_col(col);
        } else {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let before = utf16_prefix(&current_line, self.state.cursor_col);
            let after = utf16_suffix(&current_line, self.state.cursor_col);

            let first = lines.first().cloned().unwrap_or_default();
            self.state.lines[self.state.cursor_line] = format!("{before}{first}");

            for i in 1..lines.len().saturating_sub(1) {
                let line = lines.get(i).cloned().unwrap_or_default();
                self.state.lines.insert(self.state.cursor_line + i, line);
            }

            let last_line_index = self.state.cursor_line + lines.len() - 1;
            let last = lines.last().cloned().unwrap_or_default();
            self.state
                .lines
                .insert(last_line_index, format!("{last}{after}"));

            self.state.cursor_line = last_line_index;
            let col = utf16_len(&last);
            self.set_cursor_col(col);
        }

        self.emit_change();
    }

    /// `deleteYankedText()`。
    ///
    /// 删除“上一次插入的文本”，依赖调用约定：只在 `yank_pop` 里、光标仍停在插入内容末尾
    /// 时调用。单行时从光标回退 `utf16_len(text)`；多行时定位到起始行、按行数做 splice。
    fn delete_yanked_text(&mut self) {
        let Some(yanked_text) = self.kill_ring.peek().map(str::to_string) else {
            return;
        };

        let yank_lines: Vec<String> = yanked_text.split('\n').map(str::to_string).collect();

        if yank_lines.len() == 1 {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let delete_len = utf16_len(&yanked_text);
            let before = utf16_prefix(
                &current_line,
                self.state.cursor_col.saturating_sub(delete_len),
            );
            let after = utf16_suffix(&current_line, self.state.cursor_col);
            self.state.lines[self.state.cursor_line] = format!("{before}{after}");
            let col = self.state.cursor_col.saturating_sub(delete_len);
            self.set_cursor_col(col);
        } else {
            let start_line = self.state.cursor_line.saturating_sub(yank_lines.len() - 1);
            let start_line_text = self
                .state
                .lines
                .get(start_line)
                .cloned()
                .unwrap_or_default();
            let first_len = yank_lines.first().map_or(0, |line| utf16_len(line));
            let start_col = utf16_len(&start_line_text).saturating_sub(first_len);

            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let after_cursor = utf16_suffix(&current_line, self.state.cursor_col);
            let before_yank = utf16_prefix(&start_line_text, start_col);

            self.state.lines.splice(
                start_line..start_line + yank_lines.len(),
                std::iter::once(format!("{before_yank}{after_cursor}")),
            );

            self.state.cursor_line = start_line;
            self.state.cursor_col = start_col;
        }

        self.emit_change();
    }

    /// `pushUndoSnapshot()`。
    ///
    /// 快照包含文本/光标、paste registry 与 `paste_counter`——三者必须一起恢复，否则
    /// 撤销后 marker 会指向错误的内容。何时压栈由各操作决定（例如连续打字会复用同一个
    /// 快照）；`UndoStack` 只存克隆，不做去重/合并。
    pub(super) fn push_undo_snapshot(&mut self) {
        let snapshot = EditorSnapshot {
            state: self.state.clone(),
            pastes: self.pastes.clone(),
            paste_counter: self.paste_counter,
            images: self.images.clone(),
            image_counter: self.image_counter,
        };
        self.undo_stack.push(&snapshot);
    }

    /// `undo()`。
    ///
    /// 先退出历史浏览；栈空时 no-op。恢复文本、光标、paste registry 与计数器，清空
    /// `last_action` 与粘性列，然后 `emit_change`。不触发自动补全。
    pub(super) fn undo(&mut self) {
        self.exit_history_browsing();
        let Some(snapshot) = self.undo_stack.pop() else {
            return;
        };
        self.state = snapshot.state;
        self.pastes = snapshot.pastes;
        self.paste_counter = snapshot.paste_counter;
        self.images = snapshot.images;
        self.image_counter = snapshot.image_counter;
        self.last_action = None;
        self.preferred_visual_col = None;
        self.emit_change();
    }
}
