//! 将 Worker 的真实终态、验收和独立验证压缩成 PM 可消费的回执。

use super::*;

pub(super) async fn append_verification(
    session: &AgentSession,
    work_id: WorkId,
    run_id: &RunId,
    report: &mut TaskOutcome,
) {
    match Box::pin(session.verify_work_run(work_id, run_id)).await {
        Ok(decision) => {
            report.content.push_str(&format!(
                "\nIndependent host verification: {}. {}",
                decision.verdict.as_str(),
                decision.reasons.join(" ")
            ));
            report.details["verification"] = json!({
                "runId": decision.run_id,
                "verdict": decision.verdict,
                "workspaceRevision": decision.workspace_revision,
                "criteriaHash": decision.criteria_hash,
                "evidenceVerified": decision.evidence_verified,
                "evidenceMismatches": decision.evidence_mismatches,
                "evidenceUnverifiable": decision.evidence_unverifiable,
                "reasons": decision.reasons,
            });
            if !decision.prohibitions.is_empty() {
                report.details["verification"]["prohibitions"] = json!(decision.prohibitions);
            }
            report.is_error |= decision.verdict != crate::subagent::WorkVerdict::Accepted;
        }
        Err(error) => {
            report
                .content
                .push_str(&format!("\nVerification pending: {error}"));
            report.details["verificationError"] = json!(error);
            report.is_error = true;
        }
    }
}

pub(super) fn foreground_task_outcome(
    session: &AgentSession,
    request: TaskRequest,
    agent: String,
    parent_turn_id: String,
    persisted: bool,
    engagement: Value,
    outcome: crate::subagent::WorkRunOutcome,
) -> (TaskOutcome, Option<String>) {
    let degradation_reason =
        crate::work_d0::routing_types::DegradationReason::DefaultSerial.as_str();
    let spawn_entry = session.with_session_manager_mut(|manager| {
        crate::subagent::record_spawn_in_parent(manager, &outcome.outcome.link)
            .map_err(|error| error.to_string())
    });

    let final_text = outcome
        .outcome
        .messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
        .and_then(|message| crate::subagent::runner::assistant_text(Some(message)))
        .unwrap_or_default();
    let completed =
        outcome.result.execution == Some(crate::subagent::WorkExecutionEvidence::Completed);
    let pending = completed
        && outcome.result.acceptance.as_ref().is_some_and(|check| {
            check.report.status == crate::acceptance::AcceptanceStatus::Unverified
        });
    let (is_error, mut terminal_text) = describe_terminal(&outcome.result.terminal);
    if is_error && pending {
        terminal_text = "助手已执行完，仍有检查项待核对，需看独立验收结果。".into();
    }
    let reply = final_reply(&request, &outcome, &final_text, !is_error || completed);
    let mut content = if final_text.trim().is_empty() && !terminal_text.is_empty() {
        terminal_text
    } else if final_text.trim().is_empty() {
        format!(
            "task {} {} (agent `{agent}`, work {})",
            outcome.result.work_id.0,
            outcome.result.terminal.status(),
            outcome.result.work_id.0
        )
    } else if terminal_text.is_empty() {
        final_text
    } else {
        format!("{terminal_text}\n\n{final_text}")
    };

    if let Some(isolation) = &outcome.result.isolation {
        content.push_str(&crate::subagent::isolation::handoff::isolation_outcome_notice(isolation));
    }
    if let Some(acceptance) = &outcome.result.acceptance {
        for leaf in acceptance
            .report
            .leaves
            .iter()
            .filter(|leaf| !leaf.holds)
            .take(8)
        {
            content.push_str(&format!(
                "\n{} check {:?}: {}",
                if leaf.checked { "Failed" } else { "Unverified" },
                leaf.criterion,
                leaf.detail
            ));
        }
    }
    if is_error && !pending {
        content.push_str("\n\n结果不完整：可以自己接着做，或者缩小范围后重新派一次。");
    }
    let details = json!({
        "workId": outcome.result.work_id.0,
        "runId": outcome.result.run_id.as_ref().map(|run| run.0.clone()),
        "generation": 1,
        "degradationReason": degradation_reason,
        "status": outcome.result.terminal.status(),
        "terminal": outcome.result.terminal,
        "agent": agent,
        "description": request.description,
        "parentTurnId": parent_turn_id,
        "sessionFile": outcome.result.session_file,
        "acceptance": outcome.result.acceptance,
        "isolation": outcome.result.isolation,
        "acceptanceCriteria": request.acceptance_criteria,
        "persisted": persisted && outcome.store_error.is_none(),
        "engagement": engagement,
        "storeError": outcome.store_error,
        "spawnEntry": match &spawn_entry {
            Ok(_) => Value::Bool(true),
            Err(error) => Value::String(error.clone()),
        },
    });
    (
        TaskOutcome {
            content,
            details,
            is_error,
        },
        reply,
    )
}

