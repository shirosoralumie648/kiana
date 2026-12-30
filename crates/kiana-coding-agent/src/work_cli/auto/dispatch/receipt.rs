//! A receipt is a projection. Only the existing controller and portfolio
//! determine whether a take started, needs reconciliation or can be retried.
mod storage;
pub(in crate::work_cli::auto) use storage::check_directory;

use super::*;
use kiana_session::personal_home::portfolio::{
    AcceptanceRecord, AttemptRecord, FinalReport, RunReceiptRecorder, TicketRecord, UsageRecord,
    UsageStatus,
};
use storage::{Index, Launch, archive_exists, is_uuid};

const UNAVAILABLE: &str = "无法核对隔离档案中的自动派工回执。";

pub(in crate::work_cli) fn export(dir: &Path, run_id: &str) -> Result<String, String> {
    let index = Index::load(dir)?.ok_or(UNAVAILABLE)?;
    if index.run_id != run_id || !archive_exists(dir, run_id)? {
        return Err(UNAVAILABLE.into());
    }
    RunReceiptRecorder::export(&profile::Profile::root(dir), run_id).map_err(|_| UNAVAILABLE.into())
}

// Called after the controller persists pending_take and before spawn. A busy
// or unclaimed take has no terminal receipt and the next launch overwrites it.
pub(super) fn start(dir: &Path, state: &state::AutoState, position: usize) -> Result<(), String> {
    let mut index = Index::for_state(dir, state)?;
    let ticket = &state.tickets[position];
    index.launch = Some(Launch {
        ticket: ticket.id.clone(),
        attempt: ticket.attempts,
        started_at_ms: state::now_ms(),
    });
    index.save(dir)
}

pub(in crate::work_cli::auto) fn snapshot(
    dir: &Path,
    state: &state::AutoState,
    finished: bool,
) -> Result<String, String> {
    let views = read_views(&profile::Profile::root(dir))?;
    checkpoint(dir, state, &views, finished)
}

// rework() saves the previous receipt and appends the reason in the same
// portfolio transaction. This survives a crash before the controller saves
// its counters. A queued state by itself proves neither a take nor a return.
pub(super) fn returned_run(ticket: &serde_json::Value) -> Option<String> {
    if ticket.get("state")?.as_str()? != "queued" || !ticket.get("receipt")?.is_null() {
        return None;
    }
    let previous = ticket.get("receiptHistory")?.as_array()?.last()?;
    let archived = view_of(previous);
    let note = format!("\n退回原因：{}", reason_for(&archived));
    let objective = ticket.get("objective")?.as_str()?;
    (objective.ends_with(&note) && !archived.run_id.is_empty()).then_some(archived.run_id)
}

