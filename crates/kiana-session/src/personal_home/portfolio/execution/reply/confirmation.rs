//! Explicit local desk confirmation. This never calls a Work acceptance API.
use super::*;
use crate::subagent::IsolationMode;
use crate::subagent::result::sha256_json;
use crate::work_ops::{CheckWorkOutcome, CheckWorkReport};
use serde_json::{Value, json};

const REFUSED: &str = "无法确认本次交付。请先核对原项目、检查结果和待确认事项。";

/// A local review of one frozen ticket, original Work and terminal Run.
/// Constructed only from the original project during an explicit desk action.
#[derive(Clone)]
pub struct DeskConfirmation {
    id: String,
    key: String,
    text: String,
}

impl DeskConfirmation {
    /// Preview the specific manual exclusions while retaining the project verdict.
    pub async fn review(session: &AgentSession, id: &str) -> Result<Self> {
        inspect(session, id, None).await
    }

    /// Full text for the user to review before confirming.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Recheck this exact review and mark only the personal ticket as collected.
    pub async fn confirm(self, session: &AgentSession) -> Result<()> {
        inspect(session, &self.id, Some(&self.key))
            .await
            .map(|_| ())
    }
}

// A migrated terminal marker and its legacy receipt originals must still
// describe the same successful Run and intent before a local decision.
pub(super) fn same_submission(record: &WorkEngineRecord) -> bool {
    let Some(legacy) = record.legacy.as_ref() else {
        return false;
    };
    legacy.work_uid == record.uid.0
        && legacy.state == WorkLifecycle::Submitted
        && legacy.active_run_id.is_none()
        && record.current.as_ref().is_none_or(|current| {
            current.work_uid == record.uid
                && current.control.goal_contract == legacy.control.goal_contract
                && current.control.graph_revision == legacy.control.graph_revision
                && current.control.intent_revision == legacy.control.intent_revision
                && current.control.protection == legacy.control.protection
                && current.run_terminal.as_ref().is_some_and(|terminal| {
                    terminal.outcome == crate::work_d0::ledger::RunTerminalOutcome::Success
                        && legacy
                            .tip_run()
                            .is_some_and(|run| run.run_id == terminal.run_id)
                })
        })
}

pub(super) fn original_checkout(
    mode: Option<IsolationMode>,
    workdir: Option<&str>,
    project: &Path,
) -> bool {
    // Current local runs explicitly record Shared and the project directory.
    // Older requests may omit both. The acceptance report must always match.
    match (mode, workdir) {
        (None, None) => true,
        (None | Some(IsolationMode::Shared), Some(dir)) => Path::new(dir) == project,
        _ => false,
    }
}

pub(super) fn complete_evidence(terminal: &WorkResult) -> bool {
    terminal.usage.tool_calls == terminal.evidence.len() as u64
        && terminal.review_gate.as_ref().is_none_or(|gate| {
            !gate.blocks() && !gate.requires_confirmation && gate.warnings.is_empty()
        })
}

