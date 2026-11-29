use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    errors::ErrorCode,
    partitions::{HandoffPacket, WorkReadParams},
};
use operations::{
    handoff::{HANDOFF_READ_SECONDS, HandoffView, decode_handoff},
    i18n::Locale,
};
use serde_json::{Value, json};

fn wire() -> Value {
    json!({
        "state": "Submitted", "severity": "P1", "summary": "Watermark advanced.",
        "completed": ["Verified the snapshot"], "outstanding": ["Check the worker"],
        "risks": ["Time bound"], "unknowns": ["Remote health"],
        "next_steps": ["Open the receipt"], "assumptions": ["Snapshot scope is local"],
        "evidence": [{"evidence_id": "e1", "status": "Available", "observed_version": "sha1",
            "source_version": "v1", "verdict": "Verified"}],
        "do_nothing": "Wait for the next update", "source_version": "v1"
    })
}

#[test]
fn five_segments_include_all_fields() {
    assert_eq!(HANDOFF_READ_SECONDS, 60);
    let packet: HandoffPacket = serde_json::from_value(wire()).unwrap();
    let segments = HandoffView::new(&packet).unwrap().sections(Locale::En);
    for (section, fields) in segments.iter().zip([
        vec!["Submitted", "P1", "v1"],
        vec!["Watermark advanced."],
        vec!["Verified the snapshot", "Check the worker", "e1", "sha1"],
        vec!["Time bound", "Remote health", "Snapshot scope is local"],
        vec!["Open the receipt", "Wait for the next update"],
    ]) {
        for field in fields {
            assert!(section.join("\n").contains(field));
        }
    }
}

#[test]
fn incomplete_packets_fail_closed() {
    let mut missing = wire();
    missing.as_object_mut().unwrap().remove("unknowns");
    assert_eq!(decode_handoff(missing), Err(ErrorCode::HandoffIncomplete));
    for (field, invalid) in [
        ("do_nothing", Value::Null),
        ("summary", json!("\u{001b}]0;secret\u{0007}")),
        ("evidence", json!([])),
        ("source_version", json!("different")),
        ("completed", json!(["one", "two"])),
        ("unknowns", json!([" "])),
    ] {
        let mut value = wire();
        value[field] = invalid;
        let packet: HandoffPacket = serde_json::from_value(value).unwrap();
        assert_eq!(
            HandoffView::new(&packet).err(),
            Some(ErrorCode::HandoffIncomplete),
            "{field}"
        );
    }
}

#[test]
fn handoff_read_uses_shared_partition() {
    let params = WorkReadParams {
        work_uid: "w1".into(),
        page: Default::default(),
    };
    let read = HandoffView::read("id", &params).unwrap();
    assert_eq!(read.method, "handoff.get");
    assert_eq!(read.decode_params::<WorkReadParams>().unwrap(), params);
}