pub(super) fn checkpoint(
    dir: &Path,
    state: &state::AutoState,
    views: &[(String, View)],
    finished: bool,
) -> Result<String, String> {
    let root = profile::Profile::root(dir);
    let mut index = Index::for_state(dir, state)?;
    let mut attempts = Vec::new();
    let mut checks = Vec::new();
    let mut prior_report = None;
    if archive_exists(dir, &index.run_id)? {
        let previous = RunReceiptRecorder::read(&root, &index.run_id).map_err(|_| UNAVAILABLE)?;
        attempts = previous.attempts;
        checks = previous.acceptance;
        prior_report = previous.final_report;
    } else if index.published {
        return Err(UNAVAILABLE.into());
    }
    if let Some(launch) = &index.launch
        && let Some(ticket) = state.tickets.iter().find(|t| t.id == launch.ticket)
        && let Some(view) = view_of_id(views, &launch.ticket)
    {
        observe(launch, ticket, view, &mut attempts, &mut checks);
        if ticket.state == "queued"
            && ticket.attempts == launch.attempt
            && let Some(returned_run) = view.returned_run.as_deref()
            && attempts.iter().any(|row| {
                row.ticket_id == ticket.id
                    && row.attempt == launch.attempt
                    && row.run_id.as_deref() == Some(returned_run)
            })
        {
            for check in checks.iter_mut().filter(|row| {
                row.ticket_id == ticket.id
                    && row.attempt == launch.attempt
                    && row.verdict != "passed"
            }) {
                check.returned = true;
                check.return_reason = Some(format!(
                    "验收未通过：{}（{}）",
                    family_label(&check.family),
                    status_label(&check.verdict)
                ));
            }
        }
    }
    let mut recorder =
        RunReceiptRecorder::new(&index.run_id, "[work auto 目标已隐藏，不能用于原文评分]")?;
    for ticket in &state.tickets {
        if !is_uuid(&ticket.id) || !ticket.after.iter().all(|id| is_uuid(id)) {
            return Err(UNAVAILABLE.into());
        }
        recorder.add_ticket(TicketRecord {
            id: ticket.id.clone(),
            objective: format!("工单 {}（正文已隐藏，不能用于原文评分）", ticket.id),
            acceptance_criteria: ticket
                .acceptance
                .iter()
                .enumerate()
                .map(|(n, criterion)| public_criterion(n, criterion))
                .collect(),
            after: ticket.after.clone(),
            delivery: None,
            changes: Vec::new(),
        });
    }
    for attempt in attempts {
        recorder.attempt(attempt);
    }
    for check in checks {
        recorder.acceptance(check);
    }
    if finished {
        let phase = match state.phase.as_str() {
            "completed" => "工单验收完成",
            "limit" => "达到上限",
            "planned" => "拆单结束",
            _ => "已停止",
        };
        let accepted = state
            .tickets
            .iter()
            .filter(|t| t.state == "accepted")
            .count();
        recorder.final_report(FinalReport {
            text: format!("{phase}。共 {} 张工单，已通过 {accepted} 张。控制器摘要，不能用于原文评分。历史、退回记录及用量可能不完整。", state.tickets.len()),
            conclusions: Vec::new(),
        });
    } else if state.exit_code.is_some()
        && let Some(report) = prior_report
    {
        recorder.final_report(report);
    }
    recorder.write(&root).map_err(|_| UNAVAILABLE)?;
    if !index.published {
        index.published = true;
        index.save(dir)?;
    }
    Ok(index.run_id)
}

// Criteria can embed scripts, filenames and expected file contents. Preserve
// the operation and ordinal, never the argument supplied by a user or model.
fn public_criterion(n: usize, criterion: &str) -> String {
    let ordinal = n + 1;
    let text = criterion.trim();
    if text == "run_answered:non_empty" {
        return format!("{text}（第 {ordinal} 项）");
    }
    if let Some((kind, argument)) = text.split_once(':')
        && !argument.trim().is_empty()
        && matches!(
            kind.to_ascii_lowercase().as_str(),
            "file" | "file_written" | "tests_passed"
        )
    {
        return format!("{kind}:[第 {ordinal} 项参数已隐藏]");
    }
    format!("[第 {ordinal} 项正文已隐藏]")
}

