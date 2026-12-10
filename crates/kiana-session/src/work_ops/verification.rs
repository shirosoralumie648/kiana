//! Shared deterministic Work verification for the session, CLI, and Workbench.

use std::io;
use std::path::{Component, Path, PathBuf};

use kiana_json::stringify;
use serde::Serialize;
use serde_json::{Value, json};

use crate::acceptance::{AcceptanceContext, ExecutionRecord, evaluate_acceptance};
use crate::subagent::WorkResult;
use crate::subagent::verify::{
    EvidenceVerdict, WorkReceiptExpectation, WorkVerification, verify_persisted_work,
};
use crate::subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle, WorkRecord};
use crate::work_d0::ledger::{RunTerminalOutcome, WorkLifecycleV3};
use crate::work_d0::types::canonical_json_digest;
use crate::work_engine::WorkEngineRecord;

use super::{WorkOpsError, find};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CheckExitCode {
    Verified = 0,
    VerificationFailed = 1,
    Unverifiable = 2,
    Busy = 3,
    NotFound = 4,
    InvalidArgs = 5,
    Unavailable = 6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckWorkOutcome {
    Pass,
    Fail,
    Unverifiable,
    Busy,
    NotFound,
    Unavailable,
    Blocked,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckCriterion {
    pub criterion: String,
    pub status: &'static str,
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckWorkReport {
    pub schema_version: u32,
    pub ok: bool,
    pub status: CheckWorkOutcome,
    pub exit_code: u8,
    pub work_id: Option<i64>,
    pub work_uid: Option<String>,
    pub criteria: Vec<CheckCriterion>,
    pub failures: Vec<Value>,
    #[serde(skip)]
    pub evidence: Option<WorkVerification>,
    #[serde(skip)]
    pub workdir: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) workspace_revision: Option<String>,
}

impl CheckWorkReport {
    pub fn to_json(&self) -> String {
        stringify(&json!(self))
    }

    fn finish(&mut self, status: CheckWorkOutcome, exit: CheckExitCode) {
        self.status = status;
        self.exit_code = exit as u8;
        self.ok = exit == CheckExitCode::Verified;
    }
}

pub async fn check_work(
    store: &DurableWorkStore,
    session_id: &str,
    id_or_uid: &str,
    workdir: Option<&Path>,
) -> CheckWorkReport {
    let mut report = empty_check_report();
    let work = match find(store, session_id, id_or_uid).await {
        Ok(work) => work,
        Err(error) => {
            let (status, exit, code) = match error {
                WorkOpsError::NotFound(_) => (
                    CheckWorkOutcome::NotFound,
                    CheckExitCode::NotFound,
                    "not_found",
                ),
                WorkOpsError::Live => (CheckWorkOutcome::Busy, CheckExitCode::Busy, "live_session"),
                WorkOpsError::Unavailable(_) => (
                    CheckWorkOutcome::Unavailable,
                    CheckExitCode::Unavailable,
                    "ledger_unavailable",
                ),
            };
            report.finish(status, exit);
            report
                .failures
                .push(json!({"code": code, "detail": error.to_string()}));
            return report;
        }
    };
    let cwd = std::env::current_dir().ok();
    verify_work_header(
        &work,
        workdir,
        cwd.as_deref(),
        &kiana_core::config::get_agent_dir(),
        false,
    )
}

fn empty_check_report() -> CheckWorkReport {
    CheckWorkReport {
        schema_version: 1,
        ok: false,
        status: CheckWorkOutcome::Unverifiable,
        exit_code: CheckExitCode::Unverifiable as u8,
        work_id: None,
        work_uid: None,
        criteria: Vec::new(),
        failures: Vec::new(),
        evidence: None,
        workdir: None,
        workspace_revision: None,
    }
}

/// Public evidence identifier shared by the control plane and the receipt verifier.
pub fn work_evidence_id(run_id: &str, seq: u64) -> String {
    canonical_json_digest(&json!([run_id, seq])).0
}

/// Verify the terminal Run selected by the authoritative ledger, using archived receipt
/// originals when they belong to that Run. A terminal projection alone proves no receipt.
pub fn verify_work_record(
    record: &WorkEngineRecord,
    workdir: Option<&Path>,
    cwd: Option<&Path>,
    agent_dir: &Path,
) -> CheckWorkReport {
    let mut report = empty_check_report();
    report.work_uid = Some(record.uid.0.clone());
    report.work_id = record.legacy.as_ref().map(|work| work.work_id.0);
    let Some(current) = &record.current else {
        if let Some(legacy) = &record.legacy {
            return verify_work_header(legacy, workdir, cwd, agent_dir, true);
        }
        return report;
    };
    if let Some(code) = match current.lifecycle {
        WorkLifecycleV3::AwaitingApproval => Some("awaiting_approval"),
        WorkLifecycleV3::NeedsManualReconciliation => Some("needs_manual_reconciliation"),
        _ if current.detached => Some("detached"),
        _ => None,
    } {
        report.finish(CheckWorkOutcome::Blocked, CheckExitCode::Unverifiable);
        report
            .failures
            .push(json!({"code": code, "detail": "Work requires manual intervention"}));
        return report;
    }
    let Some(terminal) = current
        .run_terminal
        .as_ref()
        .filter(|_| current.active_run.is_none())
    else {
        report
            .failures
            .push(json!({"code": "not_terminal", "detail": "Work has no terminal run to check"}));
        return report;
    };
    if terminal.outcome == RunTerminalOutcome::Suspended {
        report.finish(CheckWorkOutcome::Blocked, CheckExitCode::Unverifiable);
        report
            .failures
            .push(json!({"code": "blocked", "detail": "Work requires recovery"}));
        return report;
    }
    if let Some(legacy) = record.legacy.as_ref().filter(|legacy| {
        legacy.control.intent_revision == current.control.intent_revision
            && legacy.control.graph_revision == current.control.graph_revision
            && legacy.tip_run().is_some_and(|run| {
                run.run_id == terminal.run_id
                    && run
                        .terminal_result()
                        .is_some_and(|result| result.terminal.status() == terminal.outcome.as_str())
            })
    }) {
        let mut header = legacy.clone();
        header.state = WorkLifecycle::parse(current.lifecycle.as_str())
            .expect("v2 and v3 lifecycle names agree");
        header.detached = current.detached;
        header.active_run_id = None;
        return verify_work_header(&header, workdir, cwd, agent_dir, true);
    }
    if terminal.outcome == RunTerminalOutcome::Success {
        report.failures.push(json!({
            "code": "no_evidence",
            "detail": "The terminal Run has no persisted receipt originals",
        }));
    } else {
        report.finish(CheckWorkOutcome::Fail, CheckExitCode::VerificationFailed);
        report.failures.push(json!({
            "code": "run_not_succeeded",
            "detail": "The latest terminal Run did not succeed",
        }));
    }
    report
}

/// Evaluate frozen criteria against the latest durable run and the host's trusted receipt key.
/// Auditing a file can stand on its own. Work acceptance requires re-checkable tool evidence.
pub fn verify_work_header(
    work: &WorkHeader,
    workdir: Option<&Path>,
    cwd: Option<&Path>,
    agent_dir: &Path,
    require_receipt: bool,
) -> CheckWorkReport {
    let mut report = empty_check_report();
    report.work_id = Some(work.work_id.0);
    report.work_uid = Some(work.work_uid.clone());
    if let Some(code) = match work.state {
        WorkLifecycle::AwaitingApproval => Some("awaiting_approval"),
        WorkLifecycle::NeedsManualReconciliation => Some("needs_manual_reconciliation"),
        _ if work.detached => Some("detached"),
        _ => None,
    } {
        report.finish(CheckWorkOutcome::Blocked, CheckExitCode::Unverifiable);
        report
            .failures
            .push(json!({"code": code, "detail": "Work requires manual intervention"}));
        return report;
    }
    let Some((run, result)) = work
        .tip_run()
        .and_then(|run| Some((run, run.terminal_result()?)))
    else {
        report
            .failures
            .push(json!({"code": "not_terminal", "detail": "Work has no terminal run to check"}));
        return report;
    };
    if result.terminal.status() == "suspended" {
        report.finish(CheckWorkOutcome::Blocked, CheckExitCode::Unverifiable);
        report
            .failures
            .push(json!({"code": "blocked", "detail": "Work requires recovery"}));
        return report;
    }
    let mut hard_failed = false;
    if result.terminal.status() != "success" {
        hard_failed = true;
        report.failures.push(json!({
            "code": "run_not_succeeded",
            "detail": format!("Latest terminal run ended with status `{}`", result.terminal.status()),
        }));
    }
    let root = verification_workdir(workdir, result, Some(run), cwd);
    let receipt_root = root.filter(|path| path.is_dir());
    let expected = WorkReceiptExpectation {
        work_uid: &work.work_uid,
        work_id: work.work_id,
        run_id: &run.run_id.0,
        parent_session_id: &run.parent_session_id,
        worker_session_ids: &run.worker_session_ids,
        workdir: receipt_root.map(crate::receipt::canonical_workdir),
        workspace_revision: receipt_root.and_then(crate::receipt::workspace_head),
    };
    let (verification, executions) = verify_persisted_work(result, agent_dir, Some(&expected));
    report.workspace_revision = expected.workspace_revision;
    if verification.mismatches > 0 {
        hard_failed = true;
        report.failures.push(json!({
            "code": "evidence_digest_mismatch",
            "detail": format!("{} recorded evidence digest mismatch(es)", verification.mismatches),
        }));
    }
    record_provenance_failure(&mut report, result);
    let unattested_shell = result
        .evidence
        .iter()
        .zip(&executions)
        .any(|(item, record)| crate::acceptance::is_shell_tool(&item.tool) && record.is_none());
    let executions: Vec<_> = executions.into_iter().flatten().collect();
    let has_verified_evidence = verification
        .evidence
        .iter()
        .any(|item| item.verdict == EvidenceVerdict::Verified);
    report.evidence = Some(verification);
    report.workdir = root.map(Path::to_path_buf);
    for criterion in work
        .acceptance_criteria
        .iter()
        .filter(|criterion| !criterion.trim().is_empty())
    {
        let (status, code, detail) =
            if unattested_shell && criterion.trim().starts_with("tests_passed:") {
                (
                "unchecked",
                "test_evidence_unverifiable",
                "A recorded shell execution could not be authenticated with its command arguments"
                    .into(),
            )
            } else {
                evaluate_criterion(criterion, root, &executions)
            };
        if status != "holds" {
            report
                .failures
                .push(json!({"code": code, "detail": detail}));
        }
        report.criteria.push(CheckCriterion {
            criterion: criterion.clone(),
            status,
            code,
            detail,
        });
    }
    if report.criteria.is_empty() {
        report
            .failures
            .push(json!({"code": "no_criteria", "detail": "Work has no acceptance criteria"}));
    }
    finish_verification(
        &mut report,
        hard_failed,
        require_receipt,
        has_verified_evidence,
    );
    report
}

fn finish_verification(
    report: &mut CheckWorkReport,
    hard_failed: bool,
    require_receipt: bool,
    has_verified_evidence: bool,
) {
    if hard_failed || report.criteria.iter().any(|item| item.status == "failed") {
        report.finish(CheckWorkOutcome::Fail, CheckExitCode::VerificationFailed);
    } else if report
        .criteria
        .iter()
        .any(|item| item.code == "workdir_unavailable")
    {
        report.finish(CheckWorkOutcome::Unavailable, CheckExitCode::Unavailable);
    } else if report.failures.is_empty() {
        if require_receipt && !has_verified_evidence {
            let detail = if report
                .evidence
                .as_ref()
                .is_none_or(|proof| proof.evidence.is_empty())
            {
                "No recorded tool evidence"
            } else {
                "There is no complete, re-checkable tool evidence"
            };
            report.failures.push(json!({
                "code": "no_evidence",
                "detail": detail,
            }));
        } else {
            report.finish(CheckWorkOutcome::Pass, CheckExitCode::Verified);
        }
    }
}

fn verification_workdir<'a>(
    explicit: Option<&'a Path>,
    result: &'a WorkResult,
    run: Option<&'a WorkRecord>,
    cwd: Option<&'a Path>,
) -> Option<&'a Path> {
    explicit
        .or_else(|| {
            [
                result
                    .acceptance
                    .as_ref()
                    .map(|acceptance| acceptance.report.workdir.as_str()),
                result
                    .isolation
                    .as_ref()
                    .map(|isolation| isolation.path.as_str()),
                run.and_then(|run| run.request.workdir.as_deref()),
            ]
            .into_iter()
            .flatten()
            .find(|path| !path.is_empty())
            .map(Path::new)
        })
        .or(cwd)
}

