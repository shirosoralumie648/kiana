//! `/tasks` 的 headless 文本与保留副本子命令接线。

use crate::AgentSession;
use crate::background::BackgroundTaskRecord;
use crate::subagent::isolation::handoff::{
    HandoffScope, execute_tasks_subcommand, format_pending_isolated_section,
    list_pending_isolated_copies,
};

use super::sanitize_status_text;

/// `/tasks` 的 headless 文本。
pub async fn format_tasks(session: &AgentSession) -> Result<String, String> {
    let cwd = std::path::PathBuf::from(session.session_manager().get_cwd());
    let section = tokio::task::spawn_blocking(move || pending_section_for(&cwd))
        .await
        .ok()
        .flatten();
    if session.background_task_manager().is_none() {
        return Ok(match section {
            Some(section) => {
                format!("Background tasks are not enabled for this session.\n\n{section}")
            }
            None => "Background tasks are not enabled for this session.".to_string(),
        });
    }
    let records = session
        .list_background_tasks()
        .await
        .map_err(|error| error.to_string())?;
    let base = format_task_records(&records);
    Ok(match section {
        Some(section) => format!("{base}\n\n{section}"),
        None => base,
    })
}

fn pending_section_for(cwd: &std::path::Path) -> Option<String> {
    let scope = HandoffScope::from_cwd(cwd);
    let copies = list_pending_isolated_copies(&scope);
    if copies.is_empty() {
        None
    } else {
        Some(format_pending_isolated_section(&copies))
    }
}

/// `/tasks diff|apply|discard ...` 子命令入口。
pub(super) async fn execute_tasks_args(
    session: &AgentSession,
    args: &str,
) -> Result<String, String> {
    execute_tasks_subcommand(session, args).await
}

/// 把任务记录格式化成稳定文本（供 [`format_tasks`] 与测试复用）。
pub fn format_task_records(records: &[BackgroundTaskRecord]) -> String {
    let mut records: Vec<&BackgroundTaskRecord> = records.iter().collect();
    records.sort_by(|left, right| {
        left.created_at_ms
            .cmp(&right.created_at_ms)
            .then_with(|| left.task_id.cmp(&right.task_id))
    });
    if records.is_empty() {
        return "No background tasks.".to_string();
    }

    let mut lines = vec![format!("Background tasks ({}):", records.len())];
    for record in records {
        let status = record.status.as_str();
        let kind = task_kind_label(&record.tool);
        let description = sanitize_status_text(record.description.as_deref().unwrap_or(""));
        let task_id = sanitize_status_text(&record.task_id);
        let output = if shows_output_path(&record.tool) {
            format!("  output: {}", sanitize_status_text(&record.output_path))
        } else {
            String::new()
        };
        lines.push(format!(
            "  [{status}] {kind}  \"{description}\"  {task_id}{output}"
        ));
    }
    lines.join("\n")
}

/// `BackgroundTaskRecord.tool` → 展示类别。
pub(super) fn task_kind_label(tool: &str) -> &str {
    match tool {
        "agent" | "task" | "subagent" => "agent",
        "bash" | "shell" | "execute_bash" | "powershell" => "shell",
        "monitor" | "monitors" => "monitor",
        other => other,
    }
}

/// 是否在文本里输出路径（与 qwen 的 tasksCommand 一致：只对 agent/shell）。
fn shows_output_path(tool: &str) -> bool {
    matches!(task_kind_label(tool), "agent" | "shell")
}
