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
    let session_id = session.session_id();
    let cwd = std::path::PathBuf::from(session.session_manager().get_cwd());
    let section = tokio::task::spawn_blocking(move || pending_section_for(&cwd))
        .await
        .ok()
        .flatten();
    if session.session_id() != session_id {
        return Ok("会话已切换，后台状态未知；请重新打开 /tasks。".to_owned());
    }
    if session.background_task_manager().is_none() {
        let fleet = fleet_summary(session, &session_id).await;
        if session.session_id() != session_id {
            return Ok("会话已切换，后台状态未知；请重新打开 /tasks。".to_owned());
        }
        let base = "Background tasks are not enabled for this session.";
        return Ok(match section {
            Some(section) => format!("{fleet}\n\n{base}\n\n{section}"),
            None => format!("{fleet}\n\n{base}"),
        });
    }
    let records = session
        .list_background_tasks()
        .await
        .map_err(|error| error.to_string())?;
    if session.session_id() != session_id {
        return Ok("会话已切换，后台状态未知；请重新打开 /tasks。".to_owned());
    }
    let fleet = fleet_summary(session, &session_id).await;
    if session.session_id() != session_id {
        return Ok("会话已切换，后台状态未知；请重新打开 /tasks。".to_owned());
    }
    let mut base = format!("{fleet}\n\n{}", format_task_records(&records));
    if !records.is_empty() {
        base.push_str(
            "\n/tasks closeout cancel <任务ID> 停止单项 · /tasks closeout 查看许可与回执",
        );
    }
    Ok(match section {
        Some(section) => format!("{base}\n\n{section}"),
        None => base,
    })
}

/// Scope the observation to an owned Work selected in this conversation.
/// Unscoped Fleet agents have no branch provenance and cannot be attributed.
async fn fleet_projection(
    session: &AgentSession,
    session_id: &str,
) -> Option<crate::projections::BackgroundProjection> {
    let engine = session.work_engine();
    let identity = engine.execution_identity(None);
    let uid = identity.work_uid.clone()?;
    let work = crate::work_d0::WorkUid(uid.clone());
    if !engine.visible_in_conversation(Some(&work)) {
        return None;
    }
    let before = work_scope(&engine.list().await.ok()?, &uid)?;
    let mut projection = engine
        .background_projection(None, crate::approval_broker::now_ms(), None)
        .await;
    let headers = engine.list().await.ok()?;
    let after = work_scope(&headers, &uid)?;
    if !stable_scope(&before, &after, session_id)
        || session.session_id() != session_id
        || engine.execution_identity(None) != identity
        || projection.identity != identity
        || !engine.visible_in_conversation(Some(&work))
    {
        return None;
    }
    scope_projection(&mut projection, &uid, session.is_idle());
    Some(projection)
}

#[derive(Debug, PartialEq, Eq)]
struct WorkScope {
    revision: u64,
    owner_epoch: u64,
    owner: String,
    detached: bool,
    reference_only: bool,
}

fn work_scope(headers: &[crate::subagent::work_store::WorkHeader], uid: &str) -> Option<WorkScope> {
    let header = headers.iter().find(|header| header.work_uid == uid)?;
    Some(WorkScope {
        revision: header.revision,
        owner_epoch: header.owner_epoch,
        owner: header.owner_conversation_id.clone(),
        detached: header.detached,
        reference_only: header.reference_only,
    })
}

fn stable_scope(before: &WorkScope, after: &WorkScope, session_id: &str) -> bool {
    before == after && before.owner == session_id && !before.detached && !before.reference_only
}

/// Derive the display solely from the owned Work's items; the source projection
/// may also contain unscoped agents belonging to another branch.
fn scope_projection(
    projection: &mut crate::projections::BackgroundProjection,
    uid: &str,
    idle: bool,
) {
    use crate::projections::BackgroundKnowledge;
    projection
        .items
        .retain(|item| item.work_uid.as_deref() == Some(uid));
    if !idle {
        projection.can_continue = false;
    }
    let main = if projection.can_continue {
        "可继续聊"
    } else {
        "主对话暂不可继续"
    };
    if projection.knowledge == BackgroundKnowledge::Unknown {
        projection.summary = format!("{main} · 后台状态未知 · 尚未确认");
        return;
    }
    let active = projection
        .items
        .iter()
        .filter(|item| !item.needs_approval)
        .count();
    let waiting = projection
        .items
        .iter()
        .filter(|item| item.needs_approval)
        .count();
    projection.running = Some(active as u32);
    projection.waiting_approval = Some(waiting as u32);
    projection.summary = format!("{main} · {active} 个助手活动中 · {waiting} 个等你确认");
}

async fn fleet_summary(session: &AgentSession, session_id: &str) -> String {
    match fleet_projection(session, session_id).await {
        Some(projection) => format_fleet_projection(&projection),
        None => "当前 Work 助手状态未知；请选择所属 Work 后重新打开 /tasks。".to_owned(),
    }
}

fn format_fleet_projection(projection: &crate::projections::BackgroundProjection) -> String {
    let summary = projection
        .summary
        .replace("没有后台任务", "没有 Fleet 助手")
        .replace("个助手在跑", "个助手活动中");
    let mut lines = vec![format!("当前 Work Fleet：{summary}")];
    for item in &projection.items {
        let state = fleet_item_state(item);
        let id = sanitize_status_text(&item.agent_id);
        lines.push(format!(
            "  {state} · {} · /tasks agent {id}",
            sanitize_status_text(&item.role)
        ));
    }
    lines.join("\n")
}

