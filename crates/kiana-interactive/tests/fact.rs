use kiana_interactive::workbench::review;

use kiana_session_core::work_protocol::partitions::{FactState, FactVersion};
use review::fact::{FactListView, FactRow};

fn version(version: u64, state: FactState, needs_review: bool) -> FactVersion {
    FactVersion {
        fact_id: "f-5".into(),
        version,
        state: state.into(),
        needs_review,
        evidence_refs: vec![format!("ev-{version}")],
    }
}

#[test]
fn fact_versions_and_needs_review() {
    let historical = version(1, FactState::Historical, false);
    let current = version(2, FactState::Current, false);
    let unknown = version(3, FactState::Unknown, true);
    let rows = [
        FactRow {
            fact: &historical,
            confidence: Some("Inferred"),
            unknown_reason: None,
            review_reason: None,
        },
        FactRow {
            fact: &current,
            confidence: Some("Observed"),
            unknown_reason: None,
            review_reason: None,
        },
        FactRow {
            fact: &unknown,
            confidence: None,
            unknown_reason: Some("EventGap"),
            review_reason: Some("Recover missing evidence\x1b[31m"),
        },
    ];
    let mut view = FactListView {
        rows: &rows,
        include_history: false,
    };
    assert!(!view.render().contains("v1"));
    view.include_history = true;
    let output = view.render();
    assert!(!output.contains("Failed"));
    assert!(!output.contains('\x1b'));
    insta::assert_snapshot!("version_history", output);
}

#[test]
fn missing_review_reason_uses_actionable_guidance() {
    let fact = version(1, FactState::Unknown, true);
    let rows = [FactRow {
        fact: &fact,
        confidence: None,
        unknown_reason: None,
        review_reason: None,
    }];
    let output = FactListView {
        rows: &rows,
        include_history: true,
    }
    .render();
    assert!(output.contains("UnknownReason: Unavailable"));
    assert!(output.contains("NeedsReview: Recheck this version against its source evidence"));
}
