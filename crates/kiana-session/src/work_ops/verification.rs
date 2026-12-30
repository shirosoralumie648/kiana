//! Shared deterministic Work verification for the session, CLI, and Workbench.

use std::io;
use std::path::{Component, Path, PathBuf};

use kiana_core::artifact_store::ArtifactStore;
use kiana_json::stringify;
use serde::Serialize;
use serde_json::{Value, json};

use crate::acceptance::{AcceptanceContext, ExecutionRecord, evaluate_acceptance};
use crate::subagent::verify::{
    EvidenceVerdict, WorkReceiptExpectation, WorkVerification, verify_persisted_work,
};
use crate::subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle, WorkRecord};
use crate::subagent::{WorkAcceptancePolicy, WorkExecutionEvidence, WorkResult, WorkTerminal};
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) prohibitions: Vec<crate::work_d0::control::protection::Finding>,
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

    /// Evaluate frozen criteria against the latest durable run, host receipt key,
    /// and optional session [`ArtifactStore`] for spilled (> 8 KiB) tool evidence.
    pub fn verify_header_with_artifacts(
        work: &WorkHeader,
        workdir: Option<&Path>,
        cwd: Option<&Path>,
        agent_dir: &Path,
        require_receipt: bool,
        artifact_store: Option<&ArtifactStore>,
    ) -> Self {
        verify_work_header_inner(
            work,
            workdir,
            cwd,
            agent_dir,
            require_receipt,
            artifact_store,
        )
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
        prohibitions: Vec::new(),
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
    verify_record_with_artifacts(record, workdir, cwd, agent_dir, None)
}

