use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, TimeZone};
use kiana_tui::text::{truncate_to_width, truncate_to_width_default, visible_width};
use kiana_tui::theme::{THEME, ThemeColor};

use crate::components::panel_opening::PanelOpening;

use super::output::sanitize_task_text;
use super::{
    PAGE_SIZE, TASK_OUTPUT_VIEWPORT_LINES, TaskGroup, TasksDialog, TasksDialogRow, TasksDialogView,
    TasksNotice, TasksNoticeKind, status_visual,
};
use crate::cockpit::paint_fg as fg;

const LIST_VIEWPORT_ROWS: usize = PAGE_SIZE;
const SPLIT_MIN_WIDTH: usize = 116;
const COMPACT_LIST_MAX_WIDTH: usize = 70;
const PANE_DIVIDER: &str = " │ ";
const PANE_DIVIDER_WIDTH: usize = 3;

/// task id 超长时保留的前缀宽度；`task_8f…` 总宽 8。
const TASK_ID_PREFIX_WIDTH: usize = 7;

impl TasksDialog {
    /// 按视口宽度渲染；`now_ms` 由调用方注入，便于测试固定相对时长。
    pub fn render_at(&mut self, width: usize, now_ms: u64) -> Vec<String> {
        let width = width.max(1);
        let body = match &self.view {
            TasksDialogView::TaskList => self.render_list(width, now_ms),
            TasksDialogView::TaskDetail { task_id } => self.render_detail(task_id, now_ms),
            TasksDialogView::TaskOutput { task_id } => self.render_output(task_id),
        };
        let mut lines = vec![PanelOpening::top_rule(self.opening.as_ref(), width)];
        for line in body {
            lines.push(truncate_to_width_default(&line, width));
        }
        lines.push(fg(ThemeColor::BorderMuted, &"─".repeat(width)));
        lines
    }

    fn render_list(&self, width: usize, now_ms: u64) -> Vec<String> {
        let mut lines = vec![bold(&self.translator.t(
            "tasks.title",
            &[("count", &self.snapshot.rows.len().to_string())],
        ))];

        if let Some(error) = &self.snapshot.load_error {
            lines.push(fg(
                ThemeColor::Error,
                &self
                    .translator
                    .t("tasks.load_error", &[("error", &sanitize_task_text(error))]),
            ));
        }

        if !self.snapshot.manager_enabled {
            lines.push(fg(
                ThemeColor::Dim,
                &self.translator.t("tasks.disabled", &[]),
            ));
        } else {
            if let Some(filter) = self.render_filter_line() {
                lines.push(filter);
            }
            match self.selected_row() {
                None => {
                    let key = if self.query.is_empty() {
                        "tasks.empty"
                    } else {
                        "tasks.no_matches"
                    };
                    lines.push(fg(ThemeColor::Dim, &self.translator.t(key, &[])));
                }
                Some(row) if width >= SPLIT_MIN_WIDTH => {
                    let list_width = width / 2 + width / 20;
                    let detail_width = width - list_width - PANE_DIVIDER_WIDTH;
                    let list = self.render_rows(list_width, now_ms);
                    let details = self.render_detail_fields(row, now_ms);
                    let divider = fg(ThemeColor::BorderMuted, PANE_DIVIDER);
                    for index in 0..list.len().max(details.len()) {
                        let left = list.get(index).map(String::as_str).unwrap_or_default();
                        let right = details.get(index).map(String::as_str).unwrap_or_default();
                        let left =
                            pad_visible(&truncate_to_width_default(left, list_width), list_width);
                        let right = truncate_to_width_default(right, detail_width);
                        lines.push(format!("{left}{divider}{right}"));
                    }
                }
                Some(_) => lines.extend(self.render_rows(width, now_ms)),
            }
        }

        let hint = if !self.snapshot.manager_enabled {
            "tasks.hint.close"
        } else {
            "tasks.hint.list"
        };
        lines.push(fg(ThemeColor::Dim, &self.translator.t(hint, &[])));
        if let Some(notice) = &self.notice {
            lines.push(render_notice(notice));
        }
        lines
    }

    fn render_filter_line(&self) -> Option<String> {
        if !self.filter_active && self.query.is_empty() {
            return None;
        }
        let cursor = if self.filter_active { "▏" } else { "" };
        Some(format!(
            " {} {}{cursor}",
            fg(ThemeColor::Accent, &self.translator.t("tasks.filter", &[])),
            fg(ThemeColor::Text, &self.query)
        ))
    }

