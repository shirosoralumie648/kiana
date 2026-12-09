use kiana_session::background::BackgroundTaskStatus;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::keys::decode_printable_key;

use super::{
    PAGE_SIZE, TASK_OUTPUT_VIEWPORT_LINES, TaskOutputPane, TaskOutputSource, TasksDialog,
    TasksDialogRow, TasksDialogView, TasksNotice,
};

impl TasksDialog {
    fn move_selection(&mut self, direction: isize, page: bool) {
        let len = self.visible_rows.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let step = if page { PAGE_SIZE as isize } else { 1 };
        let current = self.selected.min(len - 1) as isize;
        let next = (current + direction.signum() * step).clamp(0, len as isize - 1);
        self.selected = next as usize;
    }

    /// 当前活动行：列表页取选中行，详情页 / 输出页按 task id 查找。
    pub(super) fn active_row(&self) -> Option<&TasksDialogRow> {
        match &self.view {
            TasksDialogView::TaskList => self.selected_row(),
            TasksDialogView::TaskDetail { task_id } | TasksDialogView::TaskOutput { task_id } => {
                self.snapshot
                    .rows
                    .iter()
                    .find(|row| row.record.task_id == *task_id)
            }
        }
    }

    fn is_confirm(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.confirm") || key == "\n" || key == "\r"
    }

    fn is_cancel(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.cancel")
    }

    fn is_tab(key: &str) -> bool {
        get_keybindings().matches(key, "tui.input.tab")
    }

    fn is_up(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.up")
    }

    fn is_down(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.down")
    }

    fn is_page_up(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.pageUp")
    }

    fn is_page_down(key: &str) -> bool {
        get_keybindings().matches(key, "tui.select.pageDown")
    }

    fn is_backspace(key: &str) -> bool {
        get_keybindings().matches(key, "tui.editor.deleteCharBackward")
            || key == "\x7f"
            || key == "\x08"
    }

    /// 取出可打印输入；方向键、功能键等控制序列返回 `None`。
    fn printable_input(key: &str) -> Option<String> {
        if let Some(decoded) = decode_printable_key(key) {
            return Some(decoded);
        }
        if key.is_empty()
            || key.starts_with('\x1b')
            || key == "\t"
            || key == "\n"
            || key == "\r"
            || key == "\x7f"
            || key == "\x08"
            || key.chars().any(char::is_control)
        {
            return None;
        }
        Some(key.to_string())
    }

    fn handle_filter_input(&mut self, key: &str) {
        if Self::is_cancel(key) {
            self.filter_active = false;
            self.query.clear();
            self.rebuild_visible_rows();
            return;
        }
        if Self::is_confirm(key) {
            // 过滤中 Enter 只提交过滤并退出输入模式，不激活行。
            self.filter_active = false;
            return;
        }
        if Self::is_backspace(key) {
            self.query.pop();
            self.rebuild_visible_rows();
            return;
        }
        if let Some(text) = Self::printable_input(key) {
            self.query.push_str(&text);
            self.rebuild_visible_rows();
        }
    }

    pub(super) fn handle_list_input(&mut self, key: &str) {
        if self.filter_active {
            self.handle_filter_input(key);
            return;
        }
        if key == "/" {
            self.filter_active = true;
            self.query.clear();
            self.selected = 0;
            self.rebuild_visible_rows();
            return;
        }
        if Self::is_up(key) {
            self.move_selection(-1, false);
            return;
        }
        if Self::is_down(key) {
            self.move_selection(1, false);
            return;
        }
        if Self::is_page_up(key) {
            self.move_selection(-1, true);
            return;
        }
        if Self::is_page_down(key) {
            self.move_selection(1, true);
            return;
        }
        if Self::is_confirm(key) || Self::is_tab(key) {
            if let Some(task_id) = self.selected_task_id().map(str::to_string) {
                self.notice = None;
                self.view = TasksDialogView::TaskDetail { task_id };
            }
            return;
        }
        if Self::is_cancel(key) {
            self.close();
            return;
        }
        match key {
            "c" => self.cancel_active(),
            "r" => self.refresh(),
            _ => {}
        }
    }

    pub(super) fn handle_detail_input(&mut self, key: &str) {
        if Self::is_cancel(key) || Self::is_tab(key) {
            self.notice = None;
            self.view = TasksDialogView::TaskList;
            return;
        }
        if Self::is_confirm(key) || key == "o" {
            self.open_output();
            return;
        }
        match key {
            "c" => self.cancel_active(),
            "r" => self.refresh(),
            _ => {}
        }
    }

