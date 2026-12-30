use kiana_json::js_parse::parse;
use kiana_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
    InitializeRequest, InitializeResponse, ProtocolCapabilities, VersionRange,
    normalize_request_id_aliases,
};
use kiana_protocol::jsonl::DEFAULT_MAX_LINE_BYTES;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_protocol::stream_input::{
    StreamInputError, StreamInputMessage, UserContent, parse_stream_input_line,
};
use kiana_protocol::{PROTOCOL_VERSION, ProtocolErrorCode};
use serde_json::Value;

#[test]
fn control_protocol_tolerance() {
    assert_eq!(
        parse_stream_input_line("").expect("an empty stream line is valid"),
        None
    );
    assert_eq!(
        parse_stream_input_line(" \t\r")
            .expect("whitespace alone must be accepted as a blank line"),
        None
    );
    assert_eq!(
        parse_stream_input_line(r#"{"type":"keep_alive","new_field":true}"#)
            .expect("keep_alive must tolerate extra fields"),
        Some(StreamInputMessage::KeepAlive)
    );
    assert_eq!(
        parse_stream_input_line(r#"{"type":"future_message"}"#)
            .expect("an unknown stream type must be accepted for forward compatibility"),
        Some(StreamInputMessage::Unknown {
            msg_type: "future_message".into()
        })
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"control_request","requestId":"req_1","request":{"subtype":"interrupt"}}"#
        )
        .expect("interrupt must accept the requestId alias"),
        Some(StreamInputMessage::ControlRequest(ControlRequest {
            request_id: "req_1".into(),
            request: ControlRequestPayload::Interrupt,
        }))
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"control_request","request_id":"canonical","requestId":"alias","request":{"subtype":"end_session"}}"#
        )
        .expect("end_session must accept both request ID spellings"),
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
            response: Some(parse(r#"{"requestId":"data"}"#).expect("nested response JSON")),
        },
    ));
    assert_eq!(
        parse_stream_input_line(orphan)
            .expect("an orphan success response must parse before dispatch"),
        expected
    );
    assert_eq!(
        parse_stream_input_line(orphan).expect("a repeated orphan response must still parse"),
        expected
    );

    let mut response = parse(
        r#"{"type":"control_response","requestId":"outer","response":{"subtype":"success","request_id":"canonical","requestId":"alias","response":{"requestId":"data"}}}"#,
    )
    .expect("response alias normalization fixture must be valid JSON");
    normalize_request_id_aliases(&mut response);
    assert_eq!(response["request_id"], "outer");
    assert!(response.get("requestId").is_none());
    assert_eq!(response["response"]["request_id"], "canonical");
    assert!(response["response"].get("requestId").is_none());
    assert_eq!(response["response"]["response"]["requestId"], "data");

    assert_eq!(
        parse_stream_input_line(r#"{"type":"control_request"}"#)
            .expect_err("a bare control_request must be rejected")
            .to_string(),
        "Missing request on control_request (expected an object)"
    );
}

