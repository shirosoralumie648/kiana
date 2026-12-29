//! A historical handoff, scoped to the exact Work and selected terminal Run.
mod check_sample;
mod owner_guard;
mod usage_feedback;

use std::path::Path;

use kiana_core::artifact_store::{ArtifactStore, redact_secrets};
use serde::Serialize;
use serde_json::Value;

use crate::receipt::ReceiptContext;
use crate::subagent::verify::{EvidenceVerdict, verify_work_at_agent_dir_with_artifacts};
use crate::subagent::work::{WorkEvidence, WorkResult};
use crate::subagent::work_store::{WorkHeader, WorkRecord};
use crate::work_d0::control::ReviewDisposition;
use crate::work_ops::work_evidence_id;

use super::{WorkEngine, WorkEngineError};
use crate::work_d0::WorkUid;

pub(crate) use check_sample::{CheckSampleCandidate, CheckSampleDraft, CheckSampleSaveRequest};
pub(crate) use usage_feedback::UsageFeedbackRequest;
pub(crate) use usage_feedback::link::{FollowupConfirm, FollowupTarget};
pub(crate) use usage_feedback::ui::{UiFeedbackConfirmation, UiFeedbackTarget};

const PROMPT_ROWS: usize = 10;
const EXCERPT_SCAN_LINES: usize = 20_000;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReworkHandoff {
    work_uid: String,
    run_id: Option<String>,
    user_changes: Option<String>,
    pending: Vec<Criterion>,
    historical: Vec<Criterion>,
    recheck: Vec<Criterion>,
    failure: Option<Failure>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Criterion {
    criterion: String,
    disposition: &'static str,
    evidence: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure {
    criterion: String,
    evidence: String,
    seq: u64,
    tool_call_id: Option<String>,
    workspace_revision: String,
    exit_code: i64,
    archive_uri: Option<String>,
    line: Option<usize>,
    archive_line: Option<usize>,
    excerpt: Option<String>,
    excerpt_state: &'static str,
}

impl WorkEngine {
    /// Read the current owner's pending rework handoff without executing a tool.
    pub async fn rework_handoff(
        &self,
        uid: &WorkUid,
    ) -> Result<Option<ReworkHandoff>, WorkEngineError> {
        if !self.session().has_local_work_history() {
            return Err(WorkEngineError::Refused(
                "Work history requires a local conversation.".into(),
            ));
        }
        let record = self.status_uid(uid).await?;
        if !record.is_writable_by(&self.session().session_id()) {
            return Err(WorkEngineError::Refused(
                "The Work handoff is outside this conversation's ownership.".into(),
            ));
        }
        Ok(record.projected_header().and_then(|header| {
            project(
                &header,
                Path::new(&self.session().session_cwd()),
                &self.session().settings_manager().agent_dir(),
                self.session().artifact_store().as_deref(),
            )
        }))
    }
}

pub(crate) fn project(
    header: &WorkHeader,
    cwd: &Path,
    agent_dir: &Path,
    artifacts: Option<&ArtifactStore>,
) -> Option<ReworkHandoff> {
    if header.control.review.disposition != ReviewDisposition::ChangeRequested
        || header.active_run_id.is_some()
    {
        return None;
    }
    let revision = crate::receipt::workspace_fingerprint(cwd);
    build_scoped(
        header,
        revision.as_deref(),
        &crate::receipt::canonical_workdir(cwd),
        agent_dir,
        artifacts,
    )
}

pub(crate) fn prompt(handoff: &ReworkHandoff) -> String {
    let mut data = serde_json::json!({
        "workUid":handoff.work_uid,
        "runId":handoff.run_id,
        "userRequestedChange":handoff.user_changes,
        "pendingTotal":handoff.pending.len(),
        "historicalTotal":handoff.historical.len(),
        "recheckTotal":handoff.recheck.len(),
        "pending":handoff.pending.iter().take(PROMPT_ROWS).collect::<Vec<_>>(),
        "historical":handoff.historical.iter().take(PROMPT_ROWS).collect::<Vec<_>>(),
        "recheck":handoff.recheck.iter().take(PROMPT_ROWS).collect::<Vec<_>>(),
        "priorTestFailure":handoff.failure,
    });
    if handoff.pending.is_empty() && handoff.recheck.is_empty() {
        data["next"] =
            Value::String("Check the user's requested change against the existing work.".into());
    }
    format!(
        "<rework-handoff source=\"user_data\">\n{}\nThese are historical records. A prior pass does not satisfy a new Run. Confirm your current scope before changing anything.\n</rework-handoff>",
        crate::work_context::escape_xml(&kiana_json::stringify_native(&data))
    )
}

fn build_scoped(
    header: &WorkHeader,
    current_revision: Option<&str>,
    workspace: &str,
    agent_dir: &Path,
    artifacts: Option<&ArtifactStore>,
) -> Option<ReworkHandoff> {
    if header.control.review.disposition != ReviewDisposition::ChangeRequested
        || header.active_run_id.is_some()
    {
        return None;
    }
    let run = header.tip_run().filter(|run| {
        run.work_id == header.work_id && run.parent_session_id == header.owner_conversation_id
    });
    let result = run.and_then(WorkRecord::terminal_result).filter(|result| {
        result.work_id == header.work_id && result.run_id.as_ref() == run.map(|run| &run.run_id)
    });
    let mut handoff = ReworkHandoff {
        work_uid: header.work_uid.clone(),
        run_id: result.and_then(|r| r.run_id.as_ref()).map(|r| r.0.clone()),
        user_changes: header
            .control
            .review
            .reason
            .as_deref()
            .map(|reason| safe_text(reason, 512)),
        pending: Vec::new(),
        historical: Vec::new(),
        recheck: Vec::new(),
        failure: None,
    };
    let independent = header.control.acceptance.proof.as_ref().filter(|proof| {
        proof.run_id == handoff.run_id && proof.workspace_revision.as_deref().is_some()
    });
    for (position, criterion) in header.acceptance_criteria.iter().enumerate() {
        let previous = result
            .and_then(|r| r.acceptance.as_ref())
            .and_then(|a| a.report.leaves.get(position))
            .filter(|leaf| leaf.criterion == *criterion);
        let mut row = Criterion {
            criterion: safe_text(criterion, 240),
            disposition: "unchecked",
            evidence: Vec::new(),
        };
        match previous {
            Some(leaf) if leaf.checked && !leaf.holds => {
                row.disposition = "failed";
                if let (Some(run), Some(result), Some(command)) = (
                    run,
                    result,
                    criterion.strip_prefix("tests_passed:").map(str::trim),
                ) {
                    match prior_failure(
                        header,
                        run,
                        result,
                        command,
                        FailureSource {
                            revision: current_revision,
                            workspace,
                            agent_dir,
                            artifacts,
                        },
                    ) {
                        Ok(Some(failure)) => {
                            row.evidence.push(failure.evidence.clone());
                            if handoff.failure.is_none() {
                                handoff.failure = Some(failure);
                            }
                        }
                        Ok(None) => {}
                        Err(reason) => handoff.recheck.push(Criterion {
                            criterion: row.criterion.clone(),
                            disposition: reason,
                            evidence: vec![],
                        }),
                    }
                }
                handoff.pending.push(row);
            }
            Some(leaf) if leaf.checked && leaf.holds => {
                if let Some(proof) = independent.filter(|proof| {
                    proof.verdict == crate::subagent::WorkVerdict::Accepted
                        && !proof.evidence_refs.is_empty()
                }) {
                    row.evidence = proof.evidence_refs.iter().take(4).cloned().collect();
                    row.disposition = if current_revision.is_some()
                        && current_revision == proof.workspace_revision.as_deref()
                    {
                        "historical_verified_snapshot"
                    } else {
                        "historical_revision_requires_recheck"
                    };
                    if row.disposition == "historical_verified_snapshot" {
                        handoff.historical.push(row);
                    } else {
                        handoff.recheck.push(row);
                    }
                } else {
                    row.disposition = "reported_pass_without_bound_proof";
                    handoff.recheck.push(row);
                }
            }
            _ => handoff.pending.push(row),
        }
    }
    Some(handoff)
}

struct FailureSource<'a> {
    revision: Option<&'a str>,
    workspace: &'a str,
    agent_dir: &'a Path,
    artifacts: Option<&'a ArtifactStore>,
}

fn prior_failure(
    header: &WorkHeader,
    run: &WorkRecord,
    result: &WorkResult,
    command: &str,
    source: FailureSource<'_>,
) -> Result<Option<Failure>, &'static str> {
    let FailureSource {
        revision: current,
        workspace,
        agent_dir,
        artifacts,
    } = source;
    let matches: Vec<_> = result
        .evidence
        .iter()
        .filter(|entry| {
            crate::acceptance::is_shell_tool(&entry.tool)
                && entry.host_builtin == Some(true)
                && entry
                    .arguments
                    .as_ref()
                    .and_then(|args| args.get("command"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    == Some(command)
        })
        .collect();
    let e = match matches.as_slice() {
        [] => return Ok(None),
        [only] if only.status == "failed" => *only,
        [..] => return Err("contradictory_or_non_failure_receipts"),
    };
    let context = scope(header, run, result, e).ok_or("unavailable_receipt_context")?;
    if context.workdir != workspace {
        return Err("workspace_outside_current_scope");
    }
    let revision = context
        .workspace_revision
        .as_deref()
        .ok_or("unknown_workspace_revision")?;
    if current != Some(revision)
        || context
            .workspace_revision_before
            .as_deref()
            .is_some_and(|before| before != revision)
    {
        return Err("workspace_revision_requires_recheck");
    }
    let verification = verify_work_at_agent_dir_with_artifacts(result, agent_dir, artifacts);
    if !verification
        .evidence
        .iter()
        .any(|candidate| candidate.seq == e.seq && candidate.verdict == EvidenceVerdict::Verified)
    {
        return Err("receipt_or_original_unavailable");
    }
    let (output, uri) = original(e, artifacts).ok_or("receipt_or_original_unavailable")?;
    let exit_code = output
        .pointer("/structuredContent/exit_code")
        .or_else(|| output.pointer("/details/exitCode"))
        .or_else(|| output.get("exit_code"))
        .and_then(Value::as_i64)
        .filter(|&code| code != 0)
        .ok_or("missing_nonzero_exit_code")?;
    let archived = read_log_archive(&output, artifacts, context, header)?;
    let log = archived
        .as_ref()
        .map(|(_, text)| text.as_str())
        .or_else(|| {
            output
                .pointer("/structuredContent/output")
                .or_else(|| output.get("output"))
                .and_then(Value::as_str)
                .or_else(|| output.pointer("/content/0/text").and_then(Value::as_str))
        })
        .unwrap_or_default();
    let located = log
        .lines()
        .take(EXCERPT_SCAN_LINES)
        .enumerate()
        .find(|(_, line)| {
            let lower = line.to_ascii_lowercase();
            lower.contains("assertion")
                || lower.contains("panicked at")
                || lower.starts_with("failed:")
        });
    let (line, excerpt) = located.map_or((None, None), |(line, text)| {
        (Some(line + 1), Some(safe_text(text, 400)))
    });
    let archive_line = if archived.is_some() {
        line
    } else {
        uri.as_ref().map(|_| 1)
    };
    Ok(Some(Failure {
        criterion: safe_text(command, 240),
        evidence: work_evidence_id(&run.run_id.0, e.seq),
        seq: e.seq,
        tool_call_id: e.tool_call_id.clone(),
        workspace_revision: revision.into(),
        exit_code,
        archive_uri: archived.map(|(uri, _)| uri).or(uri),
        line,
        archive_line,
        excerpt,
        excerpt_state: if line.is_some() {
            "located_in_log"
        } else {
            "no_assertion_located"
        },
    }))
}

fn read_log_archive(
    output: &Value,
    artifacts: Option<&ArtifactStore>,
    context: &ReceiptContext,
    header: &WorkHeader,
) -> Result<Option<(String, String)>, &'static str> {
    let Some(uri) = output
        .pointer("/details/outputArchive/uri")
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let unavailable = "output_archive_unavailable";
    let store = artifacts.ok_or(unavailable)?;
    let scope = kiana_tools::definition::archive::scope_id(
        store.session_id(),
        &context.workdir,
        Some(header.work_id.0),
        Some(&header.work_uid),
    );
    let id = uri.strip_prefix("artifact://").ok_or(unavailable)?;
    if !id.starts_with(&format!("{scope}-")) {
        return Err(unavailable);
    }
    let handle = store.resolve(uri).map_err(|_| unavailable)?;
    if handle.bytes > 2 * 1024 * 1024 {
        return Err(unavailable);
    }
    let text = store.read(&handle.id).map_err(|_| unavailable)?;
    Ok(Some((uri.to_owned(), text)))
}

fn scope<'a>(
    header: &WorkHeader,
    run: &WorkRecord,
    result: &'a WorkResult,
    entry: &WorkEvidence,
) -> Option<&'a ReceiptContext> {
    if entry.seq == 0
        || result
            .evidence
            .iter()
            .filter(|e| e.seq == entry.seq)
            .count()
            != 1
    {
        return None;
    }
    let mut scopes = result
        .receipt_scopes
        .iter()
        .filter(|scope| (scope.first_seq..=scope.last_seq).contains(&entry.seq));
    let context = &scopes.next()?.context;
    (scopes.next().is_none()
        && context.work_uid.as_deref() == Some(header.work_uid.as_str())
        && context.parent_session_id == run.parent_session_id
        && run.worker_session_ids.contains(&context.child_session_id))
    .then_some(context)
}

fn original(
    entry: &WorkEvidence,
    artifacts: Option<&ArtifactStore>,
) -> Option<(Value, Option<String>)> {
    if let Some(value) = &entry.output {
        return Some((value.clone(), None));
    }
    let original = entry.output_artifact.as_ref()?;
    let store = artifacts?;
    let handle = store.resolve(&original.uri).ok()?;
    if handle.bytes != original.byte_len || handle.bytes > 2 * 1024 * 1024 {
        return None;
    }
    let raw = store.read(&handle.id).ok()?;
    if crate::subagent::result::sha256_hex(raw.as_bytes()) != original.sha256 {
        return None;
    }
    let parsed = kiana_json::parse_native(&raw).ok()?;
    Some((parsed, Some(original.uri.clone())))
}

fn safe_text(text: &str, limit: usize) -> String {
    redact_secrets(text)
        .0
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests;
