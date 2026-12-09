use super::*;

fn encode_frame(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (name, value) in headers {
        header_bytes.push(name.len() as u8);
        header_bytes.extend_from_slice(name.as_bytes());
        header_bytes.push(7); // string
        header_bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(value.as_bytes());
    }
    let total = 12 + header_bytes.len() + payload.len() + 4;
    let mut message = Vec::with_capacity(total);
    message.extend_from_slice(&(total as u32).to_be_bytes());
    message.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    let prelude_crc = crc32fast::hash(&message);
    message.extend_from_slice(&prelude_crc.to_be_bytes());
    message.extend_from_slice(&header_bytes);
    message.extend_from_slice(payload);
    let message_crc = crc32fast::hash(&message);
    message.extend_from_slice(&message_crc.to_be_bytes());
    message
}

#[test]
fn sigv4_matches_the_node_reference() {
    let golden: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/api-other/bedrock_golden.json"
    ))
    .expect("fixture");
    let sigv4 = &golden["sigv4"];
    let string = |key: &str| sigv4[key].as_str().expect(key).to_string();
    let headers: Vec<(String, String)> = sigv4["headers"]
        .as_object()
        .expect("headers")
        .iter()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_string()))
        .collect();
    let body = string("body");
    let request = SigV4Request {
        method: "POST",
        path: &string("path"),
        query: &string("query"),
        headers: &headers,
        body: body.as_bytes(),
        region: &string("region"),
        service: &string("service"),
        access_key_id: &string("access_key_id"),
        secret_access_key: &string("secret_access_key"),
        session_token: Some(&string("session_token")),
        amz_date: &string("amz_date"),
    };
    let (authorization, sent) = sign_sigv4(&request);
    assert_eq!(authorization, string("authorization"));
    let mut duplicates = vec![("X-Amz-Date".to_owned(), "stale".to_owned())];
    duplicates.extend_from_slice(&headers);
    let duplicate_request = SigV4Request {
        headers: &duplicates,
        ..request
    };
    assert_eq!(
        sign_sigv4(&duplicate_request),
        (authorization.clone(), sent.clone())
    );
    assert!(
        sent.iter()
            .any(|(name, value)| name == "x-amz-security-token" && value == "SESSIONTOKEN")
    );
    assert!(sent.iter().any(|(name, _)| name == "x-amz-date"));
}

#[test]
fn decodes_a_smithy_generated_frame() {
    use base64::Engine as _;
    let golden: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/api-other/bedrock_golden.json"
    ))
    .expect("fixture");
    let stream = &golden["event_stream"];
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(stream["base64"].as_str().expect("base64"))
        .expect("decode");
    let mut decoder = EventStreamDecoder::new();
    let messages = decoder.push(&bytes).expect("frame");
    assert_eq!(messages.len(), 1);
    for (name, value) in stream["headers"].as_object().expect("headers") {
        assert_eq!(messages[0].header(name), value.as_str(), "header {name}");
    }
    assert_eq!(
        std::str::from_utf8(&messages[0].payload).expect("utf8"),
        stream["payload"].as_str().expect("payload")
    );
    let item = eventstream_message_to_item(&messages[0]).expect("item");
    let DecodedEventStreamItem::Item(item) = item else {
        panic!("expected event item");
    };
    assert_eq!(
        item,
        serde_json::json!({"messageStart": {"role": "assistant"}})
    );
}

#[test]
fn decodes_event_stream_frames_incrementally() {
    let payload = br#"{"role":"assistant"}"#;
    let frame = encode_frame(
        &[(":message-type", "event"), (":event-type", "messageStart")],
        payload,
    );
    let mut decoder = EventStreamDecoder::new();
    // 逐字节喂入（验证跨块缓冲）。
    let mut messages = Vec::new();
    for byte in &frame {
        messages.extend(decoder.push(std::slice::from_ref(byte)).expect("decode"));
    }
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].header(":event-type"), Some("messageStart"));
    assert_eq!(messages[0].payload, payload);
    let item = eventstream_message_to_item(&messages[0]).expect("item");
    let DecodedEventStreamItem::Item(item) = item else {
        panic!("expected event item");
    };
    assert_eq!(
        item,
        serde_json::json!({"messageStart": {"role": "assistant"}})
    );
}

#[test]
fn rejects_a_corrupted_message() {
    let mut frame = encode_frame(
        &[(":message-type", "event"), (":event-type", "chunk")],
        b"{}",
    );
    let last = frame.len() - 1;
    frame[last] ^= 0xff;
    let mut decoder = EventStreamDecoder::new();
    assert!(decoder.push(&frame).is_err());
}

#[test]
fn maps_exception_and_error_frames() {
    let exception = encode_frame(
        &[
            (":message-type", "exception"),
            (":exception-type", "throttlingException"),
        ],
        br#"{"message":"Too many requests"}"#,
    );
    let mut decoder = EventStreamDecoder::new();
    let messages = decoder.push(&exception).expect("decode");
    let DecodedEventStreamItem::Exception(failure) =
        eventstream_message_to_item(&messages[0]).expect("item")
    else {
        panic!("expected exception");
    };
    // 真实 SDK 抛服务异常实例：PascalCase schema 名 + payload 里的 message。
    assert!(failure.is_service_exception());
    assert_eq!(failure.name(), Some("ThrottlingException"));
    assert_eq!(
        format_bedrock_error(&failure),
        "Throttling error: Too many requests"
    );

    let error = encode_frame(
        &[
            (":message-type", "error"),
            (":error-code", "ModelStreamErrorException"),
            (":error-message", "boom"),
        ],
        b"{}",
    );
    let messages = decoder.push(&error).expect("decode");
    let DecodedEventStreamItem::Error(failure) =
        eventstream_message_to_item(&messages[0]).expect("item")
    else {
        panic!("expected error");
    };
    assert_eq!(failure.name(), Some("ModelStreamErrorException"));
    assert_eq!(failure.message(), "boom");
    assert!(!failure.is_service_exception());
}

#[test]
fn recognizes_x_amz_reserved_headers_case_insensitively() {
    assert!(is_reserved_header("X-Amz-Date"));
    assert!(is_reserved_header("authorization"));
    assert!(is_reserved_header("HOST"));
    assert!(!is_reserved_header("x-allowed"));
}
