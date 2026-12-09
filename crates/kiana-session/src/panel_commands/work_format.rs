//! Text output for Work verification and approvals.

use super::{AgentSession, sanitize_status_text};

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
