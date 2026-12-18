//! 按优先级分派终端按键和括号粘贴序列。
//! 处理续行、提交和提交时的状态清理。

use std::time::Instant;

use crate::keybindings::get_keybindings;
use crate::keys::{decode_printable_key, matches_key};
use crate::text::trim_js;
use crate::tui::Component;

use super::utf16::{utf16_len, utf16_unit_at};
use super::{Editor, EditorState, JumpDirection};

impl Editor {
    // ------------------------------------------------------------------
    // handleInput
    // ------------------------------------------------------------------

    /// `handleInput(data)` 全量分派。
    ///
    /// **不**在这里 pump 补全：TS 的请求总要经过微任务，同一同步批次（一次 stdin 读取里的
    /// 多个按键）只有最后一个请求会调用 provider。宿主应在处理完一批输入后用 `render`/
    /// [`Editor::tick`] 推进。
    ///
    /// 括号粘贴分帧后处理普通输入。分派顺序见 A–R 标记，**多数分支命中后直接返回**，
    /// 例外见 A（`jump_mode` 遇到控制字符时清除
    /// 后继续向下分派）与 E（斜杠命令确认会落到提交分支；无选中项或无 provider 时也会
    /// 穿出 E 分支）。方向键仅在首/末视觉行时**可能**转入历史（另需满足空编辑器/正在
    /// 浏览/光标在行首等条件）。本方法不调用 `requestRender`，宿主
    /// 在批次结束后渲染一次即可（渲染开头会 pump 补全）。
    pub fn handle_input_data(&mut self, data: &str) {
        self.handle_input_at(Instant::now(), data);
    }

