//! Background task list, details, and bounded output view.

mod input;
mod output;
mod render;
mod snapshot;

use std::any::Any;

use kiana_session::background::{BackgroundTaskRecord, BackgroundTaskStatus};
use kiana_tui::tui::{Component, Focusable};

use crate::components::panel_opening::PanelOpening;
use crate::render_core::i18n::{LocalePack, Translator, builtin_pack};

pub use output::{
    TASK_OUTPUT_LINE_MAX_WIDTH, TASK_OUTPUT_MAX_BYTES, TASK_OUTPUT_MAX_LINES, TaskOutputSource,
    TaskOutputTail, read_output_tail, read_tail_bytes, sanitize_output_line, truncate_output_line,
};
pub use render::format_task_duration;
use render::now_millis;
use snapshot::TaskGroup;
pub use snapshot::{
    TaskKind, TasksDialogRow, TasksDialogSnapshot, TasksDumpMode, format_tasks_dump,
    format_tasks_dump_for_mode, load_tasks_snapshot, status_visual,
};

const PAGE_SIZE: usize = 8;
pub const TASK_OUTPUT_VIEWPORT_LINES: usize = 16;

/// notice 的级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TasksNoticeKind {
    /// 普通信息（灰色）。
    Info,
    /// 错误（红色）。
    Error,
}

/// 面板底部的一行提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksNotice {
    /// 级别。
    pub kind: TasksNoticeKind,
    /// 文案（渲染前会经 `sanitize_task_text` 处理）。
    pub message: String,
}

impl TasksNotice {
    /// 信息提示。
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            kind: TasksNoticeKind::Info,
            message: message.into(),
        }
    }

    /// 错误提示。
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            kind: TasksNoticeKind::Error,
            message: message.into(),
        }
    }
}

/// 输出尾部视图的滚动状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutputPane {
    /// 正在查看的任务 id。
    pub task_id: String,
    /// 读取的输出文件路径（原样保存，渲染时再清洗）。
    pub path: String,
    /// 清洗后的显示行。
    pub lines: Vec<String>,
    /// 开头内容被丢弃。
    pub truncated: bool,
    /// 输出文件不存在。
    pub missing: bool,
    /// 读取时任务仍在运行（输出可能继续增长）。
    pub running: bool,
    /// 读取时的文件字节数。
    pub file_bytes: u64,
    /// 第一个可见行的下标。
    pub scroll: usize,
}

impl TaskOutputPane {
    /// 一屏最多展示的行数。
    pub fn viewport(&self) -> usize {
        TASK_OUTPUT_VIEWPORT_LINES
    }

    /// 最大滚动起点。
    pub fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(TASK_OUTPUT_VIEWPORT_LINES)
    }
}

/// 面板当前视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TasksDialogView {
    /// 任务列表。
    TaskList,
    /// 单个任务的详情；按 task id 定位，刷新后仍能回到同一任务。
    TaskDetail {
        /// 正在查看的任务 id。
        task_id: String,
    },
    /// 输出文件尾部（只读滚动视图）；具体内容见 [`TasksDialog::output_pane`]。
    TaskOutput {
        /// 正在查看的任务 id。
        task_id: String,
    },
}

/// 取消回调。
pub type TasksCancelCallback = Box<dyn FnMut(&BackgroundTaskRecord) -> Result<bool, String>>;

/// 输出读取回调。
pub type TasksOutputCallback =
    Box<dyn FnMut(&BackgroundTaskRecord) -> Result<TaskOutputSource, String>>;

/// 宿主提供的回调面。
pub struct TasksDialogCallbacks {
    /// `c` 键的取消入口。
    pub on_cancel: TasksCancelCallback,
    /// `r` 键的刷新入口。
    pub on_refresh: Box<dyn FnMut()>,
    /// 列表页 `Esc` 的关闭入口。
    pub on_close: Box<dyn FnMut()>,
    /// 详情页 `Enter` / `o` 的输出读取入口（只读操作）。
    pub on_load_output: TasksOutputCallback,
}

impl Default for TasksDialogCallbacks {
    fn default() -> Self {
        Self {
            on_cancel: Box::new(|_| Ok(true)),
            on_refresh: Box::new(|| {}),
            on_close: Box::new(|| {}),
            on_load_output: Box::new(|record| {
                read_output_tail(&record.output_path).map_err(|error| error.to_string())
            }),
        }
    }
}

/// [`TasksDialog::new`] 的参数。
pub struct TasksDialogOptions {
    /// 初始快照（[`TasksDialogSnapshot::new`] / [`load_tasks_snapshot`] 的结果）。
    pub snapshot: TasksDialogSnapshot,
    /// 宿主回调。
    pub callbacks: TasksDialogCallbacks,
}

/// `/tasks` 后台任务对话框。
pub struct TasksDialog {
    snapshot: TasksDialogSnapshot,
    view: TasksDialogView,
    /// 输出尾部视图的内容；仅当 `view` 是 [`TasksDialogView::TaskOutput`] 时存在。
    output: Option<TaskOutputPane>,
    /// 当前过滤结果里的选中下标。
    selected: usize,
    /// 当前过滤结果中的快照下标，按 TaskGroup 分组。
    visible_rows: Vec<usize>,
    translator: Translator,
    /// 过滤查询串。
    query: String,
    /// 是否处于过滤输入模式。
    filter_active: bool,
    notice: Option<TasksNotice>,
    callbacks: TasksDialogCallbacks,
    deferred_cancel: bool,
    focused: bool,
    opening: Option<PanelOpening>,
}

