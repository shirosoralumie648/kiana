//! Dispatch loop: reconcile a running handoff, send a failed one back with
//! its reason, and take the next ready handoff until the goal or a limit.

pub(in crate::work_cli) mod receipt;

use super::*;
use crate::work_cli::batch;
use std::time::{Duration, Instant};

/// Called under the worker lease, so a delayed child cannot pass its token
/// check while recovery revokes its authorization.
pub(super) fn prepare_resume(
    options: &args::Options,
    root: &Path,
    state_dir: &Path,
    state: &mut state::AutoState,
) -> Result<(), String> {
    if state.version == 1 {
        // The legacy controller wrote the attempt before launch. A newer
        // portfolio projection, even a terminal one, cannot prove that the
        // old child has released its writer lease.
        let unknown_launch = state.tickets.iter().any(|ticket| {
            !ticket.exhausted
                && (ticket.state == "running"
                    || ticket.state == "queued" && ticket.attempts > ticket.reworks)
        });
        if unknown_launch && !options.confirm_legacy_workers_stopped {
            return Err(
                "An older work auto take may still be active. Verify all processes from that run have exited, then rerun with --confirm-legacy-workers-stopped."
                    .into(),
            );
        }
        sync(state, &read_views(root)?);
        state.version = STATE_VERSION;
        return state::save(state_dir, state);
    }
    let Some(pending) = state.pending_take.take() else {
        return Ok(());
    };
    let views = read_views(root)?;
    let view = view_of_id(&views, &pending.ticket)
        .ok_or("Cannot recover the pending take: its handoff is missing.")?;
    let ticket = state
        .tickets
        .iter_mut()
        .find(|ticket| ticket.id == pending.ticket)
        .ok_or("Cannot recover the pending take: its handoff is absent from auto state.")?;
    if view.state == "queued" {
        ticket.attempts = ticket.attempts.saturating_sub(1);
    }
    sync(state, &views);
    state::save(state_dir, state)
}

pub(super) async fn run(
    options: &args::Options,
    profile: &profile::Profile,
    root: &Path,
    boundary: &permissions::Boundary,
    state_dir: &Path,
    state: &mut state::AutoState,
    output: &Output,
) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut busy_since = None;
    loop {
        let views = read_views(root)?;
        sync_for_reconciliation(state, &views);
        state.cost_usd = state::scan_cost(&profile.sessions);
        state::save(state_dir, state)?;

        receipt::checkpoint(state_dir, state, &views, false)?;

        if state
            .tickets
            .iter()
            .all(|ticket| ticket.state == "accepted")
        {
            return super::finish(options, state, state_dir, output, 0, "completed");
        }
        if state.limit_reached || state::over_limit(state) {
            state.limit_reached = true;
            return super::finish(options, state, state_dir, output, 3, "limit");
        }
        let step_started = Instant::now();
        let outcome = if let Some(index) = state
            .tickets
            .iter()
            .position(|ticket| ticket.state == "running" && !ticket.exhausted)
        {
            reconcile(options, profile, &exe, state_dir, state, index, output).await?
        } else if rework_unresolved(root, state, &views)? {
            DispatchOutcome::Advanced
        } else if let Some(index) = next_ready(state, &views) {
            take(
                options,
                profile,
                &exe,
                TakeScope {
                    root,
                    boundary,
                    state_dir,
                },
                state,
                index,
                output,
            )
            .await?
        } else {
            return super::finish(options, state, state_dir, output, 1, "stopped");
        };
        match outcome {
            DispatchOutcome::Advanced => busy_since = None,
            DispatchOutcome::Busy => {
                let started = busy_since.get_or_insert(step_started);
                let wait = remaining(state)
                    .min(Duration::from_secs(2))
                    .saturating_sub(started.elapsed());
                if wait.is_zero() {
                    return Err(
                        "Work Home is busy. Run the same work auto command after its writer exits."
                            .into(),
                    );
                }
                let started_waiting = Instant::now();
                tokio::time::sleep(wait.min(Duration::from_millis(250))).await;
                state.elapsed_ms += started_waiting.elapsed().as_millis() as u64;
                state::save(state_dir, state)?;
            }
        }
    }
}

enum DispatchOutcome {
    Advanced,
    Busy,
}

