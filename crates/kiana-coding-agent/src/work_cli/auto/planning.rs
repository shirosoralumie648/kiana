//! Planning step: one desk turn turns the goal into queued handoffs.

use super::*;
use crate::work_cli::batch;

pub(super) async fn plan(
    options: &args::Options,
    profile: &profile::Profile,
    remaining: Duration,
    output: &Output,
) -> Result<(Vec<state::TicketState>, u64), String> {
    let prompt = planning_prompt(&options.goal);
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let log = options.state_dir.join("logs").join("planning.log");
    let mut command = profile.command(&exe, &options.project, options.offline, options.no_config);
    command.args([
        "work",
        "desk",
        "-p",
        &prompt,
        "--permission-mode",
        "workspace",
        "--tools",
        "+task",
    ]);
    let result = batch::run_logged(command, &log, Some(output), Some(remaining))
        .await
        .map_err(|error| error.to_string())?;
    if !result.success {
        return Err(format!(
            "planning failed (exit {:?}): {}",
            result.code,
            tail(&result.stderr)
        ));
    }
    let tickets = read_plan(&profile.root)?;
    Ok((tickets, result.elapsed_ms))
}

fn read_plan(root: &Path) -> Result<Vec<state::TicketState>, String> {
    let snapshot = kiana_session::personal_home::portfolio::inspect_filtered(root, Some(ALIAS))?;
    let tickets = snapshot
        .get("tickets")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows: Vec<(u64, state::TicketState)> = tickets
        .iter()
        .map(|ticket| {
            let created = ticket
                .get("createdAtMs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let row = state::TicketState {
                id: string(ticket, "id"),
                objective: string(ticket, "objective"),
                acceptance: strings(ticket, "acceptanceCriteria"),
                after: strings(ticket, "after"),
                state: string(ticket, "state"),
                ..state::TicketState::default()
            };
            (created, row)
        })
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.id.cmp(&right.1.id)));
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

fn string(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn strings(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn tail(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .chars()
        .take(500)
        .collect()
}

fn planning_prompt(goal: &str) -> String {
    // The desk records this message as a quote on every ticket. Describe
    // planner fields positively, on separate lines from the unmodified goal:
    // prohibitions in the quote become binding delivery requirements.
    format!(
        "管家用 dispatch_project 把目标拆成独立验收的工单并排队。每张单只填写以下字段：\n\
         1. project 固定为 work-auto，objective 写一件事，deliverable 写交付形式，out_of_scope 列出范围外的工作（可为空数组）。\n\
         2. acceptanceCriteria 给 1 到 8 条自动检查，如 file:<相对路径> exists、file:<相对路径> non-empty、file:<相对路径> json-valid。\n\
         3. 仅有依赖时填写 after，引用 dispatch_project 返回的前置工单的 36 位编号。其余字段全部省略。\n\
         管家排完所有单后用一两句话总结并停止。执行工作由接单助手负责。\n\n\
         用户目标：\n{goal}"
    )
}