impl TasksDialog {
    /// 构造面板。初始视图是任务列表，选中第一行。
    pub fn new(options: TasksDialogOptions) -> Self {
        let pack = builtin_pack("en").unwrap_or_else(|| LocalePack::empty("en"));
        Self::with_translator(options, Translator::new(pack.clone(), pack))
    }

    /// 使用宿主的 UI 语言渲染面板。
    pub fn with_translator(options: TasksDialogOptions, translator: Translator) -> Self {
        let mut snapshot = options.snapshot;
        snapshot.sort_rows();
        let mut dialog = Self {
            snapshot,
            view: TasksDialogView::TaskList,
            output: None,
            selected: 0,
            visible_rows: Vec::new(),
            translator,
            query: String::new(),
            filter_active: false,
            notice: None,
            callbacks: options.callbacks,
            deferred_cancel: false,
            focused: false,
            opening: None,
        };
        dialog.rebuild_visible_rows();
        dialog
    }

    pub(crate) fn set_opening(&mut self, opening: Option<PanelOpening>) {
        self.opening = opening;
    }

    /// 异步宿主负责在取消请求完成后回填结果和刷新。
    pub(crate) fn with_deferred_cancel(mut self) -> Self {
        self.deferred_cancel = true;
        self
    }

    /// 当前快照。
    pub fn snapshot(&self) -> &TasksDialogSnapshot {
        &self.snapshot
    }

    /// 当前视图。
    pub fn view(&self) -> &TasksDialogView {
        &self.view
    }

    /// 输出尾部视图的内容；不在输出视图时为 `None`。
    pub fn output_pane(&self) -> Option<&TaskOutputPane> {
        self.output.as_ref()
    }

    /// 过滤结果里的选中下标。
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// 当前过滤结果，按面板中的分组顺序排列。
    pub fn filtered_rows(&self) -> Vec<&TasksDialogRow> {
        self.visible_rows
            .iter()
            .map(|&index| &self.snapshot.rows[index])
            .collect()
    }

    /// 选中行；空列表或过滤无结果时为 `None`。
    pub fn selected_row(&self) -> Option<&TasksDialogRow> {
        self.visible_rows
            .get(self.selected)
            .map(|&index| &self.snapshot.rows[index])
    }

    /// 选中行的 task id。
    pub fn selected_task_id(&self) -> Option<&str> {
        self.selected_row().map(|row| row.record.task_id.as_str())
    }

    /// 当前 notice。
    pub fn notice(&self) -> Option<&TasksNotice> {
        self.notice.as_ref()
    }

    /// 过滤查询串。
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 是否处于过滤输入模式。
    pub fn is_filter_active(&self) -> bool {
        self.filter_active
    }

    /// 替换快照并尽量保持选中的 task id。
    pub fn set_snapshot(&mut self, snapshot: TasksDialogSnapshot) {
        let previous_task_id = self.selected_task_id().map(str::to_string);
        let viewing_task_id = match &self.view {
            TasksDialogView::TaskList => None,
            TasksDialogView::TaskDetail { task_id } | TasksDialogView::TaskOutput { task_id } => {
                Some(task_id.clone())
            }
        };

        self.snapshot = snapshot;
        self.snapshot.sort_rows();
        self.rebuild_visible_rows();

        if let Some(task_id) = previous_task_id
            && let Some(index) = self
                .visible_rows
                .iter()
                .position(|&index| self.snapshot.rows[index].record.task_id == task_id)
        {
            self.selected = index;
        }
        let Some(viewing_task_id) = viewing_task_id else {
            return;
        };
        let status = self
            .snapshot
            .rows
            .iter()
            .find(|row| row.record.task_id == viewing_task_id)
            .map(|row| row.record.status);
        match status {
            None => {
                self.view = TasksDialogView::TaskList;
                self.output = None;
            }
            Some(status) => {
                if let Some(pane) = self.output.as_mut() {
                    pane.running = status == BackgroundTaskStatus::Running;
                }
            }
        }
    }

    /// 设置 notice（宿主用于异步错误或进度提示）。
    pub fn set_notice(&mut self, notice: Option<TasksNotice>) {
        self.notice = notice;
    }

    /// 清空 notice。
    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// 行是否匹配当前过滤串。
    fn matches_query(row: &TasksDialogRow, needle: &str) -> bool {
        needle.is_empty()
            || row.record.task_id.to_lowercase().contains(needle)
            || row.record.tool.to_lowercase().contains(needle)
            || row.kind_label().to_lowercase().contains(needle)
            || row.record.status.as_str().contains(needle)
            || row.description().to_lowercase().contains(needle)
    }

    fn rebuild_visible_rows(&mut self) {
        let needle = self.query.to_lowercase();
        self.visible_rows.clear();
        for (index, row) in self.snapshot.rows.iter().enumerate() {
            if Self::matches_query(row, &needle) {
                self.visible_rows.push(index);
            }
        }
        self.visible_rows
            .sort_by_key(|&index| TaskGroup::for_status(self.snapshot.rows[index].record.status));
        self.selected = self.selected.min(self.visible_rows.len().saturating_sub(1));
    }
}

impl Component for TasksDialog {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.render_at(width, now_millis())
    }

    fn handle_input(&mut self, key_data: &str) {
        match self.view.clone() {
            TasksDialogView::TaskList => self.handle_list_input(key_data),
            TasksDialogView::TaskDetail { .. } => self.handle_detail_input(key_data),
            TasksDialogView::TaskOutput { .. } => self.handle_output_input(key_data),
        }
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }

    fn width(&self) -> Option<f64> {
        None
    }
}

impl Focusable for TasksDialog {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}
