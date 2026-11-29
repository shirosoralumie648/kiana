use kiana_json::js_object::stringify;
use kiana_session_core::work_protocol::envelope::{EVENT_FIELDS, EventEnvelope, Frame};
use kiana_session_core::work_protocol::errors::ErrorCode;
use kiana_session_core::work_protocol::foreground::{
    DeltaEvent, ForegroundDelta, ForegroundEvent, ForegroundReplay, ForegroundSnapshot,
    ReplayEffect,
};
use kiana_session_core::work_protocol::framing::{FramingParser, encode_frame};
use serde::Serialize;
use serde_json::{Value, json};

const NORMAL: &str = include_str!("../../../protocol/fixtures/replay/normal.jsonl");
const UNKNOWN: &str = include_str!("../../../protocol/fixtures/replay/unknown.jsonl");

fn recorded(fixture: &str, line: usize) -> EventEnvelope {
    let value = serde_json::from_str(fixture.lines().nth(line).unwrap()).unwrap();
    let Frame::Event(event) = Frame::decode(value).unwrap() else {
        panic!("expected event envelope");
    };
    event
}

fn encode(value: &impl Serialize) -> String {
    stringify(&serde_json::to_value(value).unwrap())
}

fn foreground_fixture() -> (EventEnvelope, [EventEnvelope; 3]) {
    let snapshot = recorded(NORMAL, 0);
    let normal = recorded(NORMAL, 1);
    let mut events: Vec<DeltaEvent> = normal.decode_payload::<ForegroundDelta>().unwrap().events;
    let mut unknown = recorded(UNKNOWN, 2)
        .decode_payload::<ForegroundDelta>()
        .unwrap()
        .events
        .remove(0);
    unknown.seq = 6;
    events.push(unknown);
    let mut from_seq = 0;
    let deltas = std::array::from_fn(|index| {
        let to_seq = from_seq + 2;
        let mut envelope = normal.clone();
        envelope.seq = to_seq;
        envelope.watermark = to_seq;
        envelope.payload = serde_json::to_value(ForegroundDelta {
            from_seq,
            to_seq,
            events: events[index * 2..index * 2 + 2].to_vec(),
        })
        .unwrap();
        from_seq = to_seq;
        envelope
    });
    (snapshot, deltas)
}

#[test]
fn golden_roundtrip() {
    let (snapshot, deltas) = foreground_fixture();
    let typed: ForegroundSnapshot = snapshot.decode_payload().unwrap();
    assert_eq!(encode(&typed), stringify(&snapshot.payload));
    assert_eq!(
        encode_frame(&snapshot).unwrap().trim_end(),
        NORMAL.lines().next().unwrap()
    );
    assert_eq!(
        encode_frame(&recorded(NORMAL, 1)).unwrap().trim_end(),
        NORMAL.lines().nth(1).unwrap()
    );

    let mut parser = FramingParser::default();
    let mut replay = ForegroundReplay::default();
    for frame in std::iter::once(&snapshot).chain(&deltas) {
        let expected = encode(frame);
        assert_eq!(encode_frame(frame).unwrap(), format!("{expected}\n"));
        let [decoded]: [_; 1] = parser
            .push(format!("{expected}\n").as_bytes())
            .try_into()
            .unwrap();
        let decoded = decoded.unwrap();
        let values = decoded.as_object().unwrap();
        assert!(
            ["seq", "watermark", "owner_epoch"]
                .iter()
                .all(|key| values[*key].is_u64())
        );
        assert!(
            values
                .keys()
                .map(String::as_str)
                .eq(std::iter::once("v").chain(EVENT_FIELDS))
        );
        assert_eq!(stringify(&decoded), expected);
        assert_eq!(replay.receive_frame(decoded, 1), Ok(ReplayEffect::Applied));
    }
    parser.finish().unwrap();

    for (delta, to_seq) in deltas.iter().zip([2, 4, 6]) {
        let typed: ForegroundDelta = delta.decode_payload().unwrap();
        assert_eq!(typed.to_seq, to_seq);
        let text = encode(&typed);
        assert!(text.starts_with(&format!(
            r#"{{"from_seq":{},"to_seq":{to_seq},"events":["#,
            to_seq - 2
        )));
        assert_eq!(text, stringify(&delta.payload));
        assert_eq!(
            serde_json::from_str::<ForegroundDelta>(&text).unwrap(),
            typed
        );
    }
    assert_eq!(replay.snapshot().unwrap().watermark_seq, 6);
    assert_eq!(replay.unknown_event_count, 1);

    let mut replay = ForegroundReplay::default();
    replay.receive(snapshot.clone(), 1).unwrap();
    let mut gap = deltas[0].clone();
    gap.payload["events"][0]["seq"] = json!(7);
    assert_eq!(replay.receive(gap, 2), Err(ErrorCode::ResyncRequired));
    assert!(replay.is_read_only("w_01"));

    let mut unsupported = snapshot;
    unsupported.schema_version = 2;
    let mut replay = ForegroundReplay::default();
    assert_eq!(
        replay.receive(unsupported, 1),
        Err(ErrorCode::UnsupportedSchema)
    );
    assert!(replay.is_read_only("w_01"));
}

