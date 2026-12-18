//! Text output for Work runs, verification and approvals.

use super::{AgentSession, sanitize_status_text};
use crate::subagent::work_store::WorkHeader;
use crate::subagent::{SubagentStopReason, WorkState, WorkTerminal};
use crate::work_engine::RunApprovals;
use serde::Deserialize;
use serde::de::value::{Error, StrDeserializer};
use std::collections::BTreeMap;
use std::fmt::Write;

fn stop_code(terminal: &WorkTerminal) -> Option<&'static str> {
    let WorkTerminal::Failed {
        stop_reason: Some(code),
        ..
    } = terminal
    else {
        return None;
    };
    match code.as_str() {
        "approval_denied" => Some("approval_denied"),
        "approval_expired" => Some("approval_expired"),
        "interrupted" => Some("interrupted"),
        _ => SubagentStopReason::deserialize(StrDeserializer::<Error>::new(code))
            .ok()
            .map(SubagentStopReason::as_str),
    }
}

/// Correlate only facts from this Work and run. Approval text, free-form
/// errors and the task prompt belong to their own views, not this timeline.
pub(super) fn format_runs(work: &WorkHeader, approvals: &BTreeMap<String, RunApprovals>) -> String {
    let id = work.work_id.0;
    if work.runs.is_empty() {
        return format!("Work {id} has no runs.");
    }
    let mut runs: Vec<_> = work.runs.values().collect();
    runs.sort_by_key(|run| run.run_seq);
    let mut text = format!("Runs for work {id} ({}):", runs.len());
    for run in runs {
        let _ = write!(
            text,
            "\n  #{}  {}  {}  attempts={}  {}",
            run.run_seq,
            sanitize_status_text(&run.run_id.0),
            super::work_status(run),
            run.attempts,
            sanitize_status_text(&run.request.profile)
        );
        text.push_str(&format_run_details(run, approvals.get(&run.run_id.0)));
    }
    text
}

/// Additional lines shared by the Work board and `/work runs`. Use only
/// approval counts correlated to this run by the Work engine.
pub fn format_run_details(
    run: &crate::subagent::WorkRecord,
    approvals: Option<&RunApprovals>,
) -> String {
    let mut text = String::new();
    if let WorkState::Terminal { result, .. } = &run.state {
        let stop = stop_code(&result.terminal);
        let _ = write!(
            text,
            "\n    {} ms",
            result.finished_at_ms.saturating_sub(result.started_at_ms)
        );
        if result.usage.total_tokens == 0 && result.usage.cost == 0.0 {
            text.push_str(" · usage unavailable");
        } else {
            let _ = write!(
                text,
                " · {} tokens · ${:.6}",
                result.usage.total_tokens, result.usage.cost
            );
        }
        let _ = write!(
            text,
            " · tools={} · evidence={}",
            result.usage.tool_calls,
            result.evidence.len()
        );
        if let Some(checks) = &result.acceptance {
            let _ = write!(text, " · checks={}", checks.report.status.as_str());
        }
        if let Some(code) = stop {
            let _ = write!(text, " · stop={code}");
        }
        for item in result
            .evidence
            .iter()
            .skip(result.evidence.len().saturating_sub(8))
        {
            if item.tool.is_empty()
                || item.tool.len() > 64
                || !item
                    .tool
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                continue;
            }
            let status = match item.status.as_str() {
                "succeeded" | "failed" | "cancelled" | "timed_out" => &item.status,
                _ => "unknown",
            };
            let _ = write!(text, "\n    #{} · {} · {status}", item.seq, item.tool);
        }
    }
    if let Some(RunApprovals {
        pending,
        approved,
        denied,
        expired,
    }) = approvals
    {
        let _ = write!(
            text,
            "\n    approvals · pending={pending} · approved={approved} · denied={denied} · expired={expired}"
        );
    }
    text
}

/// Stable verification output for `/work verify`.
pub(super) fn format_work_verification(
    decision: &crate::subagent::WorkAcceptanceDecision,
) -> String {
    let mut lines = vec![format!(
        "Work {}: {}",
        decision.work_id.0,
        decision.verdict.as_str()
    )];
    if let Some(run_id) = &decision.run_id {
        lines.push(format!("  run: {run_id}"));
    }
    lines.push(format!(
        "  criteria: {} (sha256 {})",
        decision.criteria.len(),
        decision.criteria_hash
    ));
    lines.push(format!(
        "  workspace: {}",
        decision
            .workspace_revision
            .as_deref()
            .unwrap_or("(unknown)")
    ));
    lines.push(format!(
        "  evidence: {} verified, {} mismatch, {} unverifiable",
        decision.evidence_verified, decision.evidence_mismatches, decision.evidence_unverifiable
    ));
    for reason in &decision.reasons {
        lines.push(format!("  reason: {}", sanitize_status_text(reason)));
    }
    lines.join("\n")
}

pub(super) async fn format_work_approvals(
    session: &AgentSession,
    include_decided: bool,
) -> Result<String, String> {
    let views = session.pending_approvals(include_decided).await;
    if views.is_empty() {
        return Ok(if include_decided {
            "No approvals.".to_string()
        } else {
            "No pending approvals.".to_string()
        });
    }
    let mut lines = vec![format!(
        "{} ({}):",
        if include_decided {
            "Approvals"
        } else {
            "Pending approvals"
        },
        views.len()
    )];
    for view in &views {
        lines.push(format!(
            "  {}  {}  tool={}  work={}  run={}  expiresAtMs={}",
            view.record.approval_id,
            view.status.as_str(),
            view.record.tool,
            view.record.work_id,
            view.record.run_id,
            view.record.expires_at_ms
        ));
        lines.push(format!("    {}", sanitize_status_text(&view.record.prompt)));
        if let Some(decision) = &view.decision {
            lines.push(format!(
                "    decided by {} at {}ms ({})",
                decision.decided_by,
                decision.decided_at_ms,
                decision.decision.as_str()
            ));
        }
    }
    Ok(lines.join("\n"))
}