    /// 输出视图：只读滚动，`r` 重读文件并顺便刷新快照，Esc 返回详情。
    pub(super) fn handle_output_input(&mut self, key: &str) {
        if Self::is_cancel(key) {
            self.notice = None;
            self.output = None;
            self.view = match self.view.clone() {
                TasksDialogView::TaskOutput { task_id } => TasksDialogView::TaskDetail { task_id },
                other => other,
            };
            return;
        }
        if Self::is_up(key) {
            self.scroll_output(-1, 1);
            return;
        }
        if Self::is_down(key) {
            self.scroll_output(1, 1);
            return;
        }
        if Self::is_page_up(key) {
            self.scroll_output(-1, PAGE_SIZE);
            return;
        }
        if Self::is_page_down(key) {
            self.scroll_output(1, PAGE_SIZE);
            return;
        }
        if key == "r" {
            self.reload_output();
            self.refresh();
        }
    }

    /// 按 `direction` 移动输出视图的滚动起点，步长为 `step` 行。
    fn scroll_output(&mut self, direction: isize, step: usize) {
        let Some(pane) = self.output.as_mut() else {
            return;
        };
        let max_scroll = pane.max_scroll();
        let current = pane.scroll.min(max_scroll) as isize;
        pane.scroll =
            (current + direction.signum() * step as isize).clamp(0, max_scroll as isize) as usize;
    }

    /// 打开当前活动行的输出尾部视图；读取失败只设置 notice，视图不变。
    fn open_output(&mut self) {
        let Some(task_id) = self.active_row().map(|row| row.record.task_id.clone()) else {
            return;
        };
        self.load_output(&task_id, false);
    }

    /// 重读输出页正在看的任务；保持滚动位置（夹到新内容的有效范围）。
    fn reload_output(&mut self) {
        let task_id = match &self.view {
            TasksDialogView::TaskOutput { task_id } => task_id.clone(),
            _ => return,
        };
        self.load_output(&task_id, true);
    }

    fn load_output(&mut self, task_id: &str, keep_scroll: bool) {
        let Some(record) = self
            .snapshot
            .rows
            .iter()
            .find(|row| row.record.task_id == task_id)
            .map(|row| row.record.clone())
        else {
            return;
        };
        match (self.callbacks.on_load_output)(&record) {
            Ok(source) => {
                let (lines, truncated, missing, file_bytes) = match source {
                    TaskOutputSource::Missing => (Vec::new(), false, true, 0),
                    TaskOutputSource::Loaded(tail) => {
                        (tail.lines, tail.truncated, false, tail.file_bytes)
                    }
                };
                let previous_scroll = if keep_scroll {
                    self.output.as_ref().map(|pane| pane.scroll)
                } else {
                    None
                };
                let max_scroll = lines.len().saturating_sub(TASK_OUTPUT_VIEWPORT_LINES);
                // 初次打开时停在尾部（这是 tail 视图，最新内容在最后）；重读时保留位置。
                let scroll = previous_scroll.unwrap_or(max_scroll).min(max_scroll);
                self.notice = None;
                self.output = Some(TaskOutputPane {
                    task_id: record.task_id.clone(),
                    path: record.output_path.clone(),
                    lines,
                    truncated,
                    missing,
                    running: record.status == BackgroundTaskStatus::Running,
                    file_bytes,
                    scroll,
                });
                self.view = TasksDialogView::TaskOutput {
                    task_id: record.task_id,
                };
            }
            Err(message) => {
                self.notice = Some(TasksNotice::error(message));
            }
        }
    }

    fn close(&mut self) {
        (self.callbacks.on_close)();
    }

    fn refresh(&mut self) {
        (self.callbacks.on_refresh)();
    }

    /// 取消当前活动行；只有非终态任务会调用宿主回调。
    fn cancel_active(&mut self) {
        let Some(row) = self.active_row().cloned() else {
            return;
        };
        if row.record.status.is_terminal() {
            self.notice = Some(TasksNotice::info("Task is already finished."));
            return;
        }
        match (self.callbacks.on_cancel)(&row.record) {
            Ok(true) if self.deferred_cancel => {
                self.notice = Some(TasksNotice::info(
                    self.translator
                        .t("tasks.cancel_requested", &[("id", &row.record.task_id)]),
                ));
            }
            Ok(true) => {
                self.notice = Some(TasksNotice::info(format!(
                    "Cancelled {}",
                    row.record.task_id
                )));
                // 组件不本地改状态：宿主刷新后拿到 journal 的真实终态；刷新前重复按 c
                // 由 manager 的 CAS 返回 Ok(false)，不会重复取消。
                (self.callbacks.on_refresh)();
            }
            Ok(false) => {
                self.notice = Some(TasksNotice::info("Task is already finished."));
            }
            Err(message) => {
                self.notice = Some(TasksNotice::error(message));
            }
        }
    }
}
