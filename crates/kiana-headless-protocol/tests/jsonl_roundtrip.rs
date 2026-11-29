use kiana_headless_protocol::jsonl::{
    JsonlLineReader, attach_jsonl_line_reader, pump_jsonl, serialize_json_line,
};
use kiana_json::js_parse::parse;

#[tokio::test]
async fn jsonl_reader_roundtrip() {
    let values = [
        parse(r#"{"text":"你好\nworld"}"#).unwrap(),
        parse(r#"{"n":2.0}"#).unwrap(),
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
    assert_eq!(parse(&lines[0]).unwrap(), values[0]);
    assert_eq!(parse(&lines[2]).unwrap(), values[1]);
    assert!(reader.finish().is_empty());

    let mut pumped = Vec::new();
    pump_jsonl(&mut stream.as_bytes(), &mut |line| pumped.push(line))
        .await
        .unwrap();
    assert_eq!(pumped, lines);

    let mut attached = Vec::new();
    attach_jsonl_line_reader(&mut stream.as_bytes(), &mut |line| attached.push(line))
        .await
        .unwrap();
    assert_eq!(attached, lines);
}
