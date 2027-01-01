use kiana_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlResponse, ControlResponseFrame, EventProfile,
    InitializeRequest, InitializeResponse, ProtocolCapabilities,
};
use kiana_protocol::permission::PermissionPromptOutcome;
use kiana_protocol::stream_input::{
    StreamInputFrame, StreamInputMessage, UserInputBlock, UserInputContent, UserInputFrame,
    parse_stream_input_frame, parse_stream_input_line,
};
use kiana_protocol::{PROTOCOL_VERSION, ProtocolErrorCode};
use serde_json::json;

#[test]
fn initialize_and_cancellation_acknowledge_the_same_request_id() {
    let request = ControlRequest::from_json_value(&json!({
        "type": "control_request", "requestId": "init-1", "request": {
            "subtype": "initialize", "protocol_version": { "min": "1.0", "max": "1.2" },
            "event_profile": "compact", "opt_out_events": ["hook_started"], "max_line_bytes": 4096
        }
    }))
    .expect("compact initialization must accept the requestId alias");
    let frame = request
        .initialize_response(ProtocolCapabilities {
            multimodal_input: true,
            ..Default::default()
        })
        .expect("a compatible initialize request must yield a response frame");
    assert_eq!(
        frame.to_json_line(),
        concat!(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"init-1","response":{"protocol_version":"1.0","supported_versions":{"min":"1.0","max":"1.0"},"capabilities":{"multimodal_input":true,"work_events":false,"subagent_events":false,"structured_output":false,"experimental":false},"opt_out_events":["hook_started"],"max_line_bytes":4096,"event_profile":"compact"}}}"#,
            "\n"
        )
    );
    let ControlResponse::Success {
        response: Some(payload),
        ..
    } = frame.response()
    else {
        panic!("expected initialization payload");
    };
    let settings: InitializeResponse = serde_json::from_value(payload.clone())
        .expect("the initialization success payload must decode as settings");
    assert_eq!(settings.protocol_version, PROTOCOL_VERSION);
    assert_eq!(settings.event_profile, Some(EventProfile::Compact));
    assert!(settings.capabilities.multimodal_input);
    assert_eq!(settings.max_line_bytes, 4096);
    assert!(settings.includes_event("tool_execution_start"));
    assert!(!settings.includes_event("message_update"));
    assert!(!settings.includes_event("hook_started"));

    let cancel = ControlCancelRequest::from_json_value(&json!({
        "type": "control_cancel_request", "requestId": "permission-2"
    }))
    .expect("requestId must identify the cancellation to acknowledge");
    assert_eq!(
        cancel.acknowledge().to_json_line(),
        concat!(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"permission-2"}}"#,
            "\n"
        )
    );
}

#[test]
fn initialization_preserves_structured_errors_and_legacy_compatibility() {
    let unsupported = ControlRequest::from_json_value(&json!({
        "type": "control_request", "request_id": "init-2", "request": {
            "subtype": "initialize", "protocol_version": { "min": "2.0", "max": "2.10" }
        }
    }))
    .expect("unsupported versions must parse before negotiation");
    let failure = unsupported
        .initialize_response(ProtocolCapabilities::default())
        .expect("an incompatible version must yield a response frame");
    let info = failure
        .error_info()
        .expect("version negotiation failure must carry structured error info");
    assert_eq!(info.code, ProtocolErrorCode::UnsupportedVersion);
    assert_eq!(
        info.details
            .as_ref()
            .expect("failure details must include the requested version range")["requested_versions"]
            ["max"],
        "2.10"
    );
    assert_eq!(
        info.details
            .as_ref()
            .expect("failure details must include the supported version range")["supported_versions"]
            ["min"],
        PROTOCOL_VERSION
    );
    assert_eq!(
        ControlResponseFrame::from_json_value(&failure.to_json_value())
            .expect("the version failure must decode as a control response frame"),
        failure
    );
    assert_eq!(
        parse_stream_input_frame(&failure.to_json_line())
            .expect("the frame parser must accept a serialized version failure"),
        Some(StreamInputFrame::ControlResponse(failure.clone()))
    );
    assert_eq!(
        parse_stream_input_line(&failure.to_json_line())
            .expect("the legacy parser must accept a serialized version failure"),
        Some(StreamInputMessage::ControlResponse(
            failure.response().clone()
        ))
    );
    let malformed = r#"{"type":"control_response","response":{"subtype":"error","request_id":"init-2","error":"legacy","error_info":{"code":"private-token-here"}}}"#;
    let error = parse_stream_input_frame(malformed)
        .expect_err("the frame parser must reject malformed error_info")
        .to_string();
    assert!(error.contains("response.error_info"));
    assert!(!error.contains("private-token-here"));
    assert!(parse_stream_input_line(malformed).is_ok());
}

