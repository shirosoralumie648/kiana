use super::*;

fn ticket() -> Ticket {
    serde_json::from_value(json!({
        "id":"handoff", "project":"project", "binding":"private-binding",
        "createdAtMs":1, "updatedAtMs":2, "objective":"private objective",
        "acceptanceCriteria":["file:secret exists"], "state":"queued", "receipt":null
    }))
    .unwrap()
}

fn receipt(lifecycle: &str, run: Option<&str>) -> Receipt {
    serde_json::from_value(json!({
        "workId":1, "workUid":"work-uid", "runId":run,
        "lifecycle":lifecycle, "evidence":0, "phase":null
    }))
    .unwrap()
}

#[test]
fn routing_uses_only_actual_assignment_and_omits_private_fields() {
    let mut item = ticket();
    assert!(routing(&item).is_none());
    item.assignment = Some(
        serde_json::from_value(json!({
            "run":"run-private", "step":"step-private", "attempt":1,
            "member":"负责人", "tools":["read"]
        }))
        .unwrap(),
    );
    let output = routing(&item).unwrap();
    assert_eq!(output, json!({"decision":"团队派工给 负责人"}));
    assert!(!output.to_string().contains("private"));
    item.outdated = true;
    assert!(routing(&item).is_none());
}

#[test]
fn acceptance_requires_current_recorded_verdict_not_criteria_or_checks() {
    let mut item = ticket();
    assert!(acceptance(&item).is_none());
    item.state = State::NeedsReview;
    item.receipt = Some(receipt("accepted", Some("run-1")));
    assert!(acceptance(&item).is_none());
    item.state = State::Accepted;
    item.receipt = Some(receipt("accepted", None));
    assert!(acceptance(&item).is_none());
    item.receipt = Some(receipt("accepted", Some("run-1")));
    assert_eq!(acceptance(&item), Some(json!({"status":"accepted"})));
    item.outdated = true;
    assert!(acceptance(&item).is_none());
    item.outdated = false;
    item.state = State::NeedsReview;
    item.receipt = Some(receipt("rejected", Some("run-1")));
    assert_eq!(acceptance(&item), Some(json!({"status":"rejected"})));
    item.state = State::Failed;
    assert!(acceptance(&item).is_none());
}

#[test]
fn attach_omits_unknown_fields_and_preserves_existing_projection() {
    let mut row = json!({"state":"queued", "acceptanceCriteria":["private"]});
    let mut item = ticket();
    attach(&mut row, &item);
    assert!(row.get("routing").is_none());
    assert!(row.get("acceptance").is_none());
    assert_eq!(row["acceptanceCriteria"][0], "private");
    item.state = State::Accepted;
    item.receipt = Some(receipt("accepted", Some("run-1")));
    attach(&mut row, &item);
    assert_eq!(row["acceptance"]["status"], "accepted");
    assert!(row.get("routing").is_none());
}
