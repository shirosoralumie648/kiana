use super::compare::compare;
use super::*;
use crate::subagent::result::sha256_json;
use crate::subagent::work::{WorkRequest, WorkResult, WorkTerminal};
use crate::subagent::work_store::{WorkRecord, WorkState};
use serde_json::json;

fn header() -> WorkHeader {
    serde_json::from_value(json!({
        "workUid":"fixture","workId":1,"conversationId":"owner","ownerConversationId":"owner","objective":"monthly report",
        "defaultProfile":"worker","state":"open","createdAtMs":0,"updatedAtMs":1,"createdBy":"user",
        "control":{"steps":[{"node_id":"export","title":"Export"},{"node_id":"test","title":"Test"}]}
    })).unwrap()
}

fn add_run(header: &mut WorkHeader, id: &str, fields: Vec<Option<Value>>) {
    let request: WorkRequest = serde_json::from_value(json!({
        "protocol":1,"workId":1,"runId":id,"profile":"worker","prompt":"report","mode":"task",
        "approval":"headless","recovery":"fail","acceptancePolicy":"report_only","depth":1,
        "readOnly":true,"resumable":false
    }))
    .unwrap();
    let mut run = WorkRecord::new(request, "owner", None, None, 1);
    let evidence = fields
        .into_iter()
        .enumerate()
        .map(|(i, content)| {
            let output = content.map(|data| json!({"structuredContent":data}));
            WorkEvidence {
                seq: i as u64 + 1,
                tool: if i % 2 == 0 { "bash" } else { "read" }.into(),
                tool_call_id: Some(format!("{id}-{i}")),
                args_sha256: sha256_json(&Value::Null),
                output_sha256: sha256_json(output.as_ref().unwrap_or(&Value::Null)),
                arguments: None,
                output,
                args_artifact: None,
                output_artifact: None,
                status: if i % 5 == 0 { "failed" } else { "succeeded" }.into(),
                failure_stage: None,
                host_builtin: None,
                signed_receipt: None,
            }
        })
        .collect();
    run.run_seq = header.runs.len() as u64 + 1;
    run.state = WorkState::Terminal {
        result: Box::new(WorkResult {
            protocol: 1,
            execution: None,
            work_id: run.work_id,
            run_id: Some(run.run_id.clone()),
            terminal: WorkTerminal::Success { output: None },
            usage: Default::default(),
            acceptance: None,
            evidence,
            receipt_scopes: vec![],
            session_file: None,
            isolation: None,
            review_gate: None,
            started_at_ms: 1,
            finished_at_ms: 2,
        }),
        terminal_seq: 1,
    };
    header.runs.insert(id.into(), run);
}

fn location(run: &str, sequence: u64) -> HistoryLocation {
    HistoryLocation {
        run_id: run.into(),
        sequence,
    }
}

#[test]
fn history_groups_twelve_interleaved_calls_without_losing_originals() {
    let mut header = header();
    add_run(
        &mut header,
        "old",
        (1..=12).map(|n| Some(json!({"ordinal":n}))).collect(),
    );
    let notes: Vec<_> = (1..=12)
        .map(|n| HistoryNote {
            location: location("old", n),
            goals: if n == 12 {
                vec!["export".into(), "test".into()]
            } else if n % 2 == 0 {
                vec!["test".into()]
            } else {
                vec!["export".into()]
            },
            explanation: if n == 6 {
                "Download failed; then retried."
            } else {
                "Observed operation"
            }
            .into(),
        })
        .chain([HistoryNote {
            location: location("foreign", 2),
            goals: vec!["export".into()],
            explanation: "deployed".into(),
        }])
        .collect();
    let mut overlay = HistoryOverlay::default();
    overlay.revise(notes.clone()).unwrap();
    let mut corrected = notes;
    corrected[5].explanation = "Dependency download failed.".into();
    overlay.revise(corrected).unwrap();
    let first = project(&header, &overlay, Some(1), None).unwrap();
    let current = project(&header, &overlay, None, None).unwrap();
    assert_eq!(
        first.timeline[5].explanation.as_deref(),
        Some("Download failed; then retried.")
    );
    assert_eq!(
        current.timeline[5].explanation.as_deref(),
        Some("Dependency download failed.")
    );
    assert_eq!(current.timeline[11].groups.len(), 2);
    assert_eq!(current.unresolved_notes, vec![location("foreign", 2)]);
    for (i, event) in current.timeline.iter().enumerate() {
        let retained = evidence(&header, &event.location).unwrap();
        assert_eq!(
            entry_output(retained, None).unwrap()["structuredContent"]["ordinal"],
            i + 1
        );
    }
    assert!(evidence(&header, &location("old", 13)).is_none());
    let failed = current
        .timeline
        .iter()
        .find(|e| e.status == "failed" && e.groups.iter().any(|g| g == "test"))
        .unwrap();
    assert_eq!(failed.location.sequence, 6);
    println!("history recovered=12/12 shared=1 invalid_reference=1 second_goal_failure_sequence=6");
}

