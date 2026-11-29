use kiana_interactive::workbench::core as workbench;

use std::rc::Rc;

use kiana_session_core::work_protocol::{
    errors::ErrorCode, foreground::ForegroundSnapshot, partitions::ReturnView,
};
use serde_json::{Value, json};
use workbench::{
    local_source::LocalForegroundSource,
    return_view::{ReturnSegment, ReturnViewPanel},
    store::{Workbench, WorkbenchStore},
};

fn wire() -> Value {
    json!({
        "work":{"work_uid":"work-2","evidence_staleness":[
            {"evidence_id":"e-1","status":"Stale","observed_version":"tree-v1","source_version":"tree-v2","verdict":"Unverifiable"},
            {"evidence_id":"e-2","status":"Missing","observed_version":"refs-v1","source_version":"refs-v3","verdict":"Unverifiable"}
        ]},
        "objective":"Ship\x1b[2J change\u{202e}",
        "acceptance":[{
            "acceptance_key":null,"verdict":"Unverified","gate_outcome":"StaySubmitted",
            "tested_sha":null,"accepted_sha":null,"reasons":["EnvironmentDrift"],"findings":[
                {"severity":"P1","message_key":"acceptance.update_test","message_args":["smoke-suite"],"evidence_refs":["e-1"]}
            ],"decider":null,"deadline_at_ms":null,
        }],
        "last_decision":{"decision_id":"d-9","work_uid":"work-2","round":1,"reason_code":"retest",
            "selected_refs":[],"evidence_refs":[],"decided_at_ms":2},
        "unseen_receipts":[{
            "receipt_id":"r-10","work_uid":"work-2","run_id":"run-2","status":"Partial","objective":"Run checks",
            "summary":"Receipt summary stays out of the panel","artifact_refs":[],"evidence_refs":[],
            "unknowns":[],"limitations":[],"started_at_ms":10,"finished_at_ms":21,
        },{
            "receipt_id":"r-4","work_uid":"work-2","run_id":"run-3","status":"Failed","objective":"Reproduce issue",
            "summary":"Second summary","artifact_refs":[],"evidence_refs":[],"unknowns":[],"limitations":[],
            "started_at_ms":1,"finished_at_ms":2,
        }],
        "stale_facts":[{"fact_id":"f-4","version":2,"state":"Historical","needs_review":true,"evidence_refs":["e-2"]}],
        "generated_at_ms":42,
    })
}

#[test]
fn exact_fields_and_four_fixed_segments_match_wire_lists() {
    let authored = wire();
    let decoded: ReturnView = serde_json::from_value(authored.clone()).unwrap();
    let panel = ReturnViewPanel::new(decoded);
    assert_eq!(serde_json::to_value(panel.wire()).unwrap(), authored);
    let keys = authored
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "work",
            "objective",
            "acceptance",
            "last_decision",
            "unseen_receipts",
            "stale_facts",
            "generated_at_ms",
        ]
    );
    let [
        ReturnSegment::UnseenReceipts(receipts),
        ReturnSegment::Acceptance(acceptance),
        ReturnSegment::Environment(evidence),
        ReturnSegment::StaleFacts(facts),
    ] = panel.segments()
    else {
        panic!("ReturnView segments changed order");
    };
    for (value, fixture) in [
        (
            serde_json::to_value(receipts).unwrap(),
            &authored["unseen_receipts"],
        ),
        (
            serde_json::to_value(acceptance).unwrap(),
            &authored["acceptance"],
        ),
        (
            serde_json::to_value(evidence).unwrap(),
            &authored["work"]["evidence_staleness"],
        ),
        (
            serde_json::to_value(facts).unwrap(),
            &authored["stale_facts"],
        ),
    ] {
        assert_eq!(&value, fixture);
    }
}

#[test]
fn return_view_context_and_fixed_segments_have_zero_counts_or_summaries() {
    let authored = wire();
    let panel = ReturnViewPanel::new(serde_json::from_value(authored.clone()).unwrap());
    let lines = panel.render();
    assert_eq!(
        &lines[..3],
        &[
            "Return to work-2",
            "Objective · Ship change",
            "Last decision · d-9 · retest"
        ]
    );
    let headings = lines
        .iter()
        .filter(|line| line.starts_with(['①', '②', '③', '④', '⑤']))
        .collect::<Vec<_>>();
    assert_eq!(
        headings,
        &[
            "① Unseen receipts",
            "② Acceptance obligations",
            "③ Environment diff",
            "④ Stale facts"
        ]
    );
    let rendered = lines.join("\n");
    for banned in [
        "waiting_on_user",
        "since_you_left",
        "model_tokens",
        "unread_count",
        "receipt_count",
        "stale_count",
        "budget_delta",
        "Receipt summary",
        "Second summary",
        "\x1b",
        "\u{202e}",
    ] {
        assert!(!rendered.contains(banned), "{banned}");
        assert!(!authored.as_object().unwrap().contains_key(banned));
    }
    assert!(rendered.contains("f-4 · v2 · Historical · Review required"));
    assert!(rendered.find("r-10").unwrap() < rendered.find("r-4").unwrap());
    insta::assert_snapshot!(rendered);
}

#[tokio::test]
async fn additional_wire_fields_are_rejected_with_zero_model_requests() {
    let input: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let snapshot: ForegroundSnapshot = serde_json::from_value(input["payload"].clone()).unwrap();
    for field in [
        "waiting_on_user",
        "unread_count",
        "receipt_count",
        "stale_count",
        "budget_delta",
        "since_you_left",
        "model_tokens",
    ] {
        let mut result = wire();
        result[field] = json!(1);
        let request_count = Rc::new(std::cell::Cell::new(0));
        let source = LocalForegroundSource::in_memory(snapshot.clone())
            .with_reads(move |_| Ok(json!({"view":result,"as_of_seq":0,"etag":"test"})))
            .with_commands({
                let request_count = request_count.clone();
                move |_| {
                    request_count.set(request_count.get() + 1);
                    Ok(Value::Null)
                }
            });
        let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
        bench.reload_snapshot().await.unwrap();
        assert!(
            matches!(ReturnViewPanel::load(&bench, "work-2").await, Err(error) if error.code == ErrorCode::InvalidParams)
        );
        assert_eq!(request_count.get(), 0);
    }
}