    pub(super) fn handle_key(&mut self, data: &str) {
        let kb = get_keybindings();

        // A. 字符跳转模式（等待目标字符）。
        if let Some(direction) = self.jump_mode {
            if kb.matches(data, "tui.editor.jumpForward")
                || kb.matches(data, "tui.editor.jumpBackward")
            {
                self.jump_mode = None;
                return;
            }

            let printable = decode_printable_key(data).or_else(|| {
                if !data.is_empty() && !data.chars().any(char::is_control) {
                    Some(data.to_string())
                } else {
                    None
                }
            });
            if let Some(printable) = printable {
                self.jump_mode = None;
                self.jump_to_char(&printable, direction);
                return;
            }

            self.jump_mode = None;
        }

        // C. Ctrl+C 交给父级（退出/清空）。
        if kb.matches(data, "tui.input.copy") {
            return;
        }

        // D. 撤销。
        if kb.matches(data, "tui.editor.undo") {
            self.undo();
            return;
        }

        if kb.matches(data, "tui.editor.expandPaste") && self.expand_paste_at_cursor() {
            return;
        }

        // E. 自动补全可见时的按键。
        if self.autocomplete_state.is_some() && self.autocomplete_list.is_some() {
            if kb.matches(data, "tui.select.cancel") {
                self.cancel_autocomplete();
                return;
            }

            if kb.matches(data, "tui.select.up") || kb.matches(data, "tui.select.down") {
                if let Some(list) = &mut self.autocomplete_list {
                    list.handle_input(data);
                }
                return;
            }

            if kb.matches(data, "tui.input.tab") {
                let selected = self
                    .autocomplete_list
                    .as_ref()
                    .and_then(|list| list.get_selected_item().cloned());
                // TS 的 provider 在请求在飞期间仍然可用；`provider_available()` 覆盖该窗口，
                // `apply_completion` 会先丢弃在飞请求取回 provider。
                if let Some(selected) = selected
                    && self.provider_available()
                {
                    self.push_undo_snapshot();
                    self.last_action = None;
                    let prefix = self.autocomplete_prefix.clone();
                    if self.apply_completion_select_item(&selected, &prefix) {
                        self.cancel_autocomplete();
                        self.emit_change();
                    }
                }
                return;
            }

            if kb.matches(data, "tui.select.confirm") {
                let selected = self
                    .autocomplete_list
                    .as_ref()
                    .and_then(|list| list.get_selected_item().cloned());
                if let Some(selected) = selected
                    && self.provider_available()
                {
                    self.push_undo_snapshot();
                    self.last_action = None;
                    let prefix = self.autocomplete_prefix.clone();
                    let applied = self.apply_completion_select_item(&selected, &prefix);

                    if prefix.starts_with('/') {
                        self.cancel_autocomplete();
                        // 继续落到提交分支。
                    } else {
                        self.cancel_autocomplete();
                        if applied {
                            self.emit_change();
                        }
                        return;
                    }
                }
            }
        }

        // F. Tab 触发补全。
        if kb.matches(data, "tui.input.tab") && self.autocomplete_state.is_none() {
            self.handle_tab_completion();
            return;
        }

        // G. 删除。
        if kb.matches(data, "tui.editor.deleteToLineEnd") {
            self.delete_to_end_of_line();
            return;
        }
        if kb.matches(data, "tui.editor.deleteToLineStart") {
            self.delete_to_start_of_line();
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordBackward") {
            self.delete_word_backwards();
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordForward") {
            self.delete_word_forward();
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharBackward") || matches_key(data, "shift+backspace")
        {
            self.handle_backspace();
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharForward") || matches_key(data, "shift+delete") {
            self.handle_forward_delete();
            return;
        }

        // H. kill ring。
        if kb.matches(data, "tui.editor.yank") {
            self.yank();
            return;
        }
        if kb.matches(data, "tui.editor.yankPop") {
            self.yank_pop();
            return;
        }

        // I. 专用历史键始终浏览历史，而不是先移动光标。
        if kb.matches(data, "tui.editor.historyPrevious") {
            self.cancel_autocomplete();
            self.navigate_history(-1);
            return;
        }
        if kb.matches(data, "tui.editor.historyNext") {
            self.cancel_autocomplete();
            self.navigate_history(1);
            return;
        }

        // J. 光标移动。
        if kb.matches(data, "tui.editor.cursorLineStart") {
            self.move_to_line_start();
            return;
        }
        if kb.matches(data, "tui.editor.cursorLineEnd") {
            self.move_to_line_end();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordLeft") {
            self.move_word_backwards();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordRight") {
            self.move_word_forwards();
            return;
        }

        // K. 换行。终端对 Shift+Enter 的编码不统一（CSI-u 的 `\x1b[13;2~`、ESC+CR、
        // 以及带修饰的多字节序列），这里统一归为插入换行；单独的 Enter 走下面的提交分支。
        if kb.matches(data, "tui.input.newLine")
            || (utf16_unit_at(data, 0) == Some(10) && utf16_len(data) > 1)
            || data == "\x1b\r"
            || data == "\x1b[13;2~"
            || (utf16_len(data) > 1 && data.contains('\x1b') && data.contains('\r'))
            || (data == "\n")
        {
            if self.should_submit_on_backslash_enter(data, &kb) {
                self.handle_backspace();
                self.submit_value();
                return;
            }
            self.add_new_line();
            return;
        }

        // L. 提交（Enter）。行尾反斜杠是续行：删掉反斜杠并插入换行，不提交（TS 行为）；
        // `disable_submit` 时 Enter 完全被忽略。
        if kb.matches(data, "tui.input.submit") {
            if self.disable_submit {
                return;
            }

            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            if self.state.cursor_col > 0
                && utf16_unit_at(&current_line, self.state.cursor_col - 1) == Some(b'\\' as u16)
            {
                self.handle_backspace();
                self.add_new_line();
                return;
            }

            self.submit_value();
            return;
        }

        // M. 方向键（含历史）。
        if kb.matches(data, "tui.editor.cursorUp") {
            if self.is_on_first_visual_line()
                && (self.is_editor_empty() || self.history_index > -1 || self.state.cursor_col == 0)
            {
                self.navigate_history(-1);
            } else if self.is_on_first_visual_line() {
                self.move_to_line_start();
            } else {
                self.move_cursor(-1, 0);
            }
            return;
        }
        if kb.matches(data, "tui.editor.cursorDown") {
            if self.history_index > -1 && self.is_on_last_visual_line() {
                self.navigate_history(1);
            } else if self.is_on_last_visual_line() {
                self.move_to_line_end();
            } else {
                self.move_cursor(1, 0);
            }
            return;
        }
        if kb.matches(data, "tui.editor.cursorRight") {
            self.move_cursor(0, 1);
            return;
        }
        if kb.matches(data, "tui.editor.cursorLeft") {
            self.move_cursor(0, -1);
            return;
        }

        // N. 翻页。
        if kb.matches(data, "tui.editor.pageUp") {
            self.page_scroll(-1);
            return;
        }
        if kb.matches(data, "tui.editor.pageDown") {
            self.page_scroll(1);
            return;
        }

        // O. 字符跳转触发。
        if kb.matches(data, "tui.editor.jumpForward") {
            self.jump_mode = Some(JumpDirection::Forward);
            return;
        }
        if kb.matches(data, "tui.editor.jumpBackward") {
            self.jump_mode = Some(JumpDirection::Backward);
            return;
        }

        // P. 可打印键（Kitty CSI-u / xterm modifyOtherKeys）。
        if let Some(printable) = decode_printable_key(data) {
            self.insert_character(&printable, false);
            return;
        }

        // Q. Shift+Space 的旧格式插入普通空格。
        if matches_key(data, "shift+space") {
            self.insert_character(" ", false);
            return;
        }

        // R. 普通字符。
        if !data.is_empty() && !data.chars().any(char::is_control) {
            self.insert_character(data, false);
        }
    }

    /// `shouldSubmitOnBackslashEnter(data, kb)`。
    ///
    /// 只有同时满足以下条件才把 `\` + Enter 视为提交：提交未禁用、按下的键**恰好**是
    /// `enter`、提交绑定里显式包含 `shift+enter`/`shift+return`、且光标前一个 UTF-16
    /// 码元是反斜杠。任一不满足都返回 false，交给后续换行逻辑。
    fn should_submit_on_backslash_enter(
        &self,
        data: &str,
        kb: &crate::keybindings::KeybindingsManager,
    ) -> bool {
        if self.disable_submit {
            return false;
        }
        if !matches_key(data, "enter") {
            return false;
        }
        let submit_keys = kb.get_keys("tui.input.submit");
        let has_shift_enter = submit_keys
            .iter()
            .any(|key| key == "shift+enter" || key == "shift+return");
        if !has_shift_enter {
            return false;
        }

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();
        self.state.cursor_col > 0
            && utf16_unit_at(&current_line, self.state.cursor_col - 1) == Some(b'\\' as u16)
    }

    /// `submitValue()`。
    ///
    /// 提交文本是**展开 marker 后**再按 JS 空白 trim 的结果。调用 `on_submit` 之前编辑器
    /// 已被重置：文本清空、paste registry/计数器清空、撤销栈清空、退出历史、滚动归零，
    /// 并先触发一次 `onChange`（此时文本为空）。因此提交回调里读到的编辑器状态是空文档。
    fn submit_value(&mut self) {
        self.cancel_autocomplete();
        let result = trim_js(&self.expand_paste_markers(&self.state.lines.join("\n"))).to_string();

        let images = self
            .on_submit_with_images
            .as_ref()
            .map(|_| self.get_image_attachments());
        self.state = EditorState {
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
        };
        self.pastes.clear();
        self.paste_counter = 0;
        self.images.clear();
        self.image_counter = 0;
        self.exit_history_browsing();
        self.scroll_offset = 0;
        self.undo_stack.clear();
        self.last_action = None;

        self.emit_change();
        if let (Some(callback), Some(images)) = (&mut self.on_submit_with_images, images) {
            callback(&result, &images);
        } else if let Some(callback) = &mut self.on_submit {
            callback(&result);
        }
    }
}