async fn fleet_agent(session: &AgentSession, id: &str) -> Result<String, String> {
    let session_id = session.session_id();
    let projection = fleet_projection(session, &session_id)
        .await
        .ok_or("当前 Work 助手状态未知；请重新打开 /tasks。")?;
    format_fleet_agent(&projection, id)
}

fn fleet_item_state(item: &crate::projections::BackgroundWorkItem) -> &'static str {
    use crate::fleet::AgentStatus;
    if item.needs_approval {
        return "等你确认";
    }
    match item.status {
        AgentStatus::Queued => "排队中",
        AgentStatus::Running => "运行中",
        AgentStatus::Pausing => "暂停中",
        AgentStatus::Paused => "已暂停",
        AgentStatus::Cancelling => "停止中",
        _ => "已结束",
    }
}

fn format_fleet_agent(
    projection: &crate::projections::BackgroundProjection,
    id: &str,
) -> Result<String, String> {
    if projection.knowledge != crate::projections::BackgroundKnowledge::Known {
        return Err("当前 Work 助手状态未知；请重新打开 /tasks。".into());
    }
    let item = projection
        .items
        .iter()
        .find(|item| item.agent_id == id)
        .ok_or("助手已结束、不可见或会话已变化；请重新打开 /tasks。")?;
    let task = item
        .task_id
        .as_deref()
        .map(sanitize_status_text)
        .unwrap_or_else(|| "未知".to_owned());
    Ok(format!(
        "助手 {} · {} · {}\n任务：{}\n当前工具：{}",
        sanitize_status_text(&item.agent_id),
        sanitize_status_text(&item.role),
        fleet_item_state(item),
        task,
        item.current_tool
            .as_deref()
            .map(sanitize_status_text)
            .unwrap_or_else(|| "未知".to_owned())
    ))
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
    if let Some(id) = args.strip_prefix("agent ") {
        return fleet_agent(session, id.trim()).await;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::AgentStatus;
    use crate::projections::{
        BackgroundKnowledge, BackgroundProjection, BackgroundWorkItem, ExecutionIdentity,
    };

    fn projection() -> BackgroundProjection {
        BackgroundProjection {
            identity: ExecutionIdentity::for_session("owner"),
            observed_at_ms: 100,
            last_confirmed_at_ms: Some(100),
            knowledge: BackgroundKnowledge::Known,
            can_continue: true,
            main_turn_active: false,
            keep_in_list: true,
            running: Some(1),
            waiting_approval: Some(1),
            items: vec![
                item("first", AgentStatus::Paused, false),
                item("second", AgentStatus::Running, true),
            ],
            workflow_runs: vec![],
            summary: "可继续聊 · 1 个助手在跑 · 1 个等你确认".into(),
        }
    }

    fn item(id: &str, status: AgentStatus, needs_approval: bool) -> BackgroundWorkItem {
        BackgroundWorkItem {
            agent_id: id.into(),
            parent_id: None,
            task_id: Some(format!("task-{id}")),
            work_uid: None,
            role: "worker\nunsafe".into(),
            status,
            needs_approval,
            current_tool: None,
            elapsed_ms: 0,
            depth: 1,
        }
    }

    #[test]
    fn task_list_shows_scope_and_distinguishes_pause_and_approval() {
        let projection = projection();
        let text = format_fleet_projection(&projection);
        assert!(text.contains("当前 Work Fleet：可继续聊 · 1 个助手活动中 · 1 个等你确认"));
        assert!(text.contains("已暂停 · worker unsafe · /tasks agent first"));
        assert!(text.contains("等你确认 · worker unsafe · /tasks agent second"));
        assert!(
            format_fleet_agent(&projection, "second")
                .unwrap()
                .contains("任务：task-second")
        );
        assert!(format_fleet_agent(&projection, "missing").is_err());
    }

    #[test]
    fn changed_work_revision_rejects_detach_then_reattach() {
        let before = WorkScope {
            revision: 4,
            owner_epoch: 1,
            owner: "owner".into(),
            detached: false,
            reference_only: false,
        };
        let after = WorkScope {
            revision: 6,
            owner_epoch: 1,
            owner: "owner".into(),
            detached: false,
            reference_only: false,
        };
        assert!(stable_scope(&before, &before, "owner"));
        assert!(!stable_scope(&before, &after, "owner"));
        assert!(!stable_scope(&before, &before, "other"));
    }

    #[test]
    fn work_scope_excludes_agents_from_other_branches_or_without_owner() {
        let mut projection = projection();
        projection.items[0].work_uid = Some("work-a".into());
        projection.items[1].work_uid = None;
        scope_projection(&mut projection, "work-a", true);
        assert_eq!(projection.items.len(), 1);
        assert_eq!(projection.items[0].agent_id, "first");
        assert!(format_fleet_agent(&projection, "second").is_err());
        assert!(format_fleet_projection(&projection).contains("1 个助手活动中 · 0 个等你确认"));
    }

    #[test]
    fn unknown_cannot_open_a_stale_agent() {
        let mut projection = projection();
        projection.knowledge = BackgroundKnowledge::Unknown;
        projection.running = None;
        projection.waiting_approval = None;
        projection.items.clear();
        projection.summary = "可继续聊 · 后台状态未知 · 尚未确认".into();
        let text = format_fleet_projection(&projection);
        assert!(text.contains("后台状态未知"));
        assert!(!text.contains("没有 Fleet 助手"));
        assert!(format_fleet_agent(&projection, "second").is_err());
    }
}