#[test]
fn result_only_keeps_frames_required_to_complete_the_turn() {
    let request = InitializeRequest {
        event_profile: Some(EventProfile::ResultOnly),
        opt_out_events: vec!["result".into(), "control_response".into()],
        ..InitializeRequest::default()
    };
    let settings = request
        .negotiate(ProtocolCapabilities::default())
        .expect("the result-only profile must negotiate despite opt-outs");
    for event_type in [
        "result",
        "system_init",
        "control_request",
        "control_response",
        "control_cancel_request",
    ] {
        assert!(settings.includes_event(event_type));
    }
    for event_type in ["message_update", "tool_execution_start", "future_event"] {
        assert!(!settings.includes_event(event_type));
    }
    let line = r#"{"type":"control_request","request_id":"init-3","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":"1.0"},"event_profile":"secret-credential"}}"#;
    let error = parse_stream_input_frame(line)
        .expect_err("an unknown event profile must be rejected")
        .to_string();
    assert!(error.contains("request.event_profile"));
    assert!(!error.contains("secret-credential"));
}

#[test]
fn multimodal_user_frame_canonicalizes_query_id_without_exposing_data_in_errors() {
    let alias = r#"{"type":"user","queryId":"turn-2","json_schema":{"type":"object"},"message":{"role":"user","content":[{"type":"text","text":"看看截图"},{"type":"image","media_type":"image/png","data":"aGVsbG8="}]}}"#;
    let frame = parse_stream_input_frame(alias)
        .expect("multimodal user input must accept the queryId alias")
        .expect("text and image input must yield a user frame");
    assert_eq!(
        frame,
        StreamInputFrame::User(UserInputFrame {
            query_id: Some("turn-2".into()),
            json_schema: Some(json!({"type": "object"})),
            content: UserInputContent::Blocks(vec![
                UserInputBlock::Text {
                    text: "看看截图".into()
                },
                UserInputBlock::Image {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into()
                },
            ]),
        })
    );
    assert_eq!(
        frame.to_json_line(),
        alias.replace("queryId", "query_id") + "\n"
    );
    assert_eq!(
        serde_json::from_value::<StreamInputFrame>(frame.to_json_value())
            .expect("serde must decode the normalized multimodal frame"),
        frame
    );
    let malformed = r#"{"type":"user","message":{"role":"user","content":[{"type":"image","media_type":"image/png","data":{"raw":"private-image-data"}}]}}"#;
    let error = parse_stream_input_frame(malformed)
        .expect_err("image data must reject an object in place of a string")
        .to_string();
    assert!(error.contains("message.content[0].data"));
    assert!(!error.contains("private-image-data"));
}

#[test]
fn approval_field_aliases_preserve_canonical_precedence_and_tool_payload() {
    let result = PermissionPromptOutcome::from_json_value(&json!({
        "behavior": "allow",
        "toolUseId": "tool-alias",
        "tool_use_id": "secondary-alias",
        "updated_input": { "tool_use_id": "payload" },
        "updated_permissions": [{ "scope": "session" }]
    }))
    .expect("approval must accept alternate tool and update field names");
    assert_eq!(
        result
            .to_json_value()
            .expect("approval with aliased updates must serialize canonically"),
        json!({
            "behavior": "allow", "toolUseID": "tool-alias", "updatedInput": { "tool_use_id": "payload" },
            "updatedPermissions": [{ "scope": "session" }]
        })
    );
    let result = PermissionPromptOutcome::from_json_value(&json!({
        "behavior": "deny", "message": "blocked", "toolUseID": null, "tool_use_id": "alias"
    }))
    .expect("denial must accept a null toolUseID alongside its alias");
    assert!(
        result
            .to_json_value()
            .expect("denial with a null canonical tool ID must serialize")["toolUseID"]
            .is_null()
    );
}
