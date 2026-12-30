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