    /// 按页渲染过滤结果。组标题不参与选择，跨页时重复当前组的标题。
    fn render_rows(&self, width: usize, now_ms: u64) -> Vec<String> {
        let start = self.selected / LIST_VIEWPORT_ROWS * LIST_VIEWPORT_ROWS;
        let count = self.visible_rows.len();
        let end = (start + LIST_VIEWPORT_ROWS).min(count);
        let mut lines = Vec::new();
        if count > LIST_VIEWPORT_ROWS {
            lines.push(fg(
                ThemeColor::Dim,
                &format!("{}–{} / {count}", start + 1, end),
            ));
        }

        let mut previous_group = None;
        for (offset, &index) in self.visible_rows[start..end].iter().enumerate() {
            let row = &self.snapshot.rows[index];
            let group = TaskGroup::for_status(row.record.status);
            if previous_group != Some(group) {
                lines.push(bold(&self.translator.t(group.title_key(), &[])));
                previous_group = Some(group);
            }
            let (icon, color) = status_visual(row.record.status);
            let prefix = if start + offset == self.selected {
                "→ "
            } else {
                "  "
            };
            let icon = fg(color, icon);
            let description = row.description();

            let line = if width <= COMPACT_LIST_MAX_WIDTH {
                let status = row.record.status.as_str();
                let available = width.saturating_sub(6 + status.len());
                if available >= 22 {
                    let task_id = short_task_id(&row.record.task_id);
                    let text_width = available - visible_width(&task_id) - 2;
                    let description = truncate_to_width_default(&description, text_width);
                    format!(
                        "{prefix}{icon} {status}  {description}  {}",
                        fg(ThemeColor::Dim, &task_id),
                    )
                } else {
                    format!("{prefix}{icon} {status}  {description}")
                }
            } else {
                let status = pad_visible(&truncate_to_width_default(&row.status_label(), 24), 24);
                let kind = pad_visible(
                    &truncate_to_width_default(&sanitize_task_text(row.kind_label()), 12),
                    12,
                );
                let task_id = pad_visible(&short_task_id(&row.record.task_id), 8);
                let duration = format_task_duration(row_duration_ms(row, now_ms));
                // Prefix, icon, delimiters, status, kind and ID occupy 56 columns.
                let description_width = width.saturating_sub(56 + visible_width(&duration));
                let description = pad_visible(
                    &truncate_to_width_default(&description, description_width),
                    description_width,
                );
                format!(
                    "{prefix}{icon} {status}  {}  {description}  {}  {}",
                    fg(ThemeColor::Dim, &kind),
                    fg(ThemeColor::Dim, &task_id),
                    fg(ThemeColor::Dim, &duration),
                )
            };
            lines.push(line);
        }
        lines
    }

    fn render_detail(&self, task_id: &str, now_ms: u64) -> Vec<String> {
        let Some(row) = self
            .snapshot
            .rows
            .iter()
            .find(|row| row.record.task_id == task_id)
        else {
            return vec![fg(
                ThemeColor::Error,
                "This task is no longer tracked by the background task manager.",
            )];
        };
        let mut lines = self.render_detail_fields(row, now_ms);
        lines.push(String::new());
        lines.push(fg(
            ThemeColor::Dim,
            &self.translator.t("tasks.hint.detail", &[]),
        ));
        if let Some(notice) = &self.notice {
            lines.push(render_notice(notice));
        }
        lines
    }