#[test]
fn host_tool_wire_accepts_legacy_aliases_and_writes_the_canonical_request() {
    let request = ControlRequest::from_json_value(&parse(r#"{
        "type":"control_request", "request_id":"callback-1", "request":{
            "subtype":"call_host_tool", "toolName":"sdk_lookup", "args":{"id":42}, "toolUseID":"call-1"
        }
    }"#).expect("legacy host tool fixture must be JSON")).expect("call_host_tool must accept legacy tool and argument aliases");
    let ControlRequestPayload::CallHostTool(call) = &request.request else {
        panic!("expected call_host_tool");
    };
    assert_eq!(call.name, "sdk_lookup");
    assert_eq!(call.input["id"], 42);
    assert_eq!(call.tool_use_id.as_deref(), Some("call-1"));
    assert_eq!(
        request.to_json_line(),
        concat!(
            r#"{"type":"control_request","request_id":"callback-1","request":{"subtype":"call_host_tool","name":"sdk_lookup","input":{"id":42},"tool_use_id":"call-1"}}"#,
            "\n"
        )
    );
}

#[test]
fn control_wire_messages_roundtrip() {
    let line = concat!(
        r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"path":"/tmp/x"},"tool_use_id":null,"permission_suggestions":[],"blocked_path":null,"decision_reason":"ask","title":"Write file","display_name":"Write","description":"Write contents"}}"#,
        "\n"
    );
    let value = parse(line).expect("can_use_tool fixture must be JSON");
    let request = ControlRequest::from_json_value(&value)
        .expect("can_use_tool must accept nullable permission fields");
    assert_eq!(request.to_json_line(), line);
    let ControlRequestPayload::CanUseTool(prompt) = request.request else {
        panic!("expected can_use_tool");
    };
    assert_eq!(prompt.input["path"], "/tmp/x");
    assert_eq!(prompt.tool_use_id, None);
    assert_eq!(prompt.decision_reason.as_deref(), Some("ask"));
    assert_eq!(
        PermissionPromptRequest::from_json_value(&prompt.to_json_value())
            .expect("the encoded permission prompt must decode again"),
        prompt
    );

    let future_request = parse(
        r#"{"type":"control_request","requestId":"req_2","request":{"subtype":"future","requestId":"data","parameters":[1,2]}}"#,
    )
    .expect("future request payload must be JSON");
    let request = ControlRequest::from_json_value(&future_request)
        .expect("unknown request subtypes must survive decoding");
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
        let response =
            ControlResponse::from_json_value(&parse(line).expect("control response JSON"))
                .expect("success and error payloads must decode as control responses");
        assert_eq!(response.to_json_line(), line);
        assert_eq!(
            parse_stream_input_line(line)
                .expect("the stream parser must accept a control response line"),
            Some(StreamInputMessage::ControlResponse(response))
        );
    }

    let cancel = ControlCancelRequest::from_json_value(
        &parse(r#"{"type":"control_cancel_request","requestId":"req_1"}"#)
            .expect("cancellation alias fixture must be JSON"),
    )
    .expect("control cancellation must accept requestId");
    assert_eq!(
        cancel.to_json_line(),
        "{\"type\":\"control_cancel_request\",\"request_id\":\"req_1\"}\n"
    );
}

