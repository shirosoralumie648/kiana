//! product_events 的崩溃构建编号与相对偏移契约。

use kiana_telemetry::product_events::{FrameId, ProductBatch, ProductEvent, valid_build_id};
use serde_json::json;

#[test]
fn crash_build_id_is_optional_and_checked() {
    let legacy: ProductEvent =
        serde_json::from_value(json!({"event":"crash","stack":["afafafafafafafaf"]})).unwrap();
    assert_eq!(
        serde_json::to_value(&legacy).unwrap(),
        json!({"event":"crash","stack":["afafafafafafafaf"]})
    );
    let id = "v0.2.0-0123456789abcdef0123456789abcdef01234567-linux-x86_64";
    let event: ProductEvent = serde_json::from_value(json!({
        "event": "crash",
        "stack": ["0000000000001234"],
        "buildId": id,
    }))
    .unwrap();
    assert!(event.validate().is_ok());
    let round = serde_json::to_value(&event).unwrap();
    assert_eq!(round["buildId"], id);
    assert_eq!(round["stack"][0], "0000000000001234");
    let long = "a".repeat(65);
    for bad in [
        "",
        " ",
        "/home/runner",
        "a b",
        "a/b",
        "a\\b",
        "-abc",
        long.as_str(),
    ] {
        let value = json!({"event":"crash","stack":[],"buildId":bad});
        if let Ok(event) = serde_json::from_value::<ProductEvent>(value) {
            assert!(event.validate().is_err(), "buildId {bad:?}");
        }
    }
    assert!(
        serde_json::from_value::<ProductEvent>(json!({
            "event":"install","os":"linux","buildId":"v1"
        }))
        .is_err()
    );
    assert!(
        ProductBatch::new(vec![ProductEvent::Crash {
            stack: vec![],
            build_id: Some("a b".into()),
        }])
        .is_err()
    );
    assert_eq!(FrameId::from_offset(0x1234).as_offset(), 0x1234);
    assert_eq!(
        String::from(FrameId::from_offset(0x1234)),
        "0000000000001234"
    );
}

#[test]
fn build_id_boundaries_match_the_release_tooling() {
    assert!(valid_build_id("a"));
    assert!(valid_build_id("v0.2.0-abc-linux-x86_64"));
    assert!(valid_build_id(&"a".repeat(64)));
    assert!(!valid_build_id(&"a".repeat(65)));
    for bad in ["-a", "_a", ".a", "+a", "a b", "a/b", ""] {
        assert!(!valid_build_id(bad), "buildId {bad:?}");
    }
}