fn observe(
    launch: &Launch,
    ticket: &state::TicketState,
    view: &View,
    attempts: &mut Vec<AttemptRecord>,
    checks: &mut Vec<AcceptanceRecord>,
) {
    let observed_at = state::now_ms();
    if ticket.attempts != launch.attempt
        || ticket.state != view.state
        || !matches!(view.state.as_str(), "accepted" | "needs_review" | "failed")
        || view.work_id <= 0
        || !view.run_id.strip_prefix("run-").is_some_and(is_uuid)
        || launch.started_at_ms > observed_at
        || attempts.iter().any(|a| {
            a.ticket_id == ticket.id
                && (a.attempt == launch.attempt
                    || a.run_id.as_deref() == Some(view.run_id.as_str()))
        })
    {
        return;
    }
    attempts.push(AttemptRecord {
        ticket_id: ticket.id.clone(),
        attempt: launch.attempt,
        work_id: Some(view.work_id),
        run_id: Some(view.run_id.clone()),
        executor: "unknown".into(),
        model: "unknown".into(),
        strength: None,
        started_at_ms: launch.started_at_ms,
        finished_at_ms: observed_at,
        terminal: view.state.clone(),
        stop_reason: (!view.stop_reason.is_empty()).then(|| view.stop_reason.clone()),
        usage: UsageRecord {
            // Preparation failures also publish WorkUsage::default().
            // The projection cannot distinguish these zeros from measurements.
            total_tokens: view.worker_tokens.filter(|count| *count > 0),
            tool_calls: view.tool_calls.filter(|count| *count > 0),
            ..Default::default()
        },
        usage_status: UsageStatus::Unknown, // normalized by RunReceiptRecorder
    });
    if ticket.acceptance.len() != view.checks.len() {
        return;
    }
    for (n, result) in view.checks.iter().enumerate() {
        checks.push(AcceptanceRecord {
            ticket_id: ticket.id.clone(),
            attempt: launch.attempt,
            criterion: public_criterion(n, &ticket.acceptance[n]),
            family: result.family.clone(),
            checked: result.status != "unverified",
            holds: result.status == "passed",
            detail: "来自工单回执 checkResults，未附原始证据。".into(),
            evidence: Vec::new(),
            judged_by: "unknown".into(),
            verdict: result.status.clone(),
            returned: false,
            return_reason: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_arguments_without_inventing_a_test_command() {
        assert_eq!(
            public_criterion(0, "tests_passed:private"),
            "tests_passed:[第 1 项参数已隐藏]"
        );
        assert_eq!(
            public_criterion(1, "run tests_passed:private"),
            "[第 2 项正文已隐藏]"
        );
        assert_eq!(public_criterion(2, "tests_passed:"), "[第 3 项正文已隐藏]");
    }

    #[test]
    fn capture_only_claimed_terminal_takes_and_preserve_returns_on_resume() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let mut state = state::AutoState {
            tickets: vec![state::TicketState {
                id: id.clone(),
                state: "queued".into(),
                acceptance: vec!["file:private.txt exists".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let run_id = checkpoint(&dir, &state, &[], false).unwrap();
        let mut views = vec![(
            id,
            View {
                work_id: 1,
                state: "failed".into(),
                run_id: format!("run-{}", uuid::Uuid::new_v4()),
                worker_tokens: Some(13),
                checks: vec![CheckView {
                    family: "file_exists".into(),
                    status: "failed".into(),
                }],
                ..Default::default()
            },
        )];
        state.tickets[0].attempts = 1;
        start(&dir, &state, 0).unwrap();
        state.tickets[0].state = "running".into();
        checkpoint(&dir, &state, &views, false).unwrap();
        let read = || RunReceiptRecorder::read(&profile::Profile::root(&dir), &run_id).unwrap();
        assert!(read().attempts.is_empty());
        state.tickets[0].state = "failed".into();
        checkpoint(&dir, &state, &views, false).unwrap();
        checkpoint(&dir, &state, &views, false).unwrap();
        assert_eq!(read().attempts.len(), 1);
        state.tickets[0].state = "queued".into();
        views[0].1.state = "queued".into();
        checkpoint(&dir, &state, &views, false).unwrap();
        assert!(!read().acceptance[0].returned);
        // The controller died after portfolio rework, before saving reworks.
        let archived = serde_json::json!({
            "state":"queued", "receipt":null,
            "objective":"private\n退回原因：验收未通过：文件存在（未通过）",
            "receiptHistory":[{"receipt":{
                "runId": views[0].1.run_id,
                "progress":{"checkResults":[{"family":"file_exists","status":"failed"}]}
            }}]
        });
        views[0].1.returned_run = returned_run(&archived);
        checkpoint(&dir, &state, &views, false).unwrap();
        assert!(read().acceptance[0].returned);
        state.tickets[0].attempts = 2;
        start(&dir, &state, 0).unwrap();
        state.tickets[0].state = "accepted".into();
        views[0].1.state = "accepted".into();
        views[0].1.run_id = format!("run-{}", uuid::Uuid::new_v4());
        views[0].1.checks[0].status = "passed".into();
        views[0].1.worker_tokens = Some(0);
        views[0].1.tool_calls = Some(0);
        assert_eq!(checkpoint(&dir, &state, &views, true).unwrap(), run_id);
        let receipt = read();
        assert_eq!(receipt.attempts.len(), 2);
        assert_eq!(receipt.attempts[0].usage.total_tokens, Some(13));
        assert_eq!(receipt.attempts[1].usage.cost_usd, None);
        assert_eq!(receipt.attempts[1].usage_status, UsageStatus::Unknown);
        assert_eq!(receipt.attempts[1].usage.total_tokens, None);
        assert_eq!(receipt.attempts[1].usage.tool_calls, None);
        assert_eq!(receipt.totals.usage_status, UsageStatus::Incomplete);
        assert_eq!(receipt.totals.cost_usd, None);
        assert!(receipt.acceptance[0].returned);
        assert!(!receipt.acceptance[1].returned);
        assert!(receipt.selection.is_empty());
        let raw = export(&dir, &run_id).unwrap();
        assert!(!raw.contains("private"));
        RunReceiptRecorder::verify(&raw).unwrap();
    }
}
