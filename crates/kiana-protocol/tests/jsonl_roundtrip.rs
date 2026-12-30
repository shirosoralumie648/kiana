use kiana_json::js_parse::parse;
use kiana_protocol::control::{InitializeRequest, ProtocolCapabilities};
use kiana_protocol::jsonl::{
    DEFAULT_MAX_LINE_BYTES, JsonlLineReader, LineReadError, attach_jsonl_line_reader, pump_jsonl,
    pump_jsonl_with_limit, serialize_json_line,
};
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn jsonl_reader_roundtrip() {
    let values = [
        parse(r#"{"text":"你好\nworld"}"#).expect("the escaped newline fixture must be valid JSON"),
        parse(r#"{"n":2.0}"#).expect("the decimal fixture must be valid JSON"),
    ];
    let stream = format!(
        "{}\r\n\n{}",
        serialize_json_line(&values[0]).trim_end_matches('\n'),
        serialize_json_line(&values[1]).trim_end_matches('\n'),
    );
    let mut reader = JsonlLineReader::new();
    let mut lines = Vec::new();
    for byte in stream.as_bytes() {
        lines.extend(reader.push_bytes(std::slice::from_ref(byte)));
    }
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1], "");
    lines.extend(reader.finish());
    assert_eq!(
        parse(&lines[0]).expect("the first assembled line must decode as text JSON"),
        values[0]
    );
    assert_eq!(
        parse(&lines[2]).expect("the final buffered number object must decode"),
        values[1]
    );
    assert!(reader.finish().is_empty());

    let mut pumped = Vec::new();
    pump_jsonl(&mut stream.as_bytes(), &mut |line| pumped.push(line))
        .await
        .expect("the JSONL pump must consume the round-trip stream");
    assert_eq!(pumped, lines);

    let mut attached = Vec::new();
    attach_jsonl_line_reader(&mut stream.as_bytes(), &mut |line| attached.push(line))
        .await
        .expect("the attached reader must consume the same stream");
    assert_eq!(attached, lines);
}

#[test]
fn checked_reader_reports_one_error_per_frame_and_recovers_across_chunks() {
    let mut reader = JsonlLineReader::with_max_line_bytes(4);
    let too_long = LineReadError::LineTooLong { max_line_bytes: 4 };

    assert_eq!(reader.push_bytes_checked(b"ok\n1234"), [Ok("ok".into())]);
    assert_eq!(reader.push_bytes_checked(b"567"), [Err(too_long)]);
    assert!(reader.push_bytes_checked(b"89").is_empty());
    assert_eq!(
        reader.push_bytes_checked(b"\n1234\n56789\n\ntail"),
        [Ok("1234".into()), Err(too_long), Ok(String::new())]
    );
    assert_eq!(reader.finish_checked(), [Ok("tail".into())]);
    assert_eq!(reader.push_bytes_checked(b"longer"), [Err(too_long)]);
    assert!(reader.finish_checked().is_empty());
}

#[test]
fn push_bytes_returns_the_limit_and_preserves_valid_lines() {
    let mut reader = JsonlLineReader::with_max_line_bytes(4);

    let batch = reader.push_bytes(b"ok\n12345");
    assert_eq!(batch.lines, ["ok"]);
    assert_eq!(
        batch.errors,
        [LineReadError::LineTooLong { max_line_bytes: 4 }]
    );

    let batch = reader.push_bytes(b"678\nnext\nlonger\nend\n");
    assert_eq!(batch.lines, ["next", "end"]);
    assert_eq!(
        batch.errors,
        [LineReadError::LineTooLong { max_line_bytes: 4 }]
    );
    assert!(reader.finish_checked().is_empty());
}

#[test]
fn checked_string_chunks_report_oversized_frames_in_order() {
    let mut reader = JsonlLineReader::with_max_line_bytes(4);
    assert_eq!(
        reader.push_str_checked("好\n你好\nnext\n"),
        [
            Ok("好".into()),
            Err(LineReadError::LineTooLong { max_line_bytes: 4 }),
            Ok("next".into()),
        ]
    );
}

#[test]
fn byte_limit_excludes_only_one_trailing_cr_and_the_lf() {
    let mut reader = JsonlLineReader::with_max_line_bytes(3);
    let too_long = LineReadError::LineTooLong { max_line_bytes: 3 };

    assert!(reader.push_bytes_checked(b"abc\r").is_empty());
    assert_eq!(
        reader.push_bytes_checked(b"\nabc\r\r\nab\r\r\n"),
        [Ok("abc".into()), Err(too_long), Ok("ab\r".into())]
    );
    assert!(reader.push_bytes_checked(b"abc\r").is_empty());
    assert_eq!(reader.finish_checked(), [Ok("abc".into())]);

    let mut empty_only = JsonlLineReader::with_max_line_bytes(0);
    let batch = empty_only.push_bytes(b"\n\r\nword\n\n");
    assert_eq!(batch.lines, ["", "", ""]);
    assert_eq!(
        batch.errors,
        [LineReadError::LineTooLong { max_line_bytes: 0 }]
    );
}