#[derive(Clone, Debug, Default)]
struct View {
    state: String,
    outdated: bool,
    waiting_for: Vec<String>,
    work_id: i64,
    run_id: String,
    stop_reason: String,
    reason_code: String,
    checks: Vec<CheckView>,
    worker_tokens: Option<u64>,
    tool_calls: Option<u64>,
    returned_run: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct CheckView {
    family: String,
    status: String,
}

fn read_views(root: &Path) -> Result<Vec<(String, View)>, String> {
    let snapshot = kiana_session::personal_home::portfolio::inspect_filtered(root, Some(ALIAS))?;
    let tickets = snapshot
        .get("tickets")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(tickets
        .iter()
        .map(|ticket| (text(ticket, "id"), view_of(ticket)))
        .collect())
}

fn view_of(ticket: &serde_json::Value) -> View {
    let receipt = ticket.get("receipt");
    let progress = receipt.and_then(|value| value.get("progress"));
    let checks = progress
        .and_then(|value| value.get("checkResults"))
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| CheckView {
                    family: text(item, "family"),
                    status: text(item, "status"),
                })
                .collect()
        })
        .unwrap_or_default();
    View {
        state: text(ticket, "state"),
        outdated: ticket
            .get("outdated")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        waiting_for: list(ticket, "waitingFor"),
        work_id: receipt
            .and_then(|value| value.get("workId"))
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
        run_id: receipt
            .and_then(|value| value.get("runId"))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned(),
        stop_reason: progress
            .and_then(|value| value.get("stopReason"))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned(),
        reason_code: progress
            .and_then(|value| value.get("reasonCode"))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned(),
        worker_tokens: progress.and_then(|p| p.get("workerTokens")?.as_u64()),
        tool_calls: progress.and_then(|p| p.get("toolCalls")?.as_u64()),
        returned_run: receipt::returned_run(ticket),
        checks,
    }
}

fn text(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn list(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn view_of_id<'a>(views: &'a [(String, View)], id: &str) -> Option<&'a View> {
    views
        .iter()
        .find(|(ticket, _)| ticket == id)
        .map(|(_, view)| view)
}

fn sync(state: &mut state::AutoState, views: &[(String, View)]) {
    for ticket in &mut state.tickets {
        let Some((_, view)) = views.iter().find(|(id, _)| *id == ticket.id) else {
            continue;
        };
        ticket.state = view.state.clone();
        if view.work_id > 0 {
            ticket.work_id = view.work_id;
        }
        if !view.run_id.is_empty() {
            ticket.run_id = view.run_id.clone();
        }
    }
}

// A worker can publish any terminal state before dropping its session lease.
// Preserve a previously running ticket until reconciliation has acquired it.
fn sync_for_reconciliation(state: &mut state::AutoState, views: &[(String, View)]) {
    let running: Vec<String> = state
        .tickets
        .iter()
        .filter(|ticket| ticket.state == "running" && !ticket.exhausted)
        .map(|ticket| ticket.id.clone())
        .collect();
    sync(state, views);
    for ticket in &mut state.tickets {
        if running.contains(&ticket.id) {
            ticket.state = "running".into();
        }
    }
}

fn next_ready(state: &state::AutoState, views: &[(String, View)]) -> Option<usize> {
    state
        .tickets
        .iter()
        .enumerate()
        .find_map(|(index, ticket)| {
            if ticket.exhausted || ticket.state != "queued" {
                return None;
            }
            let view = view_of_id(views, &ticket.id)?;
            if view.outdated || !view.waiting_for.is_empty() {
                return None;
            }
            Some(index)
        })
}

