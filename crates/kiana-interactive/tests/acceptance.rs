use kiana_interactive::workbench::review;

use kiana_session_core::work_protocol::{
    commands::{AcceptanceKey, WorkCommand, WorkCommandRequest},
    errors::ErrorCode,
    foreground::{AcceptanceView, GateOutcome, SpecTestConflict, Verdict, WorkLifecycle},
    partitions::{AcceptanceSnapshot, GoalContract, WorkHeader},
};
use review::acceptance::{ACCEPTANCE_ACTIONS, AcceptanceBarView, UNVERIFIED_WARNING};
use review::{ReviewAction, work_command_request};
use serde_json::json;

fn header() -> WorkHeader {
    WorkHeader {
        work_uid: "w-1".into(),
        revision: 7,
        owner_epoch: 2,
        contract_hash: "frozen-contract".into(),
        lifecycle: WorkLifecycle::Submitted.into(),
        reference: "work/ref".into(),
        goal_contract: GoalContract {
            objective: "Run the tests".into(),
            intent_revision: 4,
            must_not: vec![],
        },
    }
}

fn snapshot(verdict: Verdict, outcome: GateOutcome) -> AcceptanceSnapshot {
    AcceptanceSnapshot {
        acceptance_key: Some(AcceptanceKey {
            work_uid: "w-1".into(),
            run_id: "r-5".into(),
            submission_seq: 30,
            epoch: 2,
            criteria_version: 3,
            criteria_hash: "criteria".into(),
            base: "base".into(),
            head: "head".into(),
            artifact_digest: "artifact".into(),
            test_source_hash: "test-source".into(),
            env: "env".into(),
            runner_id: "runner".into(),
            verifier_id: None,
            policy_version: 5,
            hash_scheme: "sha256".into(),
        }),
        acceptance: AcceptanceView {
            verdict: Some(verdict.into()),
            gate_outcome: Some(outcome.into()),
            spec_test_conflict: None,
        },
        tested_sha: None,
        accepted_sha: None,
        reasons: vec![],
        findings: vec![],
        decider: None,
        deadline_at_ms: None,
    }
}

#[test]
fn gate_outcomes_and_verdicts_remain_distinct() {
    for (verdict, outcome, expected) in [
        (Verdict::Passed, GateOutcome::Accept, "Accepted by the gate"),
        (Verdict::Failed, GateOutcome::Reject, "Rejected by the gate"),
        (Verdict::Unverified, GateOutcome::StaySubmitted, "Submitted"),
        (
            Verdict::Unverified,
            GateOutcome::Superseded,
            "GateOutcome: Superseded",
        ),
        (
            Verdict::Unverified,
            GateOutcome::NeedsManualReconciliation,
            "GateOutcome: NeedsManualReconciliation",
        ),
        (
            Verdict::SpecTestConflict,
            GateOutcome::SpecTestConflict,
            "Adjudication required",
        ),
        (
            Verdict::Unverifiable,
            GateOutcome::StaySubmitted,
            "Verdict: Unverifiable",
        ),
        (
            Verdict::UserAcceptedUnverified,
            GateOutcome::Accept,
            UNVERIFIED_WARNING,
        ),
    ] {
        let snapshot = snapshot(verdict, outcome);
        let output = AcceptanceBarView {
            snapshot: &snapshot,
        }
        .render(0);
        assert!(output.contains(&format!("Verdict: {}", verdict.as_str())));
        assert!(output.contains(&format!("GateOutcome: {}", outcome.as_str())));
        assert!(output.contains("submission_seq: 30"));
        assert!(output.contains(expected));
        if verdict != Verdict::Passed {
            assert!(!output.contains("Verdict: Passed"));
            assert!(!output.contains("Accepted by the gate"));
        }
    }
}

#[test]
fn conflict_card_binds_frozen_clauses_and_reproduction_evidence() {
    let mut snapshot = snapshot(Verdict::SpecTestConflict, GateOutcome::SpecTestConflict);
    snapshot.acceptance.spec_test_conflict = Some(SpecTestConflict {
        frozen_clause_refs: vec!["frozen-clause/12\x1b[31m".into()],
        reproduction_evidence_refs: vec!["evidence/repro/3".into()],
    });
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    let output = view.render(0);
    assert!(output.contains("User adjudication required"));
    assert!(!output.contains("Accepted"));
    assert!(!output.contains("Passed"));
    assert!(
        !view
            .actions(0)
            .any(|action| action == WorkCommand::AcceptanceAcceptUnverified)
    );
    insta::assert_snapshot!("spec_test_conflict", output);
}

#[test]
fn warns_when_tested_and_accepted_revisions_differ() {
    let mut snapshot = snapshot(Verdict::Passed, GateOutcome::Accept);
    snapshot.tested_sha = Some("tested\x1b[31m".into());
    snapshot.accepted_sha = Some("landed\u{202e}".into());
    let output = AcceptanceBarView {
        snapshot: &snapshot,
    }
    .render(0);
    assert!(output.contains("tested_sha != accepted_sha"));
    assert!(output.contains("tested_sha: tested"));
    assert!(output.contains("accepted_sha: landed"));
    assert!(!output.contains('\x1b'));
    assert!(!output.contains('\u{202e}'));
    snapshot.tested_sha = snapshot.accepted_sha.clone();
    let output = AcceptanceBarView {
        snapshot: &snapshot,
    }
    .render(0);
    assert!(!output.contains("tested_sha != accepted_sha"));
}

