use super::*;

#[test]
fn approval_presence_is_correlated_and_read_only() {
    let query = WorkMessage::ApprovalPresenceQuery {
        probe_id: "probe".into(),
        request_id: "request".into(),
        instance_id: "instance".into(),
    };
    let result = WorkMessage::ApprovalPresenceResult {
        probe_id: "probe".into(),
        request_id: "request".into(),
        instance_id: "instance".into(),
        presence: WorkApprovalPresence::Pending,
    };
    for message in [query, result] {
        let MeshWireFrame::StreamChunk { content, .. } = message
            .frame("task")
            .expect("approval presence queries and results must fit a task frame")
        else {
            panic!("stream")
        };
        assert_eq!(
            WorkMessage::parse(&content)
                .expect("the presence chunk must decode back to a work message"),
            message
        );
        let value = kiana_json::parse(&content)
            .expect("presence content must be JSON for correlation field checks");
        assert_eq!(value["probeId"], "probe");
        assert_eq!(value["requestId"], "request");
        assert_eq!(value["instanceId"], "instance");
        assert!(value.get("decision").is_none());
    }
    assert!(WorkMessage::parse(r#"{"type":"approval_presence_result","probeId":"p","requestId":"r","instanceId":"i","presence":"maybe"}"#).is_err());
}

#[test]
fn older_work_decoder_rejects_the_new_query_without_reinterpreting_it() {
    #[derive(Debug, Deserialize)]
    #[serde(
        tag = "type",
        rename_all = "snake_case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    enum LegacyMessage {
        ApprovalCapabilityProbeV2 {},
        ApprovalDecision {
            request_id: String,
            decision: WorkDecision,
        },
    }
    let query = WorkMessage::ApprovalPresenceQuery {
        probe_id: "p".into(),
        request_id: "r".into(),
        instance_id: "v".into(),
    };
    let MeshWireFrame::StreamChunk { content, .. } = query
        .frame("task")
        .expect("the new presence query must frame before legacy decoding")
    else {
        panic!("stream")
    };
    let value = kiana_json::parse(&content)
        .expect("the legacy decoder must receive valid presence query JSON");
    assert!(serde_json::from_value::<LegacyMessage>(value).is_err());
    let legacy = kiana_json::parse(r#"{"type":"approval_capability_probe_v2"}"#)
        .expect("the legacy v2 capability probe fixture must be valid JSON");
    assert!(matches!(
        serde_json::from_value::<LegacyMessage>(legacy),
        Ok(LegacyMessage::ApprovalCapabilityProbeV2 {})
    ));
    let decision =
        kiana_json::parse(r#"{"type":"approval_decision","requestId":"r","decision":"once"}"#)
            .expect("the legacy one-time approval decision fixture must be valid JSON");
    if let Ok(LegacyMessage::ApprovalDecision {
        request_id,
        decision,
    }) = serde_json::from_value::<LegacyMessage>(decision)
    {
        assert_eq!(request_id, "r");
        assert_eq!(decision, WorkDecision::Once);
    } else {
        panic!("legacy decision");
    }
}