fn rework_unresolved(
    root: &Path,
    state: &mut state::AutoState,
    views: &[(String, View)],
) -> Result<bool, String> {
    let mut changed = false;
    for index in 0..state.tickets.len() {
        let ticket = &state.tickets[index];
        if ticket.exhausted || !matches!(ticket.state.as_str(), "needs_review" | "failed") {
            continue;
        }
        let Some(view) = view_of_id(views, &ticket.id) else {
            continue;
        };
        if view.outdated {
            let ticket = &mut state.tickets[index];
            ticket.exhausted = true;
            ticket.failure_reason = "前置单或项目已变化，这张单作废".into();
            changed = true;
            continue;
        }
        if view.stop_reason == "permission_denied" {
            let ticket = &mut state.tickets[index];
            ticket.exhausted = true;
            ticket.failure_reason = "执行者要运行没有声明的命令，已拒绝".into();
            if !ticket
                .not_done
                .iter()
                .any(|item| item.contains("没有声明的命令"))
            {
                ticket
                    .not_done
                    .push("执行者要运行没有声明的命令，已拒绝".into());
            }
            changed = true;
            continue;
        }
        let reason = reason_for(view);
        let max_rework = state.max_rework;
        let ticket = &mut state.tickets[index];
        if ticket.reworks < max_rework {
            kiana_session::personal_home::portfolio::rework(root, &ticket.id, &reason)?;
            ticket.reworks += 1;
            ticket.return_reasons.push(reason);
            ticket.state = "queued".into();
        } else {
            ticket.exhausted = true;
            ticket.failure_reason = format!("退回 {max_rework} 次仍不合格：{reason}");
        }
        changed = true;
    }
    Ok(changed)
}

fn reason_for(view: &View) -> String {
    let failed: Vec<String> = view
        .checks
        .iter()
        .filter(|check| check.status != "passed")
        .map(|check| {
            format!(
                "{}（{}）",
                family_label(&check.family),
                status_label(&check.status)
            )
        })
        .collect();
    if !failed.is_empty() {
        return format!("验收未通过：{}", failed.join("；"));
    }
    if !view.stop_reason.is_empty() {
        return format!("执行者中止：{}", view.stop_reason);
    }
    if !view.reason_code.is_empty() {
        return format!("执行者报告：{}", view.reason_code);
    }
    "验收未通过".into()
}

fn family_label(family: &str) -> String {
    match family {
        "file_exists" => "文件存在".into(),
        "file_non_empty" => "文件非空".into(),
        "file_json_valid" => "JSON 格式".into(),
        "file_json_exact" => "JSON 内容精确匹配".into(),
        "file_csv_columns" => "CSV 列名".into(),
        "file_written" => "文件写入".into(),
        "tests_passed" => "测试命令".into(),
        "run_answered" => "执行并回答".into(),
        "undecidable" => "人工核对".into(),
        other => other.to_owned(),
    }
}

fn status_label(status: &str) -> String {
    match status {
        "passed" => "通过".into(),
        "failed" => "未通过".into(),
        "unverified" => "尚未验证".into(),
        other => other.to_owned(),
    }
}

fn remaining(state: &state::AutoState) -> Duration {
    Duration::from_millis(state.max_time_ms.saturating_sub(state.elapsed_ms).max(1))
}

struct TakeScope<'a> {
    root: &'a Path,
    boundary: &'a permissions::Boundary,
    state_dir: &'a Path,
}

async fn take(
    options: &args::Options,
    profile: &profile::Profile,
    exe: &Path,
    scope: TakeScope<'_>,
    state: &mut state::AutoState,
    index: usize,
    output: &Output,
) -> Result<DispatchOutcome, String> {
    let TakeScope {
        root,
        boundary,
        state_dir,
    } = scope;
    let id = state.tickets[index].id.clone();
    kiana_session::personal_home::portfolio::apply_boundary(root, &id, &boundary.text)?;
    let _parent = worker::parent(state_dir)?;
    let token = uuid::Uuid::new_v4().to_string();
    state.pending_take = Some(state::PendingTake {
        ticket: id.clone(),
        token: token.clone(),
    });
    state.tickets[index].attempts += 1;
    state::save(state_dir, state)?;
    receipt::start(state_dir, state, index)?;
    let attempt = state.tickets[index].attempts;
    let log = state_dir
        .join("logs")
        .join(format!("take-{}-{attempt}.log", short_id(&id)));
    let mut command = profile.command(exe, &options.project, options.offline, options.no_config);
    command
        .arg(worker::ARG)
        .arg(state_dir)
        .arg(token)
        .args(["work", "take"])
        .arg(&id);
    command.args(["--tools", "+task"]);
    command.args(boundary.permission_args());
    let result = batch::run_logged(command, &log, Some(output), Some(remaining(state)))
        .await
        .map_err(|error| error.to_string())?;
    state.elapsed_ms += result.elapsed_ms;
    state.tickets[index].elapsed_ms += result.elapsed_ms;
    if result.code == Some(super::WORK_HOME_BUSY) {
        // The child could not open its worker or PM Home lease. It never claimed.
        state.pending_take = None;
        state.tickets[index].attempts -= 1;
        state::save(state_dir, state)?;
        return Ok(DispatchOutcome::Busy);
    }
    state.tickets[index].log = log.to_string_lossy().into_owned();

    for line in result.stderr.lines() {
        let Some(command) = line.trim().strip_prefix("Command: ") else {
            continue;
        };
        let command = command.trim().to_owned();
        if command.is_empty() || state.tickets[index].rejected_commands.contains(&command) {
            continue;
        }
        state.tickets[index].rejected_commands.push(command.clone());
        state.tickets[index]
            .not_done
            .push(format!("未声明的命令：{command}"));
    }
    let views = read_views(root)?;
    sync(state, &views);
    let ticket = &mut state.tickets[index];
    state.pending_take = None;
    if ticket.state == "queued" {
        ticket.exhausted = true;
        ticket.failure_reason = if result.timed_out {
            "单张派工超时".into()
        } else {
            format!("派工没有认领这张单：{}", last_line(&result.stderr))
        };
        ticket.not_done.push("派工没有认领这张单".into());
    }
    state::save(state_dir, state)?;
    Ok(DispatchOutcome::Advanced)
}

