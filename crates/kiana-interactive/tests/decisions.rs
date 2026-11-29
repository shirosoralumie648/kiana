use kiana_interactive::workbench::review;

use kiana_session::work_d0::{
    intent::{IntentChange, IntentEdit, VersionedClause},
    types::{ClauseId, ConfirmationRef, IntentRevision},
};
use kiana_session_core::work_protocol::{
    foreground::{DynamicRouting, LocalRepair, RoutingStrategy},
    partitions::{DecisionRecord, GoalContract, MustNotChange, MustNotChangeKind},
};
use review::decisions::{DecisionRow, DecisionsView};

fn decision() -> DecisionRecord {
    DecisionRecord {
        decision_id: "d-7".into(),
        work_uid: "w-2".into(),
        round: 3,
        reason_code: "choose_smaller_scope".into(),
        selected_refs: vec!["candidate/1".into()],
        evidence_refs: vec!["ev-1".into()],
        decided_at_ms: 100,
    }
}

fn view<'a>(rows: &'a [DecisionRow<'a>]) -> DecisionsView<'a> {
    DecisionsView {
        rows,
        routing: None,
        local_repair: None,
        goal_contract: None,
        intent_history: &[],
    }
}

#[test]
fn all_seven_decision_states_are_exact_case() {
    let record = decision();
    for state in [
        "Proposed",
        "Ready",
        "Executing",
        "Done",
        "NeedsReview",
        "Superseded",
        "Abandoned",
    ] {
        let rows = [DecisionRow {
            record: &record,
            state: Some(state),
            explanation: None,
        }];
        assert!(view(&rows).render().contains(&format!("d-7 · {state} ·")));
    }
}

#[test]
fn decision_done_is_read_only_and_quotes_to_the_local_composer() {
    let record = decision();
    let rows = [DecisionRow {
        record: &record,
        state: Some("Done"),
        explanation: Some("Keep the current scope.\n\x1b[31mThen inspect the new evidence."),
    }];
    let view = view(&rows);
    let output = view.render();
    for text in [
        "Decision ≠ Execution",
        "Read-only",
        "Quote to input",
        "Steer from input",
    ] {
        assert!(output.contains(text));
    }
    for text in [
        "Run completed",
        "Receipt generated",
        "Accepted",
        "Edit PM",
        "Rewrite PM",
    ] {
        assert!(!output.contains(text));
    }
    assert_eq!(
        view.quote_to_input(0).as_deref(),
        Some("> PM decision d-7\n> Keep the current scope.\n> Then inspect the new evidence.")
    );
    assert!(view.quote_to_input(1).is_none());
    let steer = view
        .steer_to_input(0, "\x1b[31mStay on the parser.")
        .unwrap();
    assert!(steer.ends_with("\n\nStay on the parser."));
    assert!(view.steer_to_input(0, " ").is_none());
    assert!(!output.contains('\x1b'));
}

#[test]
fn dynamic_routing_repair_constraints_and_intent_history_are_visible() {
    let record = decision();
    let rows = [DecisionRow {
        record: &record,
        state: Some("Done"),
        explanation: Some("Repair only the parser"),
    }];
    let routing = DynamicRouting {
        strategy: RoutingStrategy::PmWorkers.into(),
        fallback_reason: Some("Independent checks".into()),
    };
    let repair = LocalRepair {
        scope: vec!["parser.rs".into()],
        generation: 4,
    };
    let contract = GoalContract {
        objective: "Keep the parser compatible".into(),
        intent_revision: 5,
        must_not: vec![
            MustNotChange {
                constraint_id: "compat".into(),
                intent_revision: 5,
                change: MustNotChangeKind::Active.into(),
                constraint: Some("Change the input format".into()),
            },
            MustNotChange {
                constraint_id: "retired".into(),
                intent_revision: 4,
                change: MustNotChangeKind::Tombstone.into(),
                constraint: None,
            },
        ],
    };
    let history = [IntentChange {
        expected: IntentRevision(4),
        confirmation: ConfirmationRef("private-confirmation".into()),
        edit: IntentEdit::Replace {
            target: ClauseId("retired".into()),
            next: VersionedClause::MustNot {
                id: ClauseId("compat".into()),
                text: "Change the input format".into(),
            },
        },
    }];
    let mut view = view(&rows);
    view.routing = Some(&routing);
    view.local_repair = Some(&repair);
    view.goal_contract = Some(&contract);
    view.intent_history = &history;
    let output = view.render();
    assert!(!output.contains("private-confirmation"));
    insta::assert_snapshot!("dynamic_work_decisions", output);
    let routing = DynamicRouting::default();
    view.routing = Some(&routing);
    assert!(view.render().contains("Routing: SingleAgent"));
}