fn record_provenance_failure(report: &mut CheckWorkReport, result: &WorkResult) {
    if result
        .evidence
        .iter()
        .any(|item| item.host_builtin != Some(true))
    {
        report.failures.push(json!({
            "code": "evidence_provenance_missing",
            "detail": "A receipt lacks host built-in execution provenance",
        }));
    }
}

type CriterionResult = (&'static str, &'static str, String);

fn evaluate_criterion(
    criterion: &str,
    root: Option<&Path>,
    executions: &[ExecutionRecord],
) -> CriterionResult {
    let criterion = criterion.trim();
    if criterion.starts_with("tests_passed:") {
        let context = AcceptanceContext::new(root.unwrap_or_else(|| Path::new("")), executions);
        let report = evaluate_acceptance(&[criterion.to_owned()], &context);
        if let Some(leaf) = report.leaves.into_iter().next() {
            return if !leaf.checked {
                ("unchecked", "test_evidence_unverifiable", leaf.detail)
            } else if leaf.holds {
                ("holds", "recorded_tests_passed", leaf.detail)
            } else {
                ("failed", "recorded_tests_failed", leaf.detail)
            };
        }
    }
    evaluate_file_criterion(criterion, root)
}

fn evaluate_file_criterion(criterion: &str, root: Option<&Path>) -> CriterionResult {
    let prefix = if criterion.starts_with("file_written:") {
        "file_written:"
    } else {
        "file:"
    };
    let Some(file) = criterion.strip_prefix(prefix) else {
        return (
            "unchecked",
            "unsupported_criterion",
            "No deterministic check for this criterion".into(),
        );
    };
    let trimmed = file.trim();
    let (file, csv_columns_json) = if let Some((p, rest)) = trimmed.split_once(" csv-columns:") {
        (p.trim(), Some(rest.trim().to_owned()))
    } else if let Some((p, c)) = trimmed.split_once(":col=") {
        let cols: Vec<&str> = c.split(',').map(str::trim).collect();
        (p.trim(), Some(stringify(&json!(cols))))
    } else {
        (trimmed, None)
    };
    let (file, mode) = [" exists", " non-empty", " json-valid"]
        .into_iter()
        .find_map(|suffix| file.strip_suffix(suffix).map(|path| (path, Some(suffix))))
        .unwrap_or((file, None));
    let path = Path::new(file);
    let outside = || {
        (
            "unchecked",
            "path_outside_workdir",
            "Path must resolve inside the workspace".into(),
        )
    };
    if file.is_empty()
        || file.contains(['\\', ':'])
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return outside();
    }
    let Some(root) = root else {
        return (
            "unchecked",
            "workdir_unknown",
            "Workspace root is unknown".into(),
        );
    };
    let Ok(root) = root.canonicalize() else {
        return (
            "unchecked",
            "workdir_unavailable",
            "Workspace root cannot be resolved".into(),
        );
    };
    if !root.is_dir() {
        return (
            "unchecked",
            "workdir_unavailable",
            "Workspace root is not a directory".into(),
        );
    }
    let resolved = match resolve_criterion_file(&root, path) {
        Ok(path) => path,
        Err(failure) => return failure,
    };
    if csv_columns_json.is_some() || mode.is_some() || prefix == "file_written:" {
        let Some(relative) = resolved.strip_prefix(&root).ok().and_then(Path::to_str) else {
            return outside();
        };
        let criterion = if let Some(columns_json) = csv_columns_json {
            format!("file:{relative} csv-columns:{columns_json}")
        } else {
            format!("{prefix}{relative}{}", mode.unwrap_or_default())
        };
        let context = AcceptanceContext::new(root, &[]);
        if let Some(leaf) = evaluate_acceptance(&[criterion], &context)
            .leaves
            .into_iter()
            .next()
        {
            return if !leaf.checked {
                if leaf.detail.starts_with("refusing to follow symlink") {
                    return symlink_escape();
                }
                ("unchecked", "file_unverifiable", leaf.detail)
            } else if leaf.holds {
                ("holds", "file_verified", leaf.detail)
            } else {
                ("failed", "file_check_failed", leaf.detail)
            };
        }
    }
    (
        "holds",
        "file_exists",
        "Required regular file exists".into(),
    )
}

fn symlink_escape() -> CriterionResult {
    (
        "unchecked",
        "path_outside_workdir",
        "A symlink in the file path escapes the workspace or cannot be resolved".into(),
    )
}

fn resolve_criterion_file(root: &Path, path: &Path) -> Result<PathBuf, CriterionResult> {
    let mut resolved = root.to_owned();
    for part in path.components() {
        resolved.push(part);
        match resolved.canonicalize() {
            Ok(candidate) if candidate.starts_with(root) => resolved = candidate,
            Ok(_) => return Err(symlink_escape()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if resolved
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_symlink())
                {
                    return Err(symlink_escape());
                }
                return Err(("failed", "file_missing", "Required file is missing".into()));
            }
            Err(_) => {
                return Err((
                    "unchecked",
                    "file_unavailable",
                    "Required file cannot be inspected".into(),
                ));
            }
        }
    }
    if !resolved.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err((
            "failed",
            "not_regular_file",
            "Required path is not a regular file".into(),
        ));
    }
    Ok(resolved)
}