async fn reconcile(
    options: &args::Options,
    profile: &profile::Profile,
    exe: &Path,
    state_dir: &Path,
    state: &mut state::AutoState,
    index: usize,
    output: &Output,
) -> Result<DispatchOutcome, String> {
    let id = state.tickets[index].id.clone();
    let log = state_dir
        .join("logs")
        .join(format!("reconcile-{}.log", short_id(&id)));
    loop {
        let mut command =
            profile.command(exe, &options.project, options.offline, options.no_config);
        command.args(["work", "reconcile"]).arg(&id);
        let result = batch::run_logged(command, &log, None, Some(remaining(state)))
            .await
            .map_err(|error| error.to_string())?;
        let ticket = &mut state.tickets[index];
        ticket.log = log.to_string_lossy().into_owned();
        ticket.elapsed_ms += result.elapsed_ms;
        state.elapsed_ms += result.elapsed_ms;
        state.cost_usd = state::scan_cost(&profile.sessions);
        if result.timed_out || state::over_limit(state) {
            state.limit_reached = true;
            state::save(state_dir, state)?;
            return Ok(DispatchOutcome::Advanced);
        }
        if result.code == Some(super::RECONCILE_BUSY) {
            // Only reattempt reconciliation. The existing writer remains
            // authoritative until the OS releases its lease.
            let started = std::time::Instant::now();
            tokio::time::sleep(remaining(state).min(Duration::from_millis(500))).await;
            let waited = started.elapsed().as_millis() as u64;
            state.elapsed_ms = state.elapsed_ms.saturating_add(waited);
            state.tickets[index].elapsed_ms =
                state.tickets[index].elapsed_ms.saturating_add(waited);
            state::save(state_dir, state)?;
            if state::over_limit(state) {
                state.limit_reached = true;
                state::save(state_dir, state)?;
                return Ok(DispatchOutcome::Advanced);
            }
            continue;
        }
        if result.success {
            sync(state, &read_views(&profile.root)?);
        } else {
            output.write_line_stderr(&result.stderr);
            let ticket = &mut state.tickets[index];
            ticket.exhausted = true;
            ticket.failure_reason = format!("对账失败：{}", last_line(&result.stderr));
            ticket.not_done.push("对账失败，未能确认结果".into());
        }
        state::save(state_dir, state)?;
        return Ok(DispatchOutcome::Advanced);
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect()
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_states_wait_for_reconciliation_when_writer_was_running() {
        for published in ["accepted", "failed", "needs_review", "queued"] {
            let mut state = state::AutoState {
                tickets: vec![state::TicketState {
                    id: "ticket".into(),
                    state: "running".into(),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let views = vec![(
                "ticket".into(),
                View {
                    state: published.into(),
                    ..Default::default()
                },
            )];
            sync_for_reconciliation(&mut state, &views);
            assert_eq!(state.tickets[0].state, "running", "published {published}");
            sync(&mut state, &views);
            assert_eq!(state.tickets[0].state, published);
        }
    }
}
