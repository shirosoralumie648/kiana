use crate::background::closeout::PermissionWindow;

use super::{BudgetLedger, WorkBudgetStatus, WorkProjectError};

fn status(limit_usd: f64, spent_usd: f64, reserved_usd: f64) -> WorkBudgetStatus {
    WorkBudgetStatus {
        limit_usd,
        spent_usd,
        reserved_usd,
        warning: false,
    }
}

fn expect_budget_error(result: Result<(), WorkProjectError>) -> String {
    match result {
        Err(WorkProjectError::Budget(message)) => message,
        other => panic!("expected budget error, got {other:?}"),
    }
}

#[test]
fn remaining_budget_subtracts_spent_and_reserved() {
    let status = status(10.0, 2.5, 1.5);
    assert!((status.remaining_usd() - 6.0).abs() < 1e-9);
    assert!(status.allows_new_paid_call());
    let described = status.describe_remaining();
    assert!(described.contains("剩余额度：6.0000 USD"));
    assert!(described.contains("上限 10.0000"));
    assert!(described.contains("已花 2.5000"));
    assert!(described.contains("已预留 1.5000"));
}

#[test]
fn remaining_budget_suppresses_float_noise_and_never_goes_negative() {
    let committed = status(0.3, 0.1, 0.19999999999999998);
    assert_eq!(committed.remaining_usd(), 0.0);
    assert!(!committed.allows_new_paid_call());

    let overspent = status(1.0, 2.0, 0.5);
    assert_eq!(overspent.remaining_usd(), 0.0);
    assert!(!overspent.allows_new_paid_call());

    let zero_limit = status(0.0, 0.0, 0.0);
    assert_eq!(zero_limit.remaining_usd(), 0.0);
    assert!(!zero_limit.allows_new_paid_call());
}

#[test]
fn open_permission_and_remaining_budget_allow_new_paid_call() {
    let status = status(5.0, 1.0, 0.0);
    assert!(
        status
            .ensure_new_paid_call(PermissionWindow::Open, 100)
            .is_ok()
    );
}

#[test]
fn until_permission_allows_before_expiry_and_rejects_at_expiry() {
    let status = status(5.0, 1.0, 0.0);
    let permission = PermissionWindow::Until {
        expires_at_ms: 1_000,
    };
    assert!(status.ensure_new_paid_call(permission, 999).is_ok());

    let message = expect_budget_error(status.ensure_new_paid_call(permission, 1_000));
    assert!(message.contains("closeout policy does not allow new paid calls"));
    assert!(message.contains("到期"));
}

#[test]
fn closed_permission_windows_reject_new_paid_calls_even_with_budget() {
    let status = status(100.0, 0.0, 0.0);
    for permission in [
        PermissionWindow::AwaitingChoice,
        PermissionWindow::UntilStartedCallsFinish,
        PermissionWindow::Stopped,
    ] {
        let message = expect_budget_error(status.ensure_new_paid_call(permission, 10));
        assert!(message.contains("closeout policy does not allow new paid calls"));
    }
}

#[test]
fn exhausted_budget_rejects_new_paid_call_when_permission_is_open() {
    let status = status(2.0, 2.0, 0.0);
    let message = expect_budget_error(status.ensure_new_paid_call(PermissionWindow::Open, 10));
    assert!(message.contains("remaining budget does not allow a new paid call"));
    assert!(!message.contains("0 元"));
}

#[test]
fn review_trial_six_unknown_allocations_keep_their_shared_reservations() {
    let mut ledger = BudgetLedger::new(0.60, None).unwrap();
    for _ in 0..6 {
        ledger.ensure_available(&[0.09]).unwrap();
        let _hold = ledger.hold(0.09);
    }
    assert!((ledger.exposure() - 0.54).abs() < 1e-9);
    assert!(ledger.ensure_available(&[0.09]).is_err());
}
