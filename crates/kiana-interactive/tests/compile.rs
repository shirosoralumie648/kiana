use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::partitions::{
    CompileItemState, CompileReadParams, CompileReport,
};
use operations::{compile::CompileReportView, i18n::Locale};
use serde_json::json;

fn report() -> CompileReport {
    serde_json::from_value(json!({
        "work_uid": "w1", "run_id": "r1", "strategy": "C2_ReFold",
        "cached_input_tokens": 150, "uncached_input_tokens": 20, "thinking_reserve": 16,
        "concord": {"fresh": 2, "patched": 1, "suppressed": 3},
        "invalidation_counts": {"checked": 7, "invalidated": 3},
        "items": [
            {"id": "source-1", "state": "Patched", "reason": "private worker transcript"},
            {"id": "observation-2", "state": "Unknown"},
            {"id": "omission-3", "state": "Suppressed"}
        ],
        "attestation_ref": "att-7"
    }))
    .unwrap()
}

#[test]
fn metadata_only() {
    let report = report();
    let text = CompileReportView::Report {
        report: &report,
        version: Some("v4"),
    }
    .render(Locale::En);
    for entry in [
        "4-Zone strategy: C2_ReFold",
        "cached 150 · uncached 20 · thinking reserve 16",
        "fresh 2 · patched 1 · suppressed 3",
        "checked 7 · invalidated 3",
        "source-1 · Patched",
        "observation-2 · Unknown",
        "omission-3 · Suppressed",
        "Attestation: att-7",
        "Compile version: v4",
    ] {
        assert!(text.contains(entry), "{entry}\n{text}");
    }
    assert!(!text.contains("transcript"));
}

#[test]
fn failure_and_missing_data_are_distinct() {
    let mut report = report();
    report.items[0].state = CompileItemState::Failed.into();
    assert!(
        CompileReportView::Report {
            report: &report,
            version: None
        }
        .render(Locale::En)
        .contains("Model request was NOT sent")
    );
    assert_eq!(
        CompileReportView::CompileFailed.render(Locale::En),
        "Model request was NOT sent"
    );
    assert_eq!(CompileReportView::Unknown.render(Locale::En), "Unknown");
    assert!(
        CompileReportView::Deferred
            .render(Locale::En)
            .starts_with("Unconnected · S5 · ")
    );
}

#[test]
fn compile_read_is_scoped_to_run() {
    let params = CompileReadParams {
        work_uid: "w1".into(),
        run_id: "r1".into(),
        page: Default::default(),
    };
    let request = CompileReportView::read("id", &params).unwrap();
    assert_eq!(request.method, "compile.report");
    assert_eq!(
        request.decode_params::<CompileReadParams>().unwrap(),
        params
    );
}