fn confirmation_text(
    ticket: &Ticket,
    run: &str,
    changes: Vec<HandoffChange>,
    list: &str,
    lines: &[String],
) -> String {
    let original = ticket
        .origin
        .iter()
        .map(|q| q.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let checks = ticket
        .acceptance_criteria
        .iter()
        .enumerate()
        .map(|(index, criterion)| format!("{}. 通过 · {criterion}", index + 1))
        .collect::<Vec<_>>()
        .join("\n");
    let paths = changes
        .into_iter()
        .map(|change| change.path)
        .collect::<Vec<_>>();
    let edits = if paths.is_empty() {
        "没有可列出的签名文件改动。".into()
    } else {
        paths.join("\n")
    };
    let mut text = format!(
        "项目 {}\n目标 {}\n执行 {run}",
        ticket.project, ticket.objective
    );
    if !original.is_empty() {
        text.push_str(&format!("\n\n派工原话\n{original}"));
    }
    text.push_str(&format!("\n\n工具记录中的文件改动\n{edits}\n命令等其他方式造成的改动可能未列出，请在项目里核对。\n\n本次通过的检查\n{checks}\n\n要求与检查对照\n{list}\n\n请逐项核对以下禁止事项\n{}\n\n确认后仅在个人工作台记为由你确认收下。项目仍未验收，依赖此工单的任务不会放行。",lines.join("\n")));
    text
}

async fn inspect(
    session: &AgentSession,
    id: &str,
    expected: Option<&str>,
) -> Result<DeskConfirmation> {
    if !session.on_pm_home() || session.is_streaming() || session.is_compacting() {
        return Err(REFUSED.into());
    }
    let (root, _) = project(session)?;
    let state = projection::snapshot(&root)?;
    let ticket = state.tickets.iter().find(|t| t.id == id).ok_or(REFUSED)?;
    if !activity::can_review(&state, ticket) {
        return Err(REFUSED.into());
    }
    desk::with_project(
        session,
        &root,
        ticket,
        true,
        |manager, path, owner, work| {
            let (run, terminal) = verified_tip(&work, owner, ticket, &state, true, true)?;
            let receipt = ticket.receipt.as_ref().ok_or(REFUSED)?;
            let progress = receipt.progress.as_ref().ok_or(REFUSED)?;
            let report = terminal.acceptance.as_ref().ok_or(REFUSED)?;
            if work.state != WorkLifecycle::Submitted
                || work.control.acceptance.superseded
                || work.control.acceptance.proof.is_some()
                || report.policy != run.request.acceptance_policy
                || !report.report.unchecked.is_empty()
                || !original_checkout(run.request.isolation, run.request.workdir.as_deref(), path)
                || terminal.terminal.status() != "success"
                || terminal.execution != Some(WorkExecutionEvidence::Completed)
                || terminal.isolation.is_some()
                || !complete_evidence(terminal)
                || terminal.evidence.len() != receipt.evidence
                || Some(terminal.usage.tool_calls) != progress.tool_calls
                || Path::new(&report.report.workdir) != path
                || checks::summarize(&report.report, &ticket.acceptance_criteria)
                    != progress.check_results
            {
                return Err(REFUSED.into());
            }
            let audit = protection::latest_audit(manager, &work).ok_or(REFUSED)?;
            let artifacts = crate::workspace_home::directory(&root, path)
                .ok()
                .and_then(|dir| kiana_core::artifact_store::ArtifactStore::new(dir, owner).ok());
            let checked = CheckWorkReport::verify_header_with_artifacts(
                &work,
                Some(path),
                None,
                &session.settings_manager().agent_dir(),
                true,
                artifacts.as_ref(),
            );
            let lines =
                reviewable(receipt, &ticket.acceptance_criteria, audit, &checked).ok_or(REFUSED)?;
            let revision = dependencies::exact_revision(ticket).ok_or(REFUSED)?;
            let reviewed = dependencies::review_key(&state, ticket);
            let changes = changes::collect(session, &root, path, &work, run, terminal);
            let list = coverage::review_lines(&state, ticket);
            let text = confirmation_text(
                ticket,
                receipt.run_id.as_deref().ok_or(REFUSED)?,
                changes,
                &list,
                &lines,
            );
            let key = sha256_json(&json!([reviewed, owner, audit, revision, terminal, text]));
            if clean_text(&text) != text
                || kiana_core::redact::redact_with_summary(&text, &[]).0 != text
            {
                return Err(REFUSED.into());
            }
            // The portfolio lock can be contended after the project snapshot was
            // checked. Reconfirm the exact checkout *after* acquiring that lock.
            let unchanged = || -> Result<()> {
                if binding(path)? != ticket.binding
                    || crate::receipt::workspace_head(path).as_deref() != Some(revision)
                {
                    return Err(REFUSED.into());
                }
                Ok(())
            };
            if let Some(previous) = expected {
                if previous != key {
                    return Err(REFUSED.into());
                }
                update(&root, |current| {
                    activity::record_confirmation(current, id, &reviewed)?;
                    unchanged()
                })?;
            } else {
                unchanged()?;
            }
            Ok(DeskConfirmation {
                id: id.to_owned(),
                key,
                text,
            })
        },
    )
    .await
    .map_err(|_| REFUSED.to_owned())
}

fn reviewable(
    receipt: &Receipt,
    criteria: &[String],
    audit: &Value,
    checked: &CheckWorkReport,
) -> Option<Vec<String>> {
    let run = receipt.run_id.as_deref()?;
    let p = receipt.progress.as_ref()?;
    let revision = p.workspace_revision.as_deref()?;
    let proof = checked.evidence.as_ref()?;
    let work_id = receipt.work_id.to_string();
    if checked.status != CheckWorkOutcome::Unverifiable
        || checked.work_id != Some(receipt.work_id)
        || checked.work_uid.as_deref() != Some(receipt.work_uid.as_str())
        || checked.workspace_revision.as_deref() != Some(revision)
        || checked.criteria.len() != criteria.len() + p.prohibitions.len()
        || checked
            .criteria
            .iter()
            .zip(criteria)
            .any(|(row, expected)| row.criterion != *expected || row.status != "holds")
        || checked.prohibitions != p.prohibitions
        || !proof.all_verified()
        || proof.work_id.0 != receipt.work_id
        || proof.run_id.as_deref() != Some(run)
        || proof.terminal != "success"
        || proof.evidence.len() != receipt.evidence
        || audit["source"] != "kiana.work.verification"
        || audit["decidedBy"] != "verifier"
        || audit["workId"].as_str() != Some(work_id.as_str())
        || audit["workUid"] != receipt.work_uid
        || audit["runId"] != run
        || audit["verdict"] != "unverified"
        || audit["workspaceRevision"] != revision
        || audit["criteria"] != json!(criteria)
        || audit["criteriaHash"] != sha256_json(&json!(criteria))
        || audit["prohibitions"] != json!(p.prohibitions)
        || audit["evidenceVerified"] != receipt.evidence
        || audit["evidenceMismatches"] != 0
        || audit["evidenceUnverifiable"] != 0
    {
        return None;
    }
    let manual = p
        .prohibitions
        .iter()
        .filter(|f| f.outcome == crate::work_d0::control::protection::Outcome::Manual)
        .count();
    let reasons = checked
        .failures
        .iter()
        .map(|failure| {
            (failure["code"] == "must_not_requires_review").then_some(failure["detail"].as_str()?)
        })
        .collect::<Option<Vec<_>>>()?;
    if manual == 0 || reasons.len() != manual || audit["reasons"] != json!(reasons) {
        return None;
    }
    Some(reasons.into_iter().map(str::to_owned).collect())
}