#[test]
fn cancellation_is_typed_and_aliases_are_control_only() {
    let raw = r#"{"type":"control_cancel_request","request_id":"canonical","requestId":"other"}"#;
    let message = parse_stream_input_line(raw)
        .expect("cancellation must accept both request ID spellings")
        .expect("cancellation with two IDs must yield a message");
    assert_eq!(
        message,
        StreamInputMessage::ControlCancelRequest(ControlCancelRequest {
            request_id: "canonical".into(),
        })
    );
    assert_eq!(
        message.to_json_line(),
        "{\"type\":\"control_cancel_request\",\"request_id\":\"canonical\"}\n"
    );
    assert_eq!(
        parse_stream_input_line(r#"{"type":"control_cancel_request","requestId":"canonical"}"#)
            .expect("a cancellation with only the alias must parse"),
        Some(message)
    );
    assert!(parse_stream_input_line(r#"{"type":"control_cancel_request"}"#).is_err());
    assert!(
        parse_stream_input_line(
            r#"{"type":"control_cancel_request","request_id":null,"requestId":"alias"}"#
        )
        .is_err()
    );

    let raw = r#"{"type":"user","requestId":"outer","response":{"requestId":"inner"},"message":{"role":"user","content":[{"type":"text","text":"hi","requestId":"block"}]}}"#;
    let value = parse(raw).expect("nested request ID fixture must be JSON");
    let mut candidate = value.clone();
    normalize_request_id_aliases(&mut candidate);
    assert_eq!(candidate, value);

    let user = parse_stream_input_line(raw)
        .expect("user content may contain requestId as data")
        .expect("user text with a nested requestId must yield a message");
    assert_eq!(
        user,
        StreamInputMessage::User {
            content: UserContent::TextBlocks(vec!["hi".into()]),
        }
    );
    assert_eq!(
        parse_stream_input_line(&user.to_json_line())
            .expect("serialized user text must parse back into the stream"),
        Some(user)
    );
}

#[test]
fn initialize_negotiates_version_capabilities_and_line_size() {
    let line = concat!(
        r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"initialize","protocol_version":{"min":"0.10","max":"1.10"},"client_info":{"name":"client"},"opt_out_events":["message_start"],"max_line_bytes":4096}}"#,
        "\n"
    );
    let message = parse_stream_input_line(line)
        .expect("initialize must parse with client info and event exclusions")
        .expect("initialize must yield a control message");
    assert_eq!(message.to_json_line(), line);
    let StreamInputMessage::ControlRequest(ControlRequest {
        request: ControlRequestPayload::Initialize(request),
        ..
    }) = message
    else {
        panic!("expected initialize request");
    };
    let capabilities = ProtocolCapabilities {
        work_events: true,
        structured_output: true,
        ..ProtocolCapabilities::default()
    };
    let response = request
        .negotiate(capabilities)
        .expect("the requested version range includes the server version");
    assert_eq!(response.protocol_version, PROTOCOL_VERSION);
    assert_eq!(response.supported_versions, VersionRange::default());
    assert_eq!(response.capabilities, capabilities);
    assert_eq!(response.opt_out_events, ["message_start"]);
    assert_eq!(response.max_line_bytes, 4096);
    assert_eq!(
        serde_json::from_value::<InitializeResponse>(
            serde_json::to_value(&response).expect("negotiated capabilities must serialize")
        )
        .expect("encoded settings must decode as InitializeResponse"),
        response
    );

    let default = InitializeRequest::default();
    assert_eq!(
        default
            .negotiate(capabilities)
            .expect("default initialization must negotiate a line limit")
            .max_line_bytes,
        DEFAULT_MAX_LINE_BYTES
    );
    let oversized = InitializeRequest {
        max_line_bytes: Some(DEFAULT_MAX_LINE_BYTES + 1),
        ..default
    };
    assert_eq!(
        oversized
            .negotiate(capabilities)
            .expect("an oversized line limit must be negotiable by clamping")
            .max_line_bytes,
        DEFAULT_MAX_LINE_BYTES
    );
}

#[test]
fn initialize_reports_invalid_and_incompatible_requests() {
    let capabilities = ProtocolCapabilities::default();
    let with_range = |min: &str, max: &str| InitializeRequest {
        protocol_version: VersionRange {
            min: min.into(),
            max: max.into(),
        },
        ..InitializeRequest::default()
    };
    for (min, max) in [
        ("1.10", "1.9"),
        ("1", "2.0"),
        ("01.0", "2.0"),
        ("1.0", "2.+0"),
    ] {
        let err = with_range(min, max)
            .negotiate(capabilities)
            .expect_err("malformed or reversed version bounds must be rejected");
        assert_eq!(err.code, ProtocolErrorCode::InvalidRequest);
        assert!(!err.retryable);
    }
    assert_eq!(
        with_range("1.10", "1.9")
            .negotiate(capabilities)
            .expect_err("1.10 is greater than 1.9 so this range must fail")
            .message,
        "Invalid 'request.protocol_version' range: min=\"1.10\", max=\"1.9\". Expected min <= max."
    );
    let invalid_bound = with_range("1.0", "invalid-secret-token")
        .negotiate(capabilities)
        .expect_err("a nonnumeric upper version bound must be rejected");
    assert!(
        invalid_bound
            .message
            .contains("request.protocol_version.max")
    );
    assert!(invalid_bound.message.contains("major.minor"));
    assert!(!invalid_bound.message.contains("invalid-secret-token"));

    for (min, max) in [("0.10", "0.99"), ("1.9", "1.10"), ("2.0", "10.0")] {
        let err = with_range(min, max)
            .negotiate(capabilities)
            .expect_err("a disjoint version range must fail negotiation");
        assert_eq!(err.code, ProtocolErrorCode::UnsupportedVersion);
        assert!(err.message.contains(&format!("[{min}, {max}]")));
        assert!(err.message.contains("Server supports [1.0, 1.0]"));
        assert_eq!(
            err.details
                .expect("unsupported version errors must detail the server range")["supported_versions"]
                ["min"],
            PROTOCOL_VERSION
        );
    }
    let zero_bytes = InitializeRequest {
        max_line_bytes: Some(0),
        ..InitializeRequest::default()
    };
    assert_eq!(
        zero_bytes
            .negotiate(capabilities)
            .expect_err("a zero byte line limit must be rejected")
            .code,
        ProtocolErrorCode::InvalidRequest
    );
}

#[test]
fn control_validation_names_nested_fields_and_expectations() {
    let cases = [
        (
            r#"{"type":"control_request","request_id":"r","request":null}"#,
            "Invalid field 'request': expected an object, got null",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize"}}"#,
            "Invalid field 'request.protocol_version': expected an object, got missing field",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":1}}}"#,
            "Invalid field 'request.protocol_version.max': expected a string, got number",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize","protocol_version":{"min":"1.0"}}}"#,
            "Invalid field 'request.protocol_version.max': expected a string, got missing field",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":"2.0"},"client_info":{"name":"id","version":{}}}}"#,
            "Invalid field 'request.client_info.version': expected a string or null, got object",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":"2.0"},"opt_out_events":["agent_end",false]}}"#,
            "Invalid field 'request.opt_out_events[1]': expected a string, got boolean",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":"2.0"},"max_line_bytes":"1024"}}"#,
            "Invalid field 'request.max_line_bytes': expected an unsigned integer in range or null, got string",
        ),
        (
            r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Read","input":{},"tool_use_id":[]}}"#,
            "Invalid field 'request.tool_use_id': expected a string or null, got array",
        ),
        (
            r#"{"type":"control_response","response":{"subtype":"success","requestId":true}}"#,
            "Invalid field 'response.request_id': expected a string, got boolean",
        ),
        (
            r#"{"type":"control_response","response":{"subtype":"future","request_id":"r"}}"#,
            "Invalid field 'response.subtype': expected \"success\" or \"error\"",
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(
            parse_stream_input_line(line)
                .expect_err("invalid control fields must fail stream validation")
                .to_string(),
            expected
        );
    }
}

#[test]
fn permission_prompt_outcome_wire_contract() {
    let unchanged = parse(
        r#"{"behavior":"allow","updatedInput":{},"updatedPermissions":[{"rule":"allow"}],"future":true}"#,
    )
    .expect("allow fixture with empty updatedInput must be JSON");
    let outcome = PermissionPromptOutcome::from_json_value(&unchanged)
        .expect("an empty input update may accompany permission changes");
    assert_eq!(
        outcome,
        PermissionPromptOutcome::Allow {
            updated_input: None,
            updated_permissions: vec![
                parse(r#"{"rule":"allow"}"#).expect("the expected allow rule must be valid JSON")
            ],
            tool_use_id: None,
        }
    );
    assert_eq!(
        outcome
            .to_json_line()
            .expect("allow without an input replacement must serialize"),
        "{\"behavior\":\"allow\",\"updatedInput\":{},\"updatedPermissions\":[{\"rule\":\"allow\"}],\"toolUseID\":null}\n"
    );
    let updated = r#"{"behavior":"allow","updatedInput":{"path":"/tmp/x","content":"y"},"updatedPermissions":[],"toolUseID":"tool_1"}"#;
    let outcome =
        PermissionPromptOutcome::from_json_value(&parse(updated).expect("allow update JSON"))
            .expect("allow must accept a replacement input object");
    assert!(matches!(
        &outcome,
        PermissionPromptOutcome::Allow {
            updated_input: Some(_),
            ..
        }
    ));
    assert_eq!(
        outcome
            .to_json_line()
            .expect("allow with a replacement input must encode as JSONL"),
        format!("{updated}\n")
    );

    let deny = r#"{"behavior":"deny","message":"no","interrupt":true,"toolUseID":null}"#;
    let outcome =
        PermissionPromptOutcome::from_json_value(&parse(deny).expect("interrupt denial JSON"))
            .expect("deny must accept an explicit interrupt flag");
    assert_eq!(
        outcome,
        PermissionPromptOutcome::Deny {
            message: "no".into(),
            interrupt: true,
            tool_use_id: None
        }
    );
    assert_eq!(
        outcome
            .to_json_line()
            .expect("an interrupting denial must encode as JSONL"),
        format!("{deny}\n")
    );
    assert_eq!(
        PermissionPromptOutcome::from_json_value(
            &parse(r#"{"behavior":"deny","message":"no"}"#)
                .expect("minimal denial fixture must be JSON")
        )
        .expect("deny may omit the interrupt flag"),
        PermissionPromptOutcome::Deny {
            message: "no".into(),
            interrupt: false,
            tool_use_id: None
        }
    );

    for invalid in [
        r#"{"behavior":"allow","updatedInput":[]}"#,
        r#"{"behavior":"allow","updatedInput":"invalid"}"#,
        r#"{"behavior":"allow","updatedInput":false}"#,
        r#"{"behavior":"allow","updatedInput":0}"#,
    ] {
        let error =
            PermissionPromptOutcome::from_json_value(&parse(invalid).expect("invalid update JSON"))
                .expect_err("non-null replacement input must be an object")
                .to_string();
        assert!(error.contains("updatedInput"), "{error}");
        assert!(error.contains("an object or null"), "{error}");
    }
    assert!(
        PermissionPromptOutcome::from_json_value(
            &parse(r#"{"behavior":"deny","message":"no","interrupt":"true"}"#)
                .expect("a string interrupt flag must reach denial validation")
        )
        .is_err()
    );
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
fn permission_prompt_allow_without_replacement_keeps_original_input() {
    for line in [
        r#"{"behavior":"allow"}"#,
        r#"{"behavior":"allow","updatedInput":null}"#,
        r#"{"behavior":"allow","updatedInput":{}}"#,
    ] {
        let value = parse(line).expect("allow without a replacement must be valid JSON");
        let outcome = PermissionPromptOutcome::from_json_value(&value)
            .expect("missing, null and empty updates must all decode as allow");
        assert_eq!(
            outcome,
            PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            }
        );
        assert_eq!(
            serde_json::from_value::<PermissionPromptOutcome>(value)
                .expect("serde must accept allow without a replacement input"),
            outcome,
        );
        assert_eq!(
            outcome
                .to_json_line()
                .expect("allow retaining the original input must encode as JSONL"),
            "{\"behavior\":\"allow\",\"updatedInput\":{},\"updatedPermissions\":[],\"toolUseID\":null}\n",
        );
    }
}

#[test]
fn stream_input_parse_valid_and_invalid_lines() {
    let bad_json = "{";
    let error = parse_stream_input_line(bad_json)
        .expect_err("an unterminated object must fail JSON parsing");
    assert_eq!(
        error.to_string(),
        "Error parsing streaming input at line 1, column 2: Expected a double-quoted property name. Input preview (byte length 1): {"
    );

    for (line, message) in [
        (
            r#"{"type":"user","message":{"role":"assistant","content":"hello"}}"#,
            "Invalid field 'message.role': expected \"user\"",
        ),
        (
            r#"{"type":"user"}"#,
            "Invalid field 'message': expected an object, got missing field",
        ),
        (
            r#"{"type":"user","message":{"role":[]}}"#,
            "Invalid field 'message.role': expected a string, got array",
        ),
        (
            r#"{"type":"user","message":{"role":"user"}}"#,
            "Invalid field 'message.content': expected a string or an array of text blocks, got missing field",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":null}}"#,
            "Invalid field 'message.content': expected a string or an array of text blocks, got null",
        ),
        (
            r#"{"type":"control_request","request_id":"r1"}"#,
            "Missing request on control_request (expected an object)",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hello"},{"type":"image"}]}}"#,
            "Unsupported content block type at 'message.content[1].type': expected \"text\"",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[null]}}"#,
            "Invalid field 'message.content[0]': expected an object, got null",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":false}]}}"#,
            "Invalid field 'message.content[0].type': expected a string, got boolean",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":42}]}}"#,
            "Invalid field 'message.content[0].text': expected a string, got number",
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text"}]}}"#,
            "Invalid field 'message.content[0].text': expected a string, got missing field",
        ),
    ] {
        assert_eq!(
            parse_stream_input_line(line)
                .expect_err("invalid user role or content fields must be rejected")
                .to_string(),
            message
        );
    }
    assert_eq!(
        parse_stream_input_line(r#"{"type":"user","message":{"role":"user","content":"hello"}}"#)
            .expect("user content may be a plain string"),
        Some(StreamInputMessage::User {
            content: UserContent::Text("hello".into())
        })
    );
    assert_eq!(
        parse_stream_input_line(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hello"},{"type":"text","text":"world"}]}}"#
        )
        .expect("multiple text blocks must parse as user content"),
        Some(StreamInputMessage::User {
            content: UserContent::TextBlocks(vec!["hello".into(), "world".into()]),
        })
    );
}

#[test]
fn malformed_jsonl_diagnostics_hide_tokens_and_bound_the_preview() {
    let long_line = format!(
        r#"{{"api_key":"key-value","token":{{"deep":"token-value"}},"secret":["secret-value"],"Authorization":"Bearer auth-value","note":"{}","#,
        "敏感内容".repeat(12_000)
    );
    let short_cases = [
        r#"{"a\u0070i_key":"escaped\"quote-secret","token":unquoted-token}"#,
        r#"{"secret":"incomplete-secret"#,
        "\u{1b}[invalid-ansi",
        r#"{"token":"x"}trailing-token"#,
    ];
    for line in std::iter::once(long_line.as_str()).chain(short_cases) {
        let error = parse_stream_input_line(line)
            .expect_err("malformed JSONL must produce a parse diagnostic");
        let StreamInputError::ParseError {
            line: line_number,
            column,
            input_bytes,
            preview,
            ..
        } = &error
        else {
            panic!("expected a syntax error");
        };
        assert_eq!(*line_number, 1);
        assert!(*column >= 1);
        assert_eq!(*input_bytes, line.len());
        assert!(preview.chars().count() <= 160);
        assert!(preview.contains("[redacted]"));
        if line == long_line {
            assert!(preview.ends_with("..."));
        }

        let rendered = error.to_string();
        let debug = format!("{error:?}");
        assert!(rendered.contains(&format!("line 1, column {column}")));
        assert!(rendered.contains(&format!("byte length {}", line.len())));
        for forbidden in [
            "key-value",
            "token-value",
            "secret-value",
            "auth-value",
            "escaped",
            "quote-secret",
            "unquoted-token",
            "incomplete-secret",
            "invalid-ansi",
            "trailing-token",
            "敏感内容",
            "\u{1b}",
        ] {
            assert!(!rendered.contains(forbidden));
            assert!(!debug.contains(forbidden));
        }
        assert!(std::error::Error::source(&error).is_none());
    }
}