fn step(id: &str, order: u32, field: ComparisonField, a: &[u64], b: &[u64]) -> ComparisonStep {
    ComparisonStep {
        id: id.into(),
        parent: None,
        order,
        field,
        before: a.iter().map(|&n| location("a", n)).collect(),
        after: b.iter().map(|&n| location("b", n)).collect(),
    }
}

#[test]
fn comparisons_report_first_fields_ignore_parallel_order_and_admit_missing_original() {
    use ComparisonField::*;
    use std::time::Instant;
    for kind in 0..4 {
        let mut header = header();
        add_run(
            &mut header,
            "a",
            vec![
                Some(json!({"regions":["eu","us"],"timestamp":1})),
                Some(json!({"filterMode":"include"})),
                Some(json!({"checkStatus":"pass"})),
            ],
        );
        let plan = if kind == 0 {
            vec!["eu"]
        } else {
            vec!["us", "eu"]
        };
        let filter = if kind == 1 { "exclude" } else { "include" };
        let b = match kind {
            1 => vec![
                Some(json!({"regions":plan})),
                None,
                Some(json!({"filterMode":filter})),
                Some(json!({"checkStatus":"pass"})),
            ],
            2 => vec![
                Some(json!({"regions":plan})),
                Some(json!({"checkStatus":"pass"})),
                Some(json!({"filterMode":filter})),
            ],
            3 => vec![
                Some(json!({"regions":plan})),
                None,
                Some(json!({"checkStatus":"pass"})),
            ],
            _ => vec![
                Some(json!({"regions":plan})),
                Some(json!({"filterMode":filter})),
                Some(json!({"checkStatus":"pass"})),
            ],
        };
        add_run(&mut header, "b", b);
        let mut request = ComparisonRequest {
            before_run: "a".into(),
            after_run: "b".into(),
            before_input_version: "data-v4".into(),
            after_input_version: "data-v4".into(),
            steps: vec![
                step("plan", 0, Regions, &[1], &[1]),
                step(
                    "filter",
                    1,
                    FilterMode,
                    &[2],
                    match kind {
                        1 => &[2, 3],
                        2 => &[3],
                        _ => &[2],
                    },
                ),
                step(
                    "acceptance",
                    1,
                    CheckStatus,
                    &[3],
                    match kind {
                        1 => &[4],
                        2 => &[2],
                        _ => &[3],
                    },
                ),
            ],
        };
        let start = Instant::now();
        let result = serde_json::to_value(compare(&header, &request, None).unwrap()).unwrap();
        let expected = match kind {
            0 => json!(["plan"]),
            1 => json!(["filter"]),
            _ => json!([]),
        };
        assert_eq!(result["firstObserved"], expected);
        if kind == 3 {
            assert!(
                result["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["state"] == "field_unavailable")
            );
        }
        println!(
            "comparison={kind} first={expected} latency_ns={} provider_calls=0",
            start.elapsed().as_nanos()
        );
        request.after_input_version = "data-v5".into();
        assert_eq!(
            serde_json::to_value(compare(&header, &request, None).unwrap()).unwrap()["state"],
            "input_versions_incomparable"
        );
    }
}
