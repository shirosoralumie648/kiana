//! Task record metadata and stable text summaries.

use kiana_session::background::{BackgroundTaskRecord, BackgroundTaskStatus, TaskUsage};
use kiana_tui::theme::ThemeColor;

use super::output::sanitize_task_text;

/// 组别按显示优先级排序，组内保留快照的时间顺序。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TaskGroup {
    NeedsAttention,
    Active,
    Finished,
}

impl TaskGroup {
    pub(super) fn for_status(status: BackgroundTaskStatus) -> Self {
        match status {
            BackgroundTaskStatus::Failed
            | BackgroundTaskStatus::Interrupted
            | BackgroundTaskStatus::TimedOut => Self::NeedsAttention,
            BackgroundTaskStatus::Queued | BackgroundTaskStatus::Running => Self::Active,
            BackgroundTaskStatus::Completed | BackgroundTaskStatus::Cancelled => Self::Finished,
        }
    }

    pub(super) fn title_key(self) -> &'static str {
        match self {
            Self::NeedsAttention => "tasks.group.needs_attention",
            Self::Active => "tasks.group.active",
            Self::Finished => "tasks.group.finished",
        }
    }
}

/// 后台任务类别。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKind {
    /// 子代理任务。
    Agent,
    /// 本地 shell 命令。
    Shell,
    /// 监视器任务（Kiana 暂无 producer，字段为未来兼容保留）。
    Monitor,
    /// 未识别的工具名，原样展示。
    Other(String),
}

impl TaskKind {
    /// 按工具名映射类别。
    pub fn from_tool(tool: &str) -> Self {
        match tool {
            "agent" | "task" | "subagent" => Self::Agent,
            "bash" | "shell" | "execute_bash" | "powershell" => Self::Shell,
            "monitor" | "monitors" => Self::Monitor,
            other => Self::Other(other.to_string()),
        }
    }

    /// 面板与 dump 里显示的类别名。
    pub fn label(&self) -> &str {
        match self {
            Self::Agent => "agent",
            Self::Shell => "shell",
            Self::Monitor => "monitor",
            Self::Other(tool) => tool,
        }
    }

    /// 是否在 headless dump 中输出 `output:` 路径。
    pub fn shows_output_path(&self) -> bool {
        matches!(self, Self::Agent | Self::Shell)
    }
}

/// 状态对应的图标与主题色（§6.2 的视觉表）。
pub fn status_visual(status: BackgroundTaskStatus) -> (&'static str, ThemeColor) {
    match status {
        BackgroundTaskStatus::Queued => ("◷", ThemeColor::Dim),
        BackgroundTaskStatus::Running => ("●", ThemeColor::Warning),
        BackgroundTaskStatus::Completed => ("✓", ThemeColor::Success),
        BackgroundTaskStatus::Failed | BackgroundTaskStatus::Interrupted => {
            ("✗", ThemeColor::Error)
        }
        BackgroundTaskStatus::Cancelled | BackgroundTaskStatus::TimedOut => ("○", ThemeColor::Dim),
    }
}

/// 面板里的一行任务：journal 记录 + 派生类别 + 宿主可选回填的统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksDialogRow {
    /// journal 的规范任务记录。
    pub record: BackgroundTaskRecord,
    /// 由 `record.tool` 派生的类别。
    pub kind: TaskKind,
    /// monitor 的事件数；`None` 表示不是 monitor 或宿主未提供。
    pub event_count: Option<u64>,
    /// 任务累计 usage；`None` 表示运行中且宿主未提供。
    pub usage: Option<TaskUsage>,
}

impl TasksDialogRow {
    /// 从 journal 记录构造一行。
    pub fn from_record(record: BackgroundTaskRecord) -> Self {
        let kind = TaskKind::from_tool(&record.tool);
        let usage = record.terminal.as_ref().map(|terminal| terminal.usage);
        Self {
            record,
            kind,
            event_count: None,
            usage,
        }
    }

    /// 回填 monitor 事件数（链式构造）。
    pub fn with_event_count(mut self, event_count: u64) -> Self {
        self.event_count = Some(event_count);
        self
    }

    /// 回填任务 usage（链式构造）。
    pub fn with_usage(mut self, usage: TaskUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    /// 类别显示名（未知工具即原始 tool）。
    pub fn kind_label(&self) -> &str {
        self.kind.label()
    }

    /// 单行描述：优先 `description`，为空时退化到 tool 名。
    pub fn description(&self) -> String {
        let text = self
            .record
            .description
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or(self.record.tool.as_str());
        sanitize_task_text(text)
    }

    /// 列表里显示的富状态标签。
    pub fn status_label(&self) -> String {
        let status = self.record.status;
        let terminal = self.record.terminal.as_ref();
        let exit_code = terminal.and_then(|terminal| terminal.exit_code);
        let reason = terminal
            .and_then(|terminal| terminal.reason.as_deref())
            .map(sanitize_task_text)
            .filter(|reason| !reason.is_empty());

        let mut label = match status {
            BackgroundTaskStatus::Queued => "queued".to_string(),
            BackgroundTaskStatus::Running => "running".to_string(),
            BackgroundTaskStatus::Completed => {
                if self.kind.has_exit_code() {
                    match exit_code {
                        Some(code) => format!("completed (exit {code})"),
                        None => "completed".to_string(),
                    }
                } else {
                    "completed".to_string()
                }
            }
            BackgroundTaskStatus::Failed => match reason {
                Some(reason) => format!("failed: {reason}"),
                None => "failed".to_string(),
            },
            BackgroundTaskStatus::Cancelled => "cancelled".to_string(),
            BackgroundTaskStatus::TimedOut => match reason {
                Some(reason) => format!("timed_out: {reason}"),
                None => "timed_out".to_string(),
            },
            BackgroundTaskStatus::Interrupted => match reason {
                Some(reason) => format!("interrupted: {reason}"),
                None => "interrupted".to_string(),
            },
        };

        if self.kind == TaskKind::Monitor
            && let Some(count) = self.event_count
        {
            let events = format!("{count} event{}", if count == 1 { "" } else { "s" });
            if label.ends_with(')') && label.contains("(exit ") {
                label.pop();
                label.push_str(", ");
                label.push_str(&events);
                label.push(')');
            } else {
                label.push_str(&format!(" ({events})"));
            }
        }
        label
    }
}

impl TaskKind {
    /// shell 与 monitor 会报告进程退出码；agent 没有。
    fn has_exit_code(&self) -> bool {
        matches!(self, Self::Shell | Self::Monitor)
    }
}

/// 面板打开时的一份任务快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksDialogSnapshot {
    /// 会话是否启用了后台任务 manager。
    pub manager_enabled: bool,
    /// 当前会话的任务行。
    pub rows: Vec<TasksDialogRow>,
    /// 最近一次拉取失败的原因；成功时为 `None`。
    pub load_error: Option<String>,
}

