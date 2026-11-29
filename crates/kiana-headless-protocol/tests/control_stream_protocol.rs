use kiana_headless_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
    normalize_request_id_aliases,
};
use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_headless_protocol::stream_input::{
    StreamInputError, StreamInputMessage, UserContent, parse_stream_input_line,
};
use kiana_json::js_parse::parse;
use serde_json::Value;

#[test]
fn control_protocol_tolerance() {
    assert_eq!(parse_stream_input_line("").unwrap(), None);
    assert_eq!(parse_stream_input_line(" \t\r").unwrap(), None);
    assert_eq!(
        parse_stream_input_line(r#"{"type":"keep_alive","new_field":true}"#).unwrap(),
        Some(StreamInputMessage::KeepAlive)
    );
    assert_eq!(
        parse_stream_input_line(r#"{"type":"future_message"}"#).unwrap(),
        Some(StreamInputMessage::Unknown {
            msg_type: "future_message".into()
        })
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"control_request","requestId":"req_1","request":{"subtype":"interrupt"}}"#
        )
        .unwrap(),
        Some(StreamInputMessage::ControlRequest(ControlRequest {
            request_id: "req_1".into(),
            request: ControlRequestPayload::Interrupt,
        }))
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"control_request","request_id":"canonical","requestId":"alias","request":{"subtype":"end_session"}}"#
        )
        .unwrap(),
        Some(StreamInputMessage::ControlRequest(ControlRequest {
            request_id: "canonical".into(),
            request: ControlRequestPayload::EndSession,
        }))
    );

    // 孤儿响应与重复响应由驱动处理，两次解析都保留响应。
    let orphan = r#"{"type":"control_response","response":{"subtype":"success","requestId":"orphan","response":{"requestId":"data"}}}"#;
    let expected = Some(StreamInputMessage::ControlResponse(
        ControlResponse::Success {
            request_id: "orphan".into(),
            response: Some(parse(r#"{"requestId":"data"}"#).unwrap()),
        },
    ));
    assert_eq!(parse_stream_input_line(orphan).unwrap(), expected);
    assert_eq!(parse_stream_input_line(orphan).unwrap(), expected);

    let mut response = parse(
        r#"{"type":"control_response","requestId":"outer","response":{"subtype":"success","request_id":"canonical","requestId":"alias","response":{"requestId":"data"}}}"#,
    )
    .unwrap();
    normalize_request_id_aliases(&mut response);
    assert_eq!(response["request_id"], "outer");
    assert!(response.get("requestId").is_none());
    assert_eq!(response["response"]["request_id"], "canonical");
    assert!(response["response"].get("requestId").is_none());
    assert_eq!(response["response"]["response"]["requestId"], "data");

    assert_eq!(
        parse_stream_input_line(r#"{"type":"control_request"}"#)
            .unwrap_err()
            .to_string(),
        "Missing request on control_request"
    );
}

#[test]
fn control_wire_messages_roundtrip() {
    let line = concat!(
        r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"path":"/tmp/x"},"tool_use_id":null,"permission_suggestions":[],"blocked_path":null,"decision_reason":"ask","title":"Write file","display_name":"Write","description":"Write contents"}}"#,
        "\n"
    );
    let value = parse(line).unwrap();
    let request = ControlRequest::from_json_value(&value).unwrap();
    assert_eq!(request.to_json_line(), line);
    let ControlRequestPayload::CanUseTool(prompt) = request.request else {
        panic!("expected can_use_tool");
    };
    assert_eq!(prompt.input["path"], "/tmp/x");
    assert_eq!(prompt.tool_use_id, None);
    assert_eq!(prompt.decision_reason.as_deref(), Some("ask"));
    assert_eq!(
        PermissionPromptRequest::from_json_value(&prompt.to_json_value()).unwrap(),
        prompt
    );

    let future_request = parse(
        r#"{"type":"control_request","requestId":"req_2","request":{"subtype":"future","requestId":"data","parameters":[1,2]}}"#,
    )
    .unwrap();
    let request = ControlRequest::from_json_value(&future_request).unwrap();
    assert_eq!(
        request.request,
        ControlRequestPayload::Unknown {
            subtype: "future".into(),
            raw: future_request["request"].clone(),
        }
    );
    assert_eq!(
        request.to_json_value()["request"],
        future_request["request"]
    );

    for line in [
        "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"req_1\"}}\n",
        "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"req_1\",\"error\":\"failed\"}}\n",
    ] {
        let response = ControlResponse::from_json_value(&parse(line).unwrap()).unwrap();
        assert_eq!(response.to_json_line(), line);
        assert_eq!(
            parse_stream_input_line(line).unwrap(),
            Some(StreamInputMessage::ControlResponse(response))
        );
    }

    let cancel = ControlCancelRequest::from_json_value(
        &parse(r#"{"type":"control_cancel_request","requestId":"req_1"}"#).unwrap(),
    )
    .unwrap();
    assert_eq!(
        cancel.to_json_line(),
        "{\"type\":\"control_cancel_request\",\"request_id\":\"req_1\"}\n"
    );
}

