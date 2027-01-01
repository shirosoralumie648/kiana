use super::*;

#[test]
fn budget_counters_roundtrip_through_the_work_wire_without_rounding() {
    let mut result = WorkResult::failure(&request(), "limit", 1, 2);
    result.execution = Some(WorkExecutionEvidence::TokenBudget {
        limit: (1 << 53) + 1,
        used: u64::MAX,
        step: 3,
    });
    let wire = encode_work_result(&result);
    let raw: JsonValue = serde_json::from_str(&wire).unwrap();
    assert_eq!(raw["execution"]["limit"], "9007199254740993");
    assert_eq!(raw["execution"]["used"], "18446744073709551615");
    assert_eq!(raw["execution"]["step"], 3);
    let decoded: WorkResult = serde_json::from_str(&wire).unwrap();
    assert_eq!(decoded.execution, result.execution);
}

#[test]
fn token_stop_uses_started_turns_and_preserves_the_separate_tool_count() {
    let mut request = request();
    request.token_budget = Some(16);
    let mut outcome = outcome(
        SubagentTerminalState::failed("budget").with_stop_reason(SubagentStopReason::TokenCapped),
    );
    outcome.execution = Some(WorkExecutionEvidence::TokenBudget {
        limit: 16,
        used: 18,
        step: 3,
    });
    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert_eq!(result.execution, outcome.execution);
    assert_eq!(result.usage.tool_calls, 1);
    assert_eq!(result.evidence.len(), 1);
    assert!(
        result
            .execution
            .unwrap()
            .token_stop_notice()
            .unwrap()
            .contains("第 3 步")
    );
    outcome.terminal.stop_reason = Some(SubagentStopReason::CostCapped);
    assert!(
        WorkResult::from_outcome(&request, &outcome, 1, 2)
            .execution
            .is_none()
    );
}

#[test]
fn an_error_text_or_empty_receipts_cannot_certify_a_model_failure() {
    let mut outcome = outcome(SubagentTerminalState::failed("model unavailable"));
    let failure = WorkExecutionEvidence::ModelFailure {
        kind: ExternalModelFailureKind::ModelUnavailable,
        no_actions: true,
    };
    outcome.execution = Some(failure);
    let result = WorkResult::from_outcome(&request(), &outcome, 1, 2);
    assert_eq!(result.execution, None, "the runner recorded an action");
    outcome.receipts.clear();
    let result = WorkResult::from_outcome(&request(), &outcome, 1, 2);
    assert_eq!(result.execution, Some(failure));
    outcome.execution = None;
    let result = WorkResult::from_outcome(&request(), &outcome, 1, 2);
    assert_eq!(result.execution, None, "the runner made no assertion");
}
#[test]
fn require_passed_failure_turns_the_work_terminal_into_failure() {
    let mut request = request();
    request.acceptance_policy = WorkAcceptancePolicy::RequirePassed;
    request.acceptance_criteria = vec!["file:a.txt exists".to_string()];
    let mut outcome = outcome(SubagentTerminalState::completed("ok"));
    outcome.acceptance = Some(AcceptanceReport {
        leaves: Vec::new(),
        status: AcceptanceStatus::Failed,
        unchecked: Vec::new(),
        workdir: String::new(),
    });

    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert!(
        matches!(result.terminal, WorkTerminal::Failed { .. }),
        "RequirePassed must fail the Work: {:?}",
        result.terminal
    );
    assert_eq!(result.execution, Some(WorkExecutionEvidence::Completed));
    assert_eq!(
        result.acceptance.unwrap().report.status,
        AcceptanceStatus::Failed
    );

    // ReportOnly 保持子代理自己的终态。
    request.acceptance_policy = WorkAcceptancePolicy::ReportOnly;
    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert_eq!(result.terminal.status(), "success");

    // ADR-009：RequirePassed 把 Unverified 视为失败；AllowUnverified 显式放行。
    outcome.acceptance.as_mut().expect("acceptance").status = AcceptanceStatus::Unverified;
    request.acceptance_policy = WorkAcceptancePolicy::RequirePassed;
    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert!(
        matches!(result.terminal, WorkTerminal::Failed { .. }),
        "RequirePassed must fail Unverified: {:?}",
        result.terminal
    );
    assert_eq!(result.execution, Some(WorkExecutionEvidence::Completed));
    assert_eq!(
        result.acceptance.unwrap().report.status,
        AcceptanceStatus::Unverified
    );
    request.acceptance_policy = WorkAcceptancePolicy::AllowUnverified;
    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert_eq!(result.terminal.status(), "success");

    // AllowUnverified 仍然拒绝 Failed。
    outcome.acceptance.as_mut().expect("acceptance").status = AcceptanceStatus::Failed;
    let result = WorkResult::from_outcome(&request, &outcome, 1, 2);
    assert!(matches!(result.terminal, WorkTerminal::Failed { .. }));
}