#[test]
fn envelope_fields() {
    let mut envelope = recorded(NORMAL, 0);
    envelope.event_type = "work.future_event".to_owned();
    envelope.work_uid = "w_01".to_owned();
    envelope.contract_hash = "contract_01".to_owned();
    envelope.seq = 9;
    envelope.watermark = 11;
    envelope.owner_epoch = 7;
    let expected = [
        "schema_version",
        "kind",
        "type",
        "work_uid",
        "contract_hash",
        "revision",
        "owner_epoch",
        "seq",
        "watermark",
        "origin",
        "ids",
        "invalidates",
        "evidence_refs",
        "payload",
        "trace_id",
    ];
    assert_eq!(EVENT_FIELDS, expected);

    let encoded = Frame::Event(envelope.clone()).encode().unwrap();
    let value: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(value["seq"].as_u64(), Some(9));
    assert_eq!(value["watermark"].as_u64(), Some(11));
    assert_eq!(value["owner_epoch"].as_u64(), Some(7));
    let values = value.as_object().unwrap();
    assert_eq!(
        values
            .keys()
            .skip(1)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        Frame::decode(value.clone()).unwrap(),
        Frame::Event(envelope)
    );

    for key in expected {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<EventEnvelope>(missing.clone()).is_err(),
            "{key}"
        );
        assert!(Frame::decode(missing).is_err(), "{key}");
    }
    for key in ["seq", "watermark", "owner_epoch"] {
        let mut malformed = value.clone();
        malformed[key] = json!(value[key].as_u64().unwrap().to_string());
        assert!(Frame::decode(malformed).is_err(), "{key}");
    }
}

#[test]
fn event_variants() {
    let (snapshot, deltas) = foreground_fixture();
    let mut replay = ForegroundReplay::default();
    replay.receive(snapshot, 1).unwrap();
    let mut types = Vec::new();
    for delta in deltas {
        let typed: ForegroundDelta = delta.decode_payload().unwrap();
        for event in typed.events {
            let decoded = event.typed().unwrap();
            if let Some(decoded) = &decoded {
                assert_eq!(
                    serde_json::from_str::<ForegroundEvent>(&encode(decoded)).unwrap(),
                    *decoded
                );
            }
            types.push(match decoded {
                Some(ForegroundEvent::FocusChanged(_)) => "focus_changed",
                Some(ForegroundEvent::EntryAppended(_)) => "entry_appended",
                Some(ForegroundEvent::InboxAdded(_)) => "inbox_added",
                Some(ForegroundEvent::InboxRead(_)) => "inbox_read",
                Some(ForegroundEvent::ReceiptStatusChanged(_)) => "receipt_status_changed",
                None => "future_delta",
            });
        }
        replay.receive(delta, 2).unwrap();
    }
    assert_eq!(
        types,
        [
            "focus_changed",
            "entry_appended",
            "inbox_added",
            "inbox_read",
            "receipt_status_changed",
            "future_delta",
        ]
    );
    assert_eq!(replay.unknown_event_count, 1);
    assert_eq!(replay.snapshot().unwrap().watermark_seq, 6);
    assert_eq!(replay.lane_seq("w_01"), Some(6));
}