    fn render_detail_fields(&self, row: &TasksDialogRow, now_ms: u64) -> Vec<String> {
        let record = &row.record;
        let mut lines = vec![bold(&self.translator.t(
            "tasks.detail.title",
            &[("id", &sanitize_task_text(&record.task_id))],
        ))];
        lines.push(label_value(
            &self.translator.t("tasks.field.status", &[]),
            &row.status_label(),
        ));
        lines.push(label_value(
            &self.translator.t("tasks.field.kind", &[]),
            &sanitize_task_text(row.kind_label()),
        ));
        lines.push(label_value(
            &self.translator.t("tasks.field.tool", &[]),
            &sanitize_task_text(&record.tool),
        ));
        if let Some(description) = record.description.as_deref() {
            let description = sanitize_task_text(description);
            if !description.is_empty() {
                lines.push(label_value(
                    &self.translator.t("tasks.field.description", &[]),
                    &description,
                ));
            }
        }
        lines.push(label_value(
            &self.translator.t("tasks.field.created", &[]),
            &format!(
                "{} ({})",
                format_timestamp_ms(record.created_at_ms),
                format_ago(now_ms, record.created_at_ms)
            ),
        ));
        lines.push(label_value(
            &self.translator.t("tasks.field.updated", &[]),
            &format!(
                "{} ({})",
                format_timestamp_ms(record.updated_at_ms),
                format_ago(now_ms, record.updated_at_ms)
            ),
        ));
        lines.push(label_value(
            &self.translator.t("tasks.field.output", &[]),
            &format!(
                "{} ({}, truncated: {})",
                sanitize_task_text(&record.output_path),
                format_bytes(record.output_bytes),
                if record.output_truncated { "yes" } else { "no" }
            ),
        ));
        if let Some(usage) = row.usage {
            lines.push(label_value(
                &self.translator.t("tasks.field.usage", &[]),
                &format!(
                    "in {} · out {} · total {}",
                    format_compact_count(usage.input_tokens),
                    format_compact_count(usage.output_tokens),
                    format_compact_count(usage.total_tokens)
                ),
            ));
        }
        if let Some(terminal) = &record.terminal {
            let mut parts = vec![terminal.status.as_str().to_string()];
            if let Some(exit_code) = terminal.exit_code {
                parts.push(format!("exit {exit_code}"));
            }
            if let Some(reason) = terminal.reason.as_deref() {
                let reason = sanitize_task_text(reason);
                if !reason.is_empty() {
                    parts.push(format!("reason: {reason}"));
                }
            }
            parts.push(format!(
                "finished {}",
                format_timestamp_ms(terminal.finished_at_ms)
            ));
            if let Some(acceptance) = &terminal.acceptance {
                parts.push(format!("acceptance: {}", acceptance.status.as_str()));
            }
            lines.push(label_value(
                &self.translator.t("tasks.field.terminal", &[]),
                &parts.join(" · "),
            ));
        }
        if let Some(pid) = record.pid {
            lines.push(label_value(
                &self.translator.t("tasks.field.pid", &[]),
                &pid.to_string(),
            ));
        }
        lines
    }

    /// 只读输出尾部视图。`lines` 在读取时已清洗并截断，渲染只做视口切片与整行宽度兜底。
    fn render_output(&self, task_id: &str) -> Vec<String> {
        let Some(pane) = self.output.as_ref().filter(|pane| pane.task_id == task_id) else {
            return vec![fg(
                ThemeColor::Error,
                "This task's output is no longer available.",
            )];
        };
        let mut lines = vec![bold(&format!(
            "Task {} output",
            sanitize_task_text(task_id)
        ))];
        let size = if pane.missing {
            String::new()
        } else {
            format!(" ({})", format_bytes(pane.file_bytes))
        };
        lines.push(label_value(
            "output",
            &format!("{}{size}", sanitize_task_text(&pane.path)),
        ));

        if pane.missing {
            lines.push(fg(
                ThemeColor::Dim,
                "No output file (it may not have been created yet).",
            ));
        } else if pane.lines.is_empty() {
            lines.push(fg(
                ThemeColor::Dim,
                if pane.running {
                    "No output yet; the task is still running."
                } else {
                    "No output."
                },
            ));
        } else {
            let mut source = format!("showing last {} lines", pane.lines.len());
            if pane.truncated {
                source.push_str(" (older output omitted)");
            }
            if pane.running {
                source.push_str(" · task is still running; output may grow");
            }
            lines.push(fg(ThemeColor::Dim, &source));

            let start = pane.scroll.min(pane.max_scroll());
            let end = (start + TASK_OUTPUT_VIEWPORT_LINES).min(pane.lines.len());
            lines.extend(
                pane.lines[start..end]
                    .iter()
                    .map(|line| format!("  {line}")),
            );
            lines.push(fg(
                ThemeColor::Dim,
                &format!("lines {}-{} of {}", start + 1, end, pane.lines.len()),
            ));
        }

        lines.push(String::new());
        lines.push(fg(
            ThemeColor::Dim,
            "↑↓ scroll · PageUp/PageDown page · r reload · Esc back",
        ));
        if let Some(notice) = &self.notice {
            lines.push(render_notice(notice));
        }
        lines
    }
}

