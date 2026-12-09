//! 实现整段文本设置、插入、换行和逐字素删除。
//! 在文本变更时协调光标、撤销快照和回调。

use crate::text::{cjk_break_matches, is_whitespace_char};

use super::navigation::char_equals;
use super::utf16::{utf16_len, utf16_prefix, utf16_suffix};
use super::{Editor, LastAction};

/// `setTextInternal` 的光标放置方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CursorPlacement {
    Start,
    End,
}

/// `normalizeText(text)`：CRLF/CR → LF，tab → 4 空格。
///
/// 必须先替换 `\r\n` 再替换孤立的 `\r`，否则 `\r\n` 会变成两个换行。
pub(super) fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
}

/// `/[a-zA-Z0-9.\-_]/.test(text)`（未锚定：任一字符命中）。
fn contains_word_character(text: &str) -> bool {
    text.chars()
        .any(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
}

impl Editor {
    /// `setTextInternal(text, cursorPlacement)`：不重置历史状态。
    ///
    /// 按 `\n` 拆行（空文本仍会得到一行空串，维持 `lines` 非空不变量），光标按
    /// `Start`/`End` 放置，滚动归零，最后触发 `onChange`。调用方负责按场景先取消补全/
    /// 退出历史/push 快照：`set_text` 自身完成取消、退出并在文本变化时压栈；
    /// `navigate_history` 不取消补全、也不退出历史，只在首次从 `-1` 进入时压快照，
    /// 补全则由它的调用方按场景处理。
    pub(super) fn set_text_internal(&mut self, text: &str, placement: CursorPlacement) {
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        self.state.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        self.state.cursor_line = match placement {
            CursorPlacement::Start => 0,
            CursorPlacement::End => self.state.lines.len() - 1,
        };
        let col = match placement {
            CursorPlacement::Start => 0,
            CursorPlacement::End => self
                .state
                .lines
                .get(self.state.cursor_line)
                .map_or(0, |line| utf16_len(line)),
        };
        self.set_cursor_col(col);
        self.scroll_offset = 0;
        self.emit_change();
    }

    // ------------------------------------------------------------------
    // 文本设置 / 变更回调
    // ------------------------------------------------------------------

    pub(super) fn emit_change(&mut self) {
        if self.on_change.is_some() {
            let text = self.get_text();
            if let Some(callback) = &mut self.on_change {
                callback(&text);
            }
        }
    }

    /// `setText(text)`。
    ///
    /// 取消补全、退出历史浏览；按 `normalize_text` 归一化换行与 tab；清空 paste registry
    /// 与计数器（旧 marker 中的内容不再能展开）；光标移到末尾。只有归一化后的文本与当前
    /// 文本不同才 push 撤销快照，但 `onChange` 总会触发。
    pub fn set_text(&mut self, text: &str) {
        self.cancel_autocomplete();
        self.last_action = None;
        self.exit_history_browsing();
        let normalized = normalize_text(text);
        if self.get_text() != normalized {
            self.push_undo_snapshot();
        }
        self.pastes.clear();
        self.paste_counter = 0;
        self.images.clear();
        self.image_counter = 0;
        self.set_text_internal(&normalized, CursorPlacement::End);
    }

    /// `insertTextAtCursor(text)`：整体原子撤销。
    ///
    /// 先取消补全并 push 一次快照，再把文本（换行/tab 归一化后）插入光标处、光标落在插入
    /// 内容之后；`onChange` 触发。与逐字符输入不同，这里**不会**触发自动补全。
    pub fn insert_text_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.cancel_autocomplete();
        self.push_undo_snapshot();
        self.last_action = None;
        self.exit_history_browsing();
        self.insert_text_at_cursor_internal(text);
    }

    /// `insertTextAtCursorInternal(text)`：调用方负责撤销快照；不触发自动补全。
    ///
    /// 文本先按 `normalize_text` 归一化。单行时直接拼在光标前后；多行时把第一行拼到光标
    /// 前、最后一行拼到光标后、中间行整行插入，光标落在最后一行内容之后。空文本是 no-op。
    pub(super) fn insert_text_at_cursor_internal(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        let normalized = normalize_text(text);
        let inserted_lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        let before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
        let after_cursor = utf16_suffix(&current_line, self.state.cursor_col);

        if inserted_lines.len() == 1 {
            self.state.lines[self.state.cursor_line] =
                format!("{before_cursor}{normalized}{after_cursor}");
            let col = self.state.cursor_col + utf16_len(&normalized);
            self.set_cursor_col(col);
        } else {
            let first = inserted_lines.first().cloned().unwrap_or_default();
            let last = inserted_lines.last().cloned().unwrap_or_default();
            let mut next_lines: Vec<String> =
                Vec::with_capacity(self.state.lines.len() + inserted_lines.len().saturating_sub(1));
            next_lines.extend(self.state.lines[..self.state.cursor_line].iter().cloned());
            next_lines.push(format!("{before_cursor}{first}"));
            next_lines.extend(inserted_lines[1..inserted_lines.len() - 1].iter().cloned());
            next_lines.push(format!("{last}{after_cursor}"));
            next_lines.extend(
                self.state.lines[self.state.cursor_line + 1..]
                    .iter()
                    .cloned(),
            );
            self.state.lines = next_lines;
            self.state.cursor_line += inserted_lines.len() - 1;
            let col = utf16_len(&last);
            self.set_cursor_col(col);
        }

        self.emit_change();
    }

    // ------------------------------------------------------------------
    // 基本编辑操作
    // ------------------------------------------------------------------

    /// `insertCharacter(char, skipUndoCoalescing?)`。
    ///
    /// 撤销合并：连续的词字符共用一个快照（`LastAction::TypeWord`），遇到空白或其它动作
    /// 之后才重新 push；`skip_undo_coalescing == true` 时**完全跳过**撤销合并逻辑——既不
    /// push 快照，也不更新 `last_action`。当前三个调用方都传 false，因此该分支实际未使用，
    /// 参数为对齐 TS 保留。
    ///
    /// 插入后会尝试触发或刷新补全：菜单未显示时按“斜杠开头 / 触发字符 / 词字符或 CJK”
    /// 三条路径判定；菜单已显示时用 `update_autocomplete` 按新文本重新请求。
    pub(super) fn insert_character(&mut self, character: &str, skip_undo_coalescing: bool) {
        self.exit_history_browsing();

        if !skip_undo_coalescing {
            if is_whitespace_char(character) || self.last_action != Some(LastAction::TypeWord) {
                self.push_undo_snapshot();
            }
            self.last_action = Some(LastAction::TypeWord);
        }

        let line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        let before = utf16_prefix(&line, self.state.cursor_col);
        let after = utf16_suffix(&line, self.state.cursor_col);

        self.state.lines[self.state.cursor_line] = format!("{before}{character}{after}");
        let col = self.state.cursor_col + utf16_len(character);
        self.set_cursor_col(col);

        self.emit_change();

        if self.autocomplete_state.is_none() {
            if character == "/" && self.is_at_start_of_message() {
                self.try_trigger_autocomplete(false);
            } else if self
                .autocomplete_trigger_characters
                .iter()
                .any(|candidate| char_equals(*candidate, character))
            {
                let current_line = self
                    .state
                    .lines
                    .get(self.state.cursor_line)
                    .cloned()
                    .unwrap_or_default();
                let text_before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
                if self.matches_trigger_pattern(&text_before_cursor) {
                    self.try_trigger_autocomplete(false);
                }
            } else if contains_word_character(character) || cjk_break_matches(character) {
                let current_line = self
                    .state
                    .lines
                    .get(self.state.cursor_line)
                    .cloned()
                    .unwrap_or_default();
                let text_before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
                if self.is_in_slash_command_context(&text_before_cursor)
                    || self.matches_trigger_pattern(&text_before_cursor)
                {
                    self.try_trigger_autocomplete(false);
                }
            }
        } else {
            self.update_autocomplete();
        }
    }

    /// `addNewLine()`。
    ///
    /// 取消补全、退出历史浏览、push 快照，然后在光标处把当前行拆成两行，光标落到新行行首，
    /// `onChange` 触发。
    pub(super) fn add_new_line(&mut self) {
        self.cancel_autocomplete();
        self.exit_history_browsing();
        self.last_action = None;

        self.push_undo_snapshot();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        let before = utf16_prefix(&current_line, self.state.cursor_col);
        let after = utf16_suffix(&current_line, self.state.cursor_col);

        self.state.lines[self.state.cursor_line] = before;
        self.state.lines.insert(self.state.cursor_line + 1, after);

        self.state.cursor_line += 1;
        self.set_cursor_col(0);

        self.emit_change();
    }

    /// `handleBackspace()`。
    ///
    /// 删除前一个字素、折叠粘贴标记，或在行首时与上一行合并。
    /// 每次实际修改都有撤销快照，删除标记时同时更新粘贴登记表。
    pub(super) fn handle_backspace(&mut self) {
        self.exit_history_browsing();
        self.last_action = None;

        if self.state.cursor_col > 0 {
            self.push_undo_snapshot();

            let line = &self.state.lines[self.state.cursor_line];
            let before_cursor = utf16_prefix(line, self.state.cursor_col);
            let after_cursor = utf16_suffix(line, self.state.cursor_col);
            let graphemes = self.segment_graphemes(&before_cursor);
            let deleted = graphemes
                .last()
                .map_or("", |segment| segment.segment.as_str());
            let col = self.state.cursor_col.saturating_sub(utf16_len(deleted));
            let before = utf16_prefix(&before_cursor, col);
            self.state.lines[self.state.cursor_line] = format!("{before}{after_cursor}");
            self.set_cursor_col(col);
            self.remove_deleted_pastes(deleted);
        } else if self.state.cursor_line > 0 {
            self.push_undo_snapshot();

            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let previous_line = self
                .state
                .lines
                .get(self.state.cursor_line - 1)
                .cloned()
                .unwrap_or_default();

            self.state.lines[self.state.cursor_line - 1] = format!("{previous_line}{current_line}");
            self.state.lines.remove(self.state.cursor_line);

            self.state.cursor_line -= 1;
            let col = utf16_len(&previous_line);
            self.set_cursor_col(col);
        }

        self.emit_change();

        if self.autocomplete_state.is_some() {
            self.update_autocomplete();
        } else {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let text_before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
            if self.is_in_slash_command_context(&text_before_cursor)
                || self.matches_trigger_pattern(&text_before_cursor)
            {
                self.try_trigger_autocomplete(false);
            }
        }
    }

    /// `handleForwardDelete()`。
    ///
    /// 与 Backspace 对称：行内删除光标后的**一个字素**，光标在行尾则与下一行合并；两种都
    /// 先 push 快照。
    ///
    pub(super) fn handle_forward_delete(&mut self) {
        self.exit_history_browsing();
        self.last_action = None;

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col < utf16_len(&current_line) {
            self.push_undo_snapshot();

            let after_cursor = utf16_suffix(&current_line, self.state.cursor_col);
            let graphemes = self.segment_graphemes(&after_cursor);
            let deleted = graphemes
                .first()
                .map_or("", |segment| segment.segment.as_str());

            let before = utf16_prefix(&current_line, self.state.cursor_col);
            let after = utf16_suffix(&current_line, self.state.cursor_col + utf16_len(deleted));
            self.state.lines[self.state.cursor_line] = format!("{before}{after}");
            self.remove_deleted_pastes(deleted);
        } else if self.state.cursor_line < self.state.lines.len() - 1 {
            self.push_undo_snapshot();

            let next_line = self
                .state
                .lines
                .get(self.state.cursor_line + 1)
                .cloned()
                .unwrap_or_default();
            self.state.lines[self.state.cursor_line] = format!("{current_line}{next_line}");
            self.state.lines.remove(self.state.cursor_line + 1);
        }

        self.emit_change();

        if self.autocomplete_state.is_some() {
            self.update_autocomplete();
        } else {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let text_before_cursor = utf16_prefix(&current_line, self.state.cursor_col);
            if self.is_in_slash_command_context(&text_before_cursor)
                || self.matches_trigger_pattern(&text_before_cursor)
            {
                self.try_trigger_autocomplete(false);
            }
        }
    }
}
