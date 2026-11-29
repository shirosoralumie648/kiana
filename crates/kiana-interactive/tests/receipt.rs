use kiana_interactive::workbench::review;

use kiana_session_core::work_protocol::{
    foreground::ReceiptStatus,
    partitions::{ReadView, Receipt},
};
use review::receipt::{ReceiptAnnotations, ReceiptCardView};

fn receipt(status: ReceiptStatus) -> ReadView<Receipt> {
    ReadView {
        view: Receipt {
            receipt_id: "receipt-7".into(),
            work_uid: "work-1".into(),
            run_id: "run-2".into(),
            status: status.into(),
            objective: "Inspect coverage".into(),
            summary: "Two fixtures checked\x1b[31m\x1b[0m".into(),
            artifact_refs: vec!["artifact/1".into()],
            evidence_refs: vec!["evidence/2".into()],
            unknowns: vec!["Windows coverage".into()],
            limitations: vec!["Only Linux tested".into()],
            started_at_ms: 1000,
            finished_at_ms: 1100,
        },
        as_of_seq: 71,
        etag: "71".into(),
    }
}

#[test]
fn receipt_fields_and_tri_state_statements() {
    let receipt = receipt(ReceiptStatus::Partial);
    let view = ReceiptCardView {
        receipt: Some(&receipt),
        annotations: ReceiptAnnotations {
            source_version: Some("rev-12"),
            conclusion_kind: Some("PartiallyDelivered"),
            facts: &["Two fixtures passed".into()],
            assumptions: &["Input shape is stable".into()],
            unverified: &["Windows behavior".into()],
        },
    };
    insta::assert_snapshot!("partial_receipt", view.render());
}

#[test]
fn seven_conclusion_kinds_keep_their_own_labels() {
    let receipt = receipt(ReceiptStatus::Completed);
    for conclusion in [
        "Delivered",
        "PartiallyDelivered",
        "Blocked",
        "NeedsInput",
        "Failed",
        "Reverted",
        "Cancelled",
    ] {
        let view = ReceiptCardView {
            receipt: Some(&receipt),
            annotations: ReceiptAnnotations {
                conclusion_kind: Some(conclusion),
                ..Default::default()
            },
        };
        assert!(
            view.render()
                .contains(&format!("conclusion_kind: {conclusion}"))
        );
    }
}

#[test]
fn partial_never_upgrades_to_delivered() {
    let receipt = receipt(ReceiptStatus::Partial);
    let view = ReceiptCardView {
        receipt: Some(&receipt),
        annotations: ReceiptAnnotations {
            conclusion_kind: Some("Delivered"),
            ..Default::default()
        },
    };
    let output = view.render();
    assert!(output.contains("status: Partial"));
    assert!(output.contains("conclusion_kind: Unavailable · Conflicts with Partial status"));
    assert!(!output.contains("Completed"));
}

#[test]
fn missing_receipt_is_explicit() {
    let view = ReceiptCardView {
        receipt: None,
        annotations: Default::default(),
    };
    assert_eq!(view.render(), "Receipt: 未产生 / Not generated");
}