fn final_reply(
    request: &TaskRequest,
    outcome: &crate::subagent::WorkRunOutcome,
    final_text: &str,
    complete: bool,
) -> Option<String> {
    // Do not reuse an intermediate answer when the last message was a tool
    // call, a cancellation or a truncated response. Only keep visible text.
    // Assignment::authorize permits final submission only for the Project PM.
    (request.final_submission
        // A completed worker can fail host acceptance. This does not turn
        // its final answer into an interrupted message or a positive verdict.
        && complete
        && !final_text.trim().is_empty()
        && outcome
            .outcome
            .messages
            .last()
            .and_then(|m| m.as_assistant())
            .is_some_and(|m| {
                m.stop_reason == kiana_ai::types::StopReason::Stop
                    && !m
                        .content
                        .iter()
                        .any(|b| matches!(b, kiana_ai::types::AssistantContentBlock::ToolCall(_)))
            }))
    .then(|| final_text.to_owned())
}

/// 终态 → (是否失败, 前缀文本)。成功终态的前缀为空，由最终助手文本承担内容。
fn describe_terminal(terminal: &WorkTerminal) -> (bool, String) {
    match terminal {
        WorkTerminal::Success { .. } => (false, String::new()),
        WorkTerminal::Failed { error, stop_reason } => {
            let stop = stop_reason
                .as_deref()
                .map(|reason| format!(" (stop reason: {reason})"))
                .unwrap_or_default();
            (true, format!("task failed: {error}{stop}"))
        }
        WorkTerminal::Cancelled { reason } => (
            true,
            format!(
                "task cancelled{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::TimedOut { reason } => (
            true,
            format!(
                "task timed out{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::Suspended { reason } => (true, format!("task suspended: {reason}")),
        WorkTerminal::Skipped { reason } => (true, format!("task skipped: {reason}")),
    }
}

/// Publish a bounded result only after independent verification has finished.
/// A missing receipt must never trigger another attempt after execution.
pub(super) fn append_package_result(
    session: &AgentSession,
    report: &mut TaskOutcome,
    mut receipt: Value,
    worker_status: &str,
) {
    if receipt["role"] != "project_pm" {
        report.details["subPm"] = receipt;
        report.details["engagement"]["executionPath"] = json!("sub_pm_then_worker");
        report
            .content
            .push_str("\nSub-PM package executed by the pre-authorized worker.");
        return;
    }
    report.details["engagement"]["executionPath"] = json!("project_pm_then_worker");
    let checks = report.details["acceptance"]["report"]["status"]
        .as_str()
        .unwrap_or("missing");
    let requested = receipt["verificationRequested"].as_bool().unwrap_or(false);
    let verification = report.details["verification"]["verdict"]
        .as_str()
        .unwrap_or(if requested {
            "unverified"
        } else {
            "not_requested"
        });
    let passed = report.details["persisted"] == true
        && receipt["runId"] == report.details["runId"]
        && worker_status == "success"
        && checks == "passed"
        && (!requested || verification == "accepted");
    receipt["action"] = json!("worker_result");
    receipt["workerStatus"] = json!(worker_status);
    receipt["acceptanceStatus"] = json!(checks);
    receipt["verificationStatus"] = json!(verification);
    receipt["workerSucceeded"] = json!(passed);
    report.content.push_str(&format!(
        "\nProject PM phase {} · Worker {worker_status} · checks {checks} · verification {verification}.",
        receipt["phase"]
    ));
    if let Err(error) = session.append_work_control(
        receipt["owner"].as_str().unwrap_or_default(),
        PROJECT_ENTRY,
        receipt.clone(),
    ) {
        session.record_continuity_diagnostic(format!("Cannot record Project PM result: {error}"));
        report.details["receiptError"] = json!(error);
    }
    report.details["projectPm"] = receipt;
}