/// 主题粗体；主题未初始化时退化为原文本。
fn bold(text: &str) -> String {
    THEME.bold(text).unwrap_or_else(|_| text.to_string())
}

/// `label: value` 形式的详情行（label 灰色）。
fn label_value(label: &str, value: &str) -> String {
    format!("  {} {}", fg(ThemeColor::Dim, &format!("{label}:")), value)
}

/// 渲染 notice。
fn render_notice(notice: &TasksNotice) -> String {
    let message = sanitize_task_text(&notice.message);
    match notice.kind {
        TasksNoticeKind::Info => fg(ThemeColor::Dim, &format!("ℹ {message}")),
        TasksNoticeKind::Error => fg(ThemeColor::Error, &format!("✗ {message}")),
    }
}

/// 按可见宽度补空格；已超宽时原样返回（由整行截断兜底）。
fn pad_visible(text: &str, width: usize) -> String {
    let current = visible_width(text);
    if current >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - current))
    }
}

/// task id 的短形式：超过 8 列时保留 7 列前缀加省略号（`task_8f…`）。
fn short_task_id(task_id: &str) -> String {
    let sanitized = sanitize_task_text(task_id);
    if visible_width(&sanitized) > TASK_ID_PREFIX_WIDTH + 1 {
        // 必须显式传空省略号：`truncate_to_width_default` 自带 `...`，再追加 `…`
        // 会让前缀短一截并出现双重省略号。
        format!(
            "{}…",
            truncate_to_width(&sanitized, TASK_ID_PREFIX_WIDTH, "", false)
        )
    } else {
        sanitized
    }
}

/// 列表里显示的时长：终态用 `updated_at_ms`，运行中用 `now_ms`。
fn row_duration_ms(row: &TasksDialogRow, now_ms: u64) -> u64 {
    let end = if row.record.status.is_terminal() {
        row.record.updated_at_ms
    } else {
        now_ms
    };
    end.saturating_sub(row.record.created_at_ms)
}

/// 列表时长格式：`MM:SS`、`HH:MM:SS`，超过一天追加天数。
pub fn format_task_duration(duration_ms: u64) -> String {
    let seconds = duration_ms / 1000;
    if seconds < 3600 {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    } else if seconds < 86_400 {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        )
    } else {
        format!(
            "{}d {:02}:{:02}:{:02}",
            seconds / 86_400,
            (seconds % 86_400) / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        )
    }
}

/// 详情里的相对时长（`12s ago`、`1m 3s ago`、`2h 5m ago`、`3d 4h ago`）。
fn format_task_duration_words(duration_ms: u64) -> String {
    let seconds = duration_ms / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        let minutes = seconds / 60;
        let remainder = seconds % 60;
        if remainder == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {remainder}s")
        }
    } else if seconds < 86_400 {
        let hours = seconds / 3600;
        let minutes = (seconds % 3600) / 60;
        if minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {minutes}m")
        }
    } else {
        let days = seconds / 86_400;
        let hours = (seconds % 86_400) / 3600;
        if hours == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {hours}h")
        }
    }
}

/// `12s ago` 形式的相对时间；时钟回拨时按 0 处理。
fn format_ago(now_ms: u64, then_ms: u64) -> String {
    format!(
        "{} ago",
        format_task_duration_words(now_ms.saturating_sub(then_ms))
    )
}

/// Unix 毫秒 → 本地时区 `YYYY-MM-DD HH:MM:SS`。
fn format_timestamp_ms(timestamp_ms: u64) -> String {
    match Local.timestamp_millis_opt(timestamp_ms as i64).single() {
        Some(datetime) => datetime.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => timestamp_ms.to_string(),
    }
}

/// 字节数的紧凑展示（`512 B`、`1.2 KB`、`3.4 MB`、`1.0 GB`）。
fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * 1024 * 1024;
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{:.1} KB", bytes as f64 / KIB as f64)
    } else if bytes < GIB {
        format!("{:.1} MB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.1} GB", bytes as f64 / GIB as f64)
    }
}

/// token 数的紧凑展示（与 footer 的 `format_tokens` 不同，这里固定一位小数以便详情对齐）。
fn format_compact_count(value: u64) -> String {
    if value < 1000 {
        value.to_string()
    } else if value < 1_000_000 {
        format!("{:.1}k", value as f64 / 1000.0)
    } else {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    }
}

/// 当前 Unix 毫秒。
pub(super) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