pub(crate) fn verify_record_with_artifacts(
    record: &WorkEngineRecord,
    workdir: Option<&Path>,
    cwd: Option<&Path>,
    agent_dir: &Path,
    artifact_store: Option<&ArtifactStore>,
) -> CheckWorkReport {
    let mut report = empty_check_report();
    report.work_uid = Some(record.uid.0.clone());
    report.work_id = record.legacy.as_ref().map(|work| work.work_id.0);
    let Some(current) = &record.current else {
        if let Some(legacy) = &record.legacy {
            return verify_work_header_inner(legacy, workdir, cwd, agent_dir, true, artifact_store);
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
        crate::work_d0::control::protection::compatible(&legacy.control, &current.control)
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
        header.control.clone_from(&current.control);
        header.detached = current.detached;
        header.active_run_id = None;
        return verify_work_header_inner(&header, workdir, cwd, agent_dir, true, artifact_store);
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
    verify_work_header_inner(work, workdir, cwd, agent_dir, require_receipt, None)
}

// ADR-009 keeps the strict terminal closed. Only the host's completion
// evidence can distinguish that gate from an actual execution failure.
fn completed_with_unverified_checks(
    work: &WorkHeader,
    run: &WorkRecord,
    result: &WorkResult,
) -> bool {
    use crate::acceptance::AcceptanceStatus;
    let Some(check) = &result.acceptance else {
        return false;
    };
    matches!(
        result.terminal,
        WorkTerminal::Failed {
            stop_reason: None,
            ..
        }
    ) && result.execution == Some(WorkExecutionEvidence::Completed)
        && result.work_id == work.work_id
        && result.run_id.as_ref() == Some(&run.run_id)
        && run.request.acceptance_policy == WorkAcceptancePolicy::RequirePassed
        && check.policy == WorkAcceptancePolicy::RequirePassed
        && run.request.acceptance_criteria == work.acceptance_criteria
        && result
            .review_gate
            .as_ref()
            .is_none_or(|gate| !gate.blocks())
        && check.report.status == AcceptanceStatus::Unverified
        && !check.report.leaves.is_empty()
        && check
            .report
            .leaves
            .iter()
            .map(|leaf| leaf.criterion.as_str())
            .eq(work
                .acceptance_criteria
                .iter()
                .map(|criterion| criterion.trim()))
        && AcceptanceStatus::combine(check.report.leaves.iter().map(|leaf| leaf.status()))
            == AcceptanceStatus::Unverified
}

fn verify_work_header_inner(
    work: &WorkHeader,
    workdir: Option<&Path>,
    cwd: Option<&Path>,
    agent_dir: &Path,
    require_receipt: bool,
    artifact_store: Option<&ArtifactStore>,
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
    if completed_with_unverified_checks(work, run, result) {
        // A later recheck may find a missing file or evidence, but it
        // cannot turn the original strict terminal into a passing Run.
        report.failures.push(json!({
            "code": "acceptance_unverified",
            "detail": "助手已完成执行，仍有验收条件无法自动核对。",
        }));
    } else if result.terminal.status() != "success" {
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
    let (verification, executions, unattested_shell) =
        verify_persisted_work(result, agent_dir, Some(&expected), artifact_store);
    report.workspace_revision = expected.workspace_revision;
    if verification.mismatches > 0 {
        hard_failed = true;
        report.failures.push(json!({
            "code": "evidence_digest_mismatch",
            "detail": format!("{} recorded evidence digest mismatch(es)", verification.mismatches),
        }));
    }
    record_provenance_failure(&mut report, result);
    let has_verified_evidence = verification
        .evidence
        .iter()
        .any(|item| item.verdict == EvidenceVerdict::Verified);
    report.evidence = Some(verification);
    report.workdir = root.map(Path::to_path_buf);
    verify_positive_criteria(
        work,
        root,
        &executions,
        unattested_shell,
        &mut report,
        crate::acceptance::terminal_answer(&result.terminal),
    );
    crate::work_d0::control::protection::verify(
        &work.control,
        &mut report,
        !hard_failed && (has_verified_evidence || !require_receipt),
    );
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
    answer: Option<&Value>,
) -> CriterionResult {
    use kiana_protocol::mesh_sync::relay::work::{
        RUN_ANSWERED_CRITERION, is_run_answered_criterion,
    };
    let criterion = criterion.trim();
    if crate::work_d0::control::manual_acceptance::is_manual_review_criterion(criterion) {
        return (
            "unchecked",
            "manual_review",
            format!("Requires human judgment: {criterion}"),
        );
    }
    if is_run_answered_criterion(criterion) {
        // 与 worker 终态验收共用同一个判定器，不在独立验收里另写规则。
        let context = AcceptanceContext::new(root.unwrap_or_else(|| Path::new("")), executions)
            .with_answer(answer);
        let report = evaluate_acceptance(&[RUN_ANSWERED_CRITERION.to_owned()], &context);
        if let Some(leaf) = report.leaves.into_iter().next() {
            return if !leaf.checked {
                ("unchecked", "answer_unverifiable", leaf.detail)
            } else if leaf.holds {
                ("holds", "run_answered", leaf.detail)
            } else {
                ("failed", "run_answer_empty", leaf.detail)
            };
        }
    }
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

mod files;
use files::evaluate_file_criterion;

fn verify_positive_criteria(
    work: &WorkHeader,
    root: Option<&Path>,
    executions: &[ExecutionRecord],
    unattested_shell: bool,
    report: &mut CheckWorkReport,
    answer: Option<&Value>,
) {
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
                evaluate_criterion(criterion, root, executions, answer)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION;
    use serde_json::json;

    #[test]
    fn run_answered_criterion_is_checked_independently_against_final_output() {
        let temp = tempfile::tempdir().unwrap();
        let criterion = RUN_ANSWERED_CRITERION.to_owned();
        assert_eq!(
            evaluate_criterion(
                &criterion,
                Some(temp.path()),
                &[],
                Some(&json!("README 说明了构建步骤")),
            ),
            (
                "holds",
                "run_answered",
                "Run succeeded with a non-empty answer".into()
            )
        );
        let empty = evaluate_criterion(&criterion, Some(temp.path()), &[], Some(&json!("  ")));
        assert_eq!((empty.0, empty.1), ("failed", "run_answer_empty"));
        let missing = evaluate_criterion(&criterion, Some(temp.path()), &[], None);
        assert_eq!((missing.0, missing.1), ("unchecked", "answer_unverifiable"));
        // 占位文案仍未接入确定性检查，绝不静默通过。
        assert_eq!(
            evaluate_criterion(
                "请人工确认交付内容符合本次要求",
                Some(temp.path()),
                &[],
                None
            )
            .0,
            "unchecked"
        );
    }

    #[test]
    fn require_passed_run_answered_keeps_success_terminal() {
        use crate::subagent::{
            SubagentRunOutcome, SubagentTerminalState, WorkRequest, WorkTerminal,
        };
        use kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION;
        let request: WorkRequest = serde_json::from_value(json!({
            "protocol": 1,
            "workId": 42,
            "runId": "run-1",
            "profile": "general-purpose",
            "prompt": "看看 README 写了什么",
            "mode": "task",
            "approval": "headless",
            "recovery": "fail",
            "acceptancePolicy": "require_passed",
            "acceptanceCriteria": [RUN_ANSWERED_CRITERION],
            "depth": 1
        }))
        .unwrap_or_else(|_| panic!("request fixture must decode"));
        for (answer, should_succeed) in [
            (Some(Value::String("已读取 README：项目说明".into())), true),
            (Some(Value::String("   ".into())), false),
            (None, false),
        ] {
            let mut terminal = SubagentTerminalState::completed("placeholder");
            terminal.result = answer.as_ref().and_then(Value::as_str).map(str::to_owned);
            let answer_value = answer
                .clone()
                .or_else(|| terminal.result.clone().map(Value::String));
            let acceptance = crate::acceptance::evaluate_acceptance(
                &request.acceptance_criteria,
                &crate::acceptance::AcceptanceContext::new(Path::new("/tmp"), &[])
                    .with_answer(answer_value.as_ref()),
            );
            let outcome = SubagentRunOutcome {
                terminal,
                execution: None,
                messages: Vec::new(),
                usage: Default::default(),
                receipts: Vec::new(),
                receipt_scopes: Vec::new(),
                output: None,
                acceptance: Some(acceptance),
                session_file: None,
                isolation: None,
                link: crate::subagent::transcript::SubagentLink::new(
                    "p",
                    "c",
                    "s",
                    "general-purpose",
                    1,
                ),
                review_gate: None,
            };
            let result = WorkResult::from_outcome(&request, &outcome, 0, 1);
            assert_eq!(
                matches!(result.terminal, WorkTerminal::Success { .. }),
                should_succeed
            );
        }
    }
}