impl Default for TasksDialogSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl TasksDialogSnapshot {
    /// manager 已启用但没有任何任务的快照。
    pub fn empty() -> Self {
        Self {
            manager_enabled: true,
            rows: Vec::new(),
            load_error: None,
        }
    }

    /// manager 未启用（continuity 关闭）的快照。
    pub fn disabled() -> Self {
        Self {
            manager_enabled: false,
            rows: Vec::new(),
            load_error: None,
        }
    }

    /// 从 journal 记录构造快照（manager 视为已启用）。
    pub fn new(records: Vec<BackgroundTaskRecord>) -> Self {
        Self::with_rows(
            records
                .into_iter()
                .map(TasksDialogRow::from_record)
                .collect(),
        )
    }

    /// 从已构造的行构造快照（用于回填事件数/usage 的场景）。
    pub fn with_rows(rows: Vec<TasksDialogRow>) -> Self {
        let mut snapshot = Self {
            manager_enabled: true,
            rows,
            load_error: None,
        };
        snapshot.sort_rows();
        snapshot
    }

    /// 附加拉取错误（保留现有行，便于刷新失败时继续展示旧数据）。
    pub fn with_load_error(mut self, message: impl Into<String>) -> Self {
        self.load_error = Some(message.into());
        self
    }

    /// 按 `created_at_ms` 升序排序；相同时间用 task id 做稳定 tie-break。
    pub(super) fn sort_rows(&mut self) {
        self.rows.sort_by(|left, right| {
            left.record
                .created_at_ms
                .cmp(&right.record.created_at_ms)
                .then_with(|| left.record.task_id.cmp(&right.record.task_id))
        });
    }
}

/// 打开 `/tasks` 面板时拉取快照的通用异步入口。
pub async fn load_tasks_snapshot<F, Fut>(loader: F) -> TasksDialogSnapshot
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Option<Vec<BackgroundTaskRecord>>, String>>,
{
    match loader().await {
        Ok(Some(records)) => TasksDialogSnapshot::new(records),
        Ok(None) => TasksDialogSnapshot::disabled(),
        Err(message) => TasksDialogSnapshot::empty().with_load_error(message),
    }
}

/// 文本 dump 面对的消费端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TasksDumpMode {
    /// 交互式 TUI 的文本回退。
    Interactive,
    /// 非交互式 print 文本模式。
    NonInteractive,
    /// ACP / RPC 消费端。
    Acp,
}

/// 非交互模式下的任务文本 dump（print / RPC 的稳定面）。
pub fn format_tasks_dump(snapshot: &TasksDialogSnapshot) -> String {
    format_tasks_dump_for_mode(snapshot, TasksDumpMode::NonInteractive)
}

/// 按消费端输出任务文本 dump。
pub fn format_tasks_dump_for_mode(snapshot: &TasksDialogSnapshot, mode: TasksDumpMode) -> String {
    if !snapshot.manager_enabled {
        return "Background tasks are not enabled for this session.".to_string();
    }
    if let Some(error) = &snapshot.load_error {
        return format!(
            "Failed to load background tasks: {}",
            sanitize_task_text(error)
        );
    }

    let mut rows: Vec<&TasksDialogRow> = snapshot.rows.iter().collect();
    rows.sort_by(|left, right| {
        left.record
            .created_at_ms
            .cmp(&right.record.created_at_ms)
            .then_with(|| left.record.task_id.cmp(&right.record.task_id))
    });
    if rows.is_empty() {
        return "No background tasks.".to_string();
    }

    let mut lines = Vec::new();
    if mode == TasksDumpMode::Interactive {
        lines.push("Tip: open the /tasks dialog for details and cancellation.".to_string());
        lines.push(String::new());
    }
    lines.push(format!("Background tasks ({}):", rows.len()));
    for row in rows {
        let description = row.description();
        let kind = sanitize_task_text(row.kind_label());
        let task_id = sanitize_task_text(&row.record.task_id);
        let output = if row.kind.shows_output_path() {
            format!("  output: {}", sanitize_task_text(&row.record.output_path))
        } else {
            String::new()
        };
        lines.push(format!(
            "  [{}] {}  \"{}\"  {}{}",
            row.record.status.as_str(),
            kind,
            description,
            task_id,
            output
        ));
    }
    lines.join("\n")
}
