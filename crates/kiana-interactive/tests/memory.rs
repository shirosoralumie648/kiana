use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::partitions::{
    MemoryCandidate, MemoryCandidatesParams, ReadPage,
};
use operations::{i18n::Locale, memory::MemoryCandidatePanel};
use serde_json::json;

#[test]
fn candidate_projection_and_partition() {
    let page: ReadPage<MemoryCandidate> = serde_json::from_value(json!({
        "items": [{"candidate_id": "m1\u{202e}", "state": "Proposed", "source_refs": ["receipt-1"],
            "trust_label": "reviewed", "summary_ref": "summary-1"}],
        "as_of_seq": 4, "etag": "fixture"
    }))
    .unwrap();
    let panel = MemoryCandidatePanel::new("w1", &page);
    let text = panel.render(Locale::En);
    assert!(text.contains("Candidate m1 · Proposed · trust reviewed"));
    assert!(text.contains("Reference: receipt-1"));
    assert!(!text.contains('\u{202e}'));
    let params = MemoryCandidatesParams {
        work_uid: "w1".into(),
        state: None,
        page: Default::default(),
    };
    let request = MemoryCandidatePanel::read("id", &params).unwrap();
    assert_eq!(request.method, "memory_candidates.list");
    assert_eq!(
        request.decode_params::<MemoryCandidatesParams>().unwrap(),
        params
    );
}

#[test]
fn unknown_state_does_not_offer_review() {
    let page: ReadPage<MemoryCandidate> = serde_json::from_value(json!({
        "items": [{"candidate_id": "m1", "state": "Future", "source_refs": [],
            "trust_label": "unknown", "summary_ref": "private"}],
        "as_of_seq": 0, "etag": "fixture"
    }))
    .unwrap();
    let text = MemoryCandidatePanel::new("w1", &page).render(Locale::En);
    assert!(text.contains("Unsupported state"));
    assert!(!text.contains("Approve candidate"));
    assert!(!text.contains("private"));
}