#[test]
fn permission_prompt_outcome_wire_contract() {
    let unchanged = parse(
        r#"{"behavior":"allow","updatedInput":{},"updatedPermissions":[{"rule":"allow"}],"future":true}"#,
    )
    .unwrap();
    let outcome = PermissionPromptOutcome::from_json_value(&unchanged).unwrap();
    assert_eq!(
        outcome,
        PermissionPromptOutcome::Allow {
            updated_input: None,
            updated_permissions: vec![parse(r#"{"rule":"allow"}"#).unwrap()],
            tool_use_id: None,
        }
    );
    assert_eq!(
        outcome.to_json_line().unwrap(),
        "{\"behavior\":\"allow\",\"updatedInput\":{},\"updatedPermissions\":[{\"rule\":\"allow\"}],\"toolUseID\":null}\n"
    );
    let updated = r#"{"behavior":"allow","updatedInput":{"path":"/tmp/x","content":"y"},"updatedPermissions":[],"toolUseID":"tool_1"}"#;
    let outcome = PermissionPromptOutcome::from_json_value(&parse(updated).unwrap()).unwrap();
    assert!(matches!(
        &outcome,
        PermissionPromptOutcome::Allow {
            updated_input: Some(_),
            ..
        }
    ));
    assert_eq!(outcome.to_json_line().unwrap(), format!("{updated}\n"));

    let deny = r#"{"behavior":"deny","message":"no","interrupt":true,"toolUseID":null}"#;
    let outcome = PermissionPromptOutcome::from_json_value(&parse(deny).unwrap()).unwrap();
    assert_eq!(
        outcome,
        PermissionPromptOutcome::Deny {
            message: "no".into(),
            interrupt: true,
            tool_use_id: None
        }
    );
    assert_eq!(outcome.to_json_line().unwrap(), format!("{deny}\n"));
    assert_eq!(
        PermissionPromptOutcome::from_json_value(
            &parse(r#"{"behavior":"deny","message":"no"}"#).unwrap()
        )
        .unwrap(),
        PermissionPromptOutcome::Deny {
            message: "no".into(),
            interrupt: false,
            tool_use_id: None
        }
    );

    for invalid in [
        r#"{"behavior":"allow"}"#,
        r#"{"behavior":"allow","updatedInput":null}"#,
        r#"{"behavior":"allow","updatedInput":[]}"#,
        r#"{"behavior":"deny","message":"no","interrupt":"true"}"#,
    ] {
        assert!(PermissionPromptOutcome::from_json_value(&parse(invalid).unwrap()).is_err());
    }
    assert!(
        PermissionPromptOutcome::Allow {
            updated_input: Some(Value::Null),
            updated_permissions: Vec::new(),
            tool_use_id: None,
        }
        .to_json_line()
        .is_err()
    );
}

#[test]
fn stream_input_parse_valid_and_invalid_lines() {
    let bad_json = "{";
    let error = parse_stream_input_line(bad_json).unwrap_err();
    assert!(matches!(error, StreamInputError::ParseError { .. }));
    assert_eq!(
        error.to_string(),
        "Error parsing streaming input line: {: Expected property name or '}' in JSON at position 1 (line 1 column 2)"
    );

    for (line, message) in [
        (
            r#"{"type":"user","message":{"role":"assistant","content":"hello"}}"#,
            "Expected message role 'user', got 'assistant'",
        ),
        (
            r#"{"type":"control_request","request_id":"r1"}"#,
            "Missing request on control_request",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hello"},{"type":"image"}]}}"#,
            "stream-json input only supports text content.",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":42}]}}"#,
            "stream-json input only supports text content.",
        ),
    ] {
        assert_eq!(
            parse_stream_input_line(line).unwrap_err().to_string(),
            message
        );
    }
    assert_eq!(
        parse_stream_input_line(r#"{"type":"user","message":{"role":"user","content":"hello"}}"#)
            .unwrap(),
        Some(StreamInputMessage::User {
            content: UserContent::Text("hello".into())
        })
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hello"},{"type":"text","text":"world"}]}}"#
        )
        .unwrap(),
        Some(StreamInputMessage::User {
            content: UserContent::TextBlocks(vec!["hello".into(), "world".into()]),
        })
    );
}