#[test]
fn independent_check_preserves_unknown_without_reopening_the_strict_gate() {
    use crate::acceptance::{AcceptanceContext, evaluate_acceptance};
    use crate::subagent::work_store::{WORK_RECORD_VERSION, WorkHeader};
    use crate::work_ops::{CheckExitCode, CheckWorkOutcome, verify_work_header};

    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("inventory.py");
    std::fs::write(&file, "pass").unwrap();
    let mut request = request();
    request.acceptance_policy = WorkAcceptancePolicy::RequirePassed;
    request.acceptance_criteria = vec!["file:inventory.py exists".into(), "请核对说明".into()];
    let mut completed = outcome(SubagentTerminalState::completed("done"));
    completed.receipts.clear();
    let evaluate = || {
        evaluate_acceptance(
            &request.acceptance_criteria,
            &AcceptanceContext::new(root.path(), &[]),
        )
    };
    let check = |request: &WorkRequest, result: WorkResult, require_receipt| {
        let mut run = WorkRecord::new(request.clone(), "parent", None, None, 1);
        if result.execution.is_some() {
            run.version = WORK_RECORD_VERSION;
        }
        run.state = WorkState::Terminal {
            result: Box::new(result),
            terminal_seq: 1,
        };
        verify_work_header(
            &WorkHeader::from_record(&run, "delegate"),
            Some(root.path()),
            None,
            root.path(),
            require_receipt,
        )
    };
    let verify = |result| check(&request, result, true);

    completed.acceptance = Some(evaluate());
    let result = WorkResult::from_outcome(&request, &completed, 1, 2);
    assert!(
        matches!(&result.terminal, WorkTerminal::Failed { error, .. } if error == "acceptance criteria unverified")
    );
    let report = verify(result.clone());
    assert_eq!(report.status, CheckWorkOutcome::Unverifiable);
    assert_eq!(report.exit_code, CheckExitCode::Unverifiable as u8);
    assert!(!report.ok);
    assert_eq!(report.failures[0]["code"], "acceptance_unverified");
    assert_eq!(report.criteria[0].status, "holds");
    assert_eq!(report.criteria[1].status, "unchecked");

    // Old wording with completion evidence remains readable. Neither
    // wording alone can certify a completed execution.
    let mut old = result.clone();
    old.terminal = WorkTerminal::Failed {
        error: "acceptance criteria failed".into(),
        stop_reason: None,
    };
    assert_eq!(verify(old.clone()).status, CheckWorkOutcome::Unverifiable);
    old.execution = None;
    assert_eq!(verify(old).status, CheckWorkOutcome::Fail);
    let mut failed = outcome(SubagentTerminalState::failed(
        "acceptance criteria unverified",
    ));
    failed.receipts.clear();
    failed.acceptance = Some(evaluate());
    assert_eq!(
        verify(WorkResult::from_outcome(&request, &failed, 1, 2)).status,
        CheckWorkOutcome::Fail
    );

    std::fs::remove_file(&file).unwrap();
    assert_eq!(verify(result).status, CheckWorkOutcome::Fail);
    completed.acceptance = Some(evaluate());
    let mixed = WorkResult::from_outcome(&request, &completed, 1, 2);
    assert!(
        matches!(&mixed.terminal, WorkTerminal::Failed { error, .. } if error == "acceptance criteria failed")
    );
    assert_eq!(verify(mixed).status, CheckWorkOutcome::Fail);

    // Offline checks can run without a receipt. A later file cannot
    // retroactively certify a Run whose strict gate never passed.
    request.acceptance_criteria.truncate(1);
    std::fs::create_dir(&file).unwrap();
    completed.acceptance = Some(evaluate_acceptance(
        &request.acceptance_criteria,
        &AcceptanceContext::new(root.path(), &[]),
    ));
    let pending = WorkResult::from_outcome(&request, &completed, 1, 2);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, "pass").unwrap();
    let recheck = check(&request, pending, false);
    assert_eq!(recheck.criteria[0].status, "holds");
    assert_eq!(recheck.status, CheckWorkOutcome::Unverifiable);
}