#[test]
fn byte_limit_counts_original_input_including_unfinished_utf8() {
    let mut reader = JsonlLineReader::with_max_line_bytes(2);
    let too_long = LineReadError::LineTooLong { max_line_bytes: 2 };

    assert_eq!(reader.push_bytes_checked(b"\xff\xff\n"), [Ok("��".into())]);
    assert!(reader.push_bytes_checked(b"\xe2\x82").is_empty());
    assert_eq!(
        reader.push_bytes_checked(b"\xac\n\xc3\xa9\n"),
        [Err(too_long), Ok("é".into())]
    );
    assert_eq!(reader.push_bytes_checked(b"x\xe2\x82"), [Err(too_long)]);
    assert_eq!(reader.push_bytes_checked(b"\nx\n"), [Ok("x".into())]);
}

#[test]
fn mixed_inputs_keep_deferred_decoder_bytes_after_text() {
    let mut reader = JsonlLineReader::with_max_line_bytes(3);

    assert!(reader.push_bytes_checked(b"\xe2\x82").is_empty());
    assert_eq!(reader.push_str("abc\n"), ["abc"]);
    assert_eq!(reader.push_bytes_checked(b"\xac\n"), [Ok("€".into())]);
    assert!(reader.push_bytes_checked(b"\xe2\x82").is_empty());
    assert!(reader.push_str("ab").is_empty());
    assert_eq!(
        reader.finish_checked(),
        [Err(LineReadError::LineTooLong { max_line_bytes: 3 })]
    );
}

#[test]
fn reader_extracts_many_small_frames_and_keeps_the_unfinished_tail() {
    let mut reader = JsonlLineReader::with_max_line_bytes(4);
    let stream = "abc\n".repeat(16_384) + "d";
    let lines = reader.push_bytes(stream.as_bytes());
    assert_eq!(lines.len(), 16_384);
    assert!(lines.iter().all(|line| line == "abc"));
    assert_eq!(reader.push_bytes(b"e\n"), vec!["de".to_string()]);
    assert!(reader.finish().is_empty());
}

#[tokio::test]
async fn pump_returns_invalid_data_for_an_overlong_default_frame() {
    let mut stream = b"before\n".as_slice().chain(
        tokio::io::repeat(b'x')
            .take((DEFAULT_MAX_LINE_BYTES + 1) as u64)
            .chain(b"\nafter\n".as_slice()),
    );
    let mut lines = Vec::new();
    let error = pump_jsonl(&mut stream, &mut |line| lines.push(line))
        .await
        .expect_err("the default pump must reject an overlong frame");

    assert_eq!(lines, ["before"]);
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        error.get_ref().and_then(|cause| cause.downcast_ref()),
        Some(&LineReadError::LineTooLong {
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        })
    );
}

#[tokio::test]
async fn configured_pump_limit_can_exceed_the_default() {
    let frame_bytes = DEFAULT_MAX_LINE_BYTES + 1;
    let mut stream = tokio::io::repeat(b'x')
        .take(frame_bytes as u64)
        .chain(b"\n".as_slice());
    let mut lengths = Vec::new();
    pump_jsonl_with_limit(&mut stream, frame_bytes, &mut |line| {
        lengths.push(line.len())
    })
    .await
    .expect("an explicit larger limit must admit the large frame");
    assert_eq!(lengths, [frame_bytes]);
}

#[tokio::test]
async fn pump_applies_the_negotiated_frame_limit() {
    let negotiated = InitializeRequest {
        max_line_bytes: Some(5),
        ..InitializeRequest::default()
    }
    .negotiate(ProtocolCapabilities::default())
    .expect("initialization must accept a five-byte line limit");
    let mut lines = Vec::new();
    let error = pump_jsonl_with_limit(
        &mut b"12345\r\n123456\nafter\n".as_slice(),
        negotiated.max_line_bytes,
        &mut |line| lines.push(line),
    )
    .await
    .expect_err("the negotiated five-byte limit must reject six bytes");

    assert_eq!(lines, ["12345"]);
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        error.get_ref().and_then(|cause| cause.downcast_ref()),
        Some(&LineReadError::LineTooLong { max_line_bytes: 5 })
    );

    lines.clear();
    pump_jsonl_with_limit(&mut b"123456".as_slice(), 6, &mut |line| lines.push(line))
        .await
        .expect("a six-byte final line must fit the exact limit at EOF");
    assert_eq!(lines, ["123456"]);
}