#[test]
fn exactly_five_actions_send_cas_through_work_command() {
    let snapshot = snapshot(Verdict::Unverified, GateOutcome::StaySubmitted);
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    assert_eq!(view.actions(0).collect::<Vec<_>>(), ACCEPTANCE_ACTIONS);
    let header = header();
    for action in ACCEPTANCE_ACTIONS {
        let payload = json!({"reason_code": "manual_review", "evidence_refs": ["evidence/1"]});
        let candidate = view
            .begin_action(action, &header, payload, "write-key", 0)
            .unwrap();
        let command = match candidate {
            ReviewAction::Ready(command) => command,
            ReviewAction::Confirm(mut confirmation) => {
                assert!(
                    view.confirm(&mut confirmation, &header, 0)
                        .unwrap()
                        .is_none()
                );
                view.confirm(&mut confirmation, &header, 0)
                    .unwrap()
                    .unwrap()
            }
        };
        let wire = work_command_request("rpc", &command).unwrap();
        assert_eq!(wire.method, "work.command");
        let sent: WorkCommandRequest = wire.decode_params().unwrap();
        assert_eq!(sent.command, action);
        assert_eq!(sent.acceptance_key, snapshot.acceptance_key);
        assert_eq!(sent.expected_revision, Some(7));
        assert_eq!(sent.expected_owner_epoch, Some(2));
        assert_eq!(sent.idempotency_key, "write-key");
    }
    assert!(matches!(
        view.begin_action(WorkCommand::PlanReject, &header, json!({}), "write-key", 0),
        Err(ErrorCode::InvalidParams)
    ));
}

#[test]
fn accept_unverified_is_explicit_single_use_and_does_not_update_rendering() {
    let snapshot = snapshot(Verdict::Unverified, GateOutcome::StaySubmitted);
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    let header = header();
    let action = WorkCommand::AcceptanceAcceptUnverified;
    let ReviewAction::Confirm(mut confirmation) = view
        .begin_action(
            action,
            &header,
            json!({"confirm": true, "reason_code": "manual_review"}),
            "write",
            0,
        )
        .unwrap()
    else {
        panic!("missing confirmation")
    };
    assert!(confirmation.render().contains(UNVERIFIED_WARNING));
    assert_eq!(view.confirm(&mut confirmation, &header, 0).unwrap(), None);
    assert!(confirmation.render().contains("Confirm 2/2"));
    let command = view
        .confirm(&mut confirmation, &header, 0)
        .unwrap()
        .unwrap();
    assert_eq!(command.payload["confirm"], true);
    assert_eq!(command.command, action);
    assert_eq!(view.confirm(&mut confirmation, &header, 0).unwrap(), None);
    assert!(view.render(0).contains("Verdict: Unverified"));
}

#[test]
fn expired_or_changed_submissions_cancel_pending_overrides() {
    let mut snapshot = snapshot(Verdict::Unverified, GateOutcome::StaySubmitted);
    snapshot.deadline_at_ms = Some(100);
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    let header = header();
    let action = WorkCommand::AcceptanceAcceptUnverified;
    let ReviewAction::Confirm(mut confirmation) = view
        .begin_action(
            action,
            &header,
            json!({"reason_code": "manual_review"}),
            "write",
            99,
        )
        .unwrap()
    else {
        panic!("missing confirmation")
    };
    assert!(
        view.confirm(&mut confirmation, &header, 99)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        view.confirm(&mut confirmation, &header, 100),
        Err(ErrorCode::Conflict)
    );
    assert!(view.render(100).contains("stale_unverified"));
    assert!(!view.actions(100).any(|candidate| candidate == action));
    let mut changed = header.clone();
    changed.owner_epoch += 1;
    let ReviewAction::Confirm(mut confirmation) = view
        .begin_action(
            action,
            &header,
            json!({"reason_code": "manual_review"}),
            "again",
            99,
        )
        .unwrap()
    else {
        panic!("missing confirmation")
    };
    assert_eq!(
        view.confirm(&mut confirmation, &changed, 99),
        Err(ErrorCode::Conflict)
    );
}

#[test]
fn missing_or_mismatched_acceptance_key_fails_locally() {
    let mut snapshot = snapshot(Verdict::Unverified, GateOutcome::StaySubmitted);
    let header = header();
    let action = WorkCommand::AcceptanceSubmit;
    snapshot.acceptance_key.as_mut().unwrap().work_uid = "other".into();
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    assert!(matches!(
        view.begin_action(action, &header, json!({}), "write", 0),
        Err(ErrorCode::InvalidParams)
    ));
    snapshot.acceptance_key = None;
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    assert!(view.actions(0).next().is_none());
    assert!(matches!(
        view.begin_action(action, &header, json!({}), "write", 0),
        Err(ErrorCode::InvalidParams)
    ));
}

#[test]
fn contradictory_conflict_projection_cannot_show_a_pass_or_offer_actions() {
    let mut snapshot = snapshot(Verdict::Passed, GateOutcome::Accept);
    snapshot.acceptance.spec_test_conflict = Some(SpecTestConflict {
        frozen_clause_refs: vec!["clause/4".into()],
        reproduction_evidence_refs: vec!["evidence/5".into()],
    });
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    let output = view.render(0);
    assert!(output.contains("User adjudication required"));
    assert!(!output.contains("Passed"));
    assert!(!output.contains("Accepted"));
    assert!(view.actions(0).next().is_none());
}

#[test]
fn proof_and_unverified_override_require_evidence_and_reason_respectively() {
    let snapshot = snapshot(Verdict::Unverified, GateOutcome::StaySubmitted);
    let view = AcceptanceBarView {
        snapshot: &snapshot,
    };
    for action in [
        WorkCommand::AcceptanceProve,
        WorkCommand::AcceptanceAcceptUnverified,
    ] {
        assert!(matches!(
            view.begin_action(action, &header(), json!({"confirm": true}), "write", 0),
            Err(ErrorCode::InvalidParams)
        ));
    }
}
