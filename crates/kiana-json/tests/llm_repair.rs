use kiana_json::{
    parse, parse_config_json, parse_llm_json, parse_native_with_repair, parse_with_repair,
    parse_with_terminal_repair, strip_utf8_bom, try_repair,
};
use serde_json::json;

#[test]
fn repairs_fences_json5_syntax_and_python_values_together() {
    let input = "\u{feff} \r\n``` JSON5  \r\n\
                 { // an object with mixed syntax\r\n\
                 title: 'it\\'s \"JSON\" :)', /* first line\r\n\
                 second line */ 中文 /* before colon */: [True, False, None, /* last */],\r\n\
                 \\u006bey: {$inner2: 'https://example.com/* literal */',},\r\n\
                 True: 'None',\r\n\
                 }\r\n``` \r\n";
    let expected = json!({
        "title": "it's \"JSON\" :)",
        "中文": [true, false, null],
        "key": {"$inner2": "https://example.com/* literal */"},
        "True": "None",
    });
    assert_eq!(parse_llm_json(input).unwrap(), expected);
    assert_eq!(parse_with_terminal_repair(input).unwrap(), expected);
    let repaired = try_repair(input).expect("terminal JSON is repairable");
    assert_eq!(parse(&repaired).unwrap(), expected);
    assert_eq!(parse_llm_json("```\nTrue\n```").unwrap(), json!(true));
}

#[test]
fn preserves_valid_json_text_and_value() {
    let text = " \n{\"20\":\"False\", \"1\": \"//None/*x*/\", \"quoted\": \"```json\", \
                \"int\": 9007199254740993, \"negativeZero\":-0, \"value\":true}\t";
    let repaired = try_repair(text).unwrap();
    assert_eq!(repaired, text);
    assert_eq!(parse_llm_json(text).unwrap(), parse(text).unwrap());
}

#[test]
fn converts_json5_single_quote_escapes_and_line_continuations() {
    let source = "~~~json5\r{value: '\\x41\\0\\v\\\r\nB\\\u{2028}C'}\r~~~";
    assert_eq!(
        parse_llm_json(source).unwrap(),
        json!({"value": "A\0\u{b}BC"})
    );
}

#[test]
fn rejects_incomplete_documents_and_never_joins_tokens_across_comments() {
    for text in [
        "",
        "plain",
        "{name: True",
        "{name: 'incomplete}",
        "{name: None} unrelated prose",
        "```json\n{key: True}",
        "```json\n{key: True}\n```\ntrailing prose",
        "```text\n[1]\n```",
        "[Falsehood, NoneType]",
        "[NaN, Infinity]",
        "[1, /* comment */,]",
        "[, /* comment */]",
        "1/* between numbers */2",
        "tr/**/ue",
        "[1]/* unterminated",
    ] {
        assert!(try_repair(text).is_none(), "{text:?}");
        assert!(parse_llm_json(text).is_err(), "{text:?}");
    }
}

#[test]
fn maps_combined_repairs_back_to_original_utf16_coordinates() {
    let source = "\u{feff}\r\n``` JSON5\r\n{ /* α\r\nβ */ \
                  path: 'C:\\Users\\demo😀', numbers: [1,], flag: True, extra: ? }\r\n```";
    let line = source.lines().nth(3).unwrap();
    let column = line.split_once('?').unwrap().0.encode_utf16().count() + 1;
    assert_eq!(
        parse_llm_json(source).unwrap_err().position,
        Some((4, column))
    );

    let source = "```\r\n[1,\r\n```";
    assert_eq!(parse_llm_json(source).unwrap_err().position, Some((3, 1)));
}

#[test]
fn maps_legacy_failures_after_string_repairs_without_changing_the_v8_message() {
    let source = "{\"路径\":\"C:\\Users\\demo😀\nnext\", \"count\": 1,}";
    let error = parse_with_repair(source).unwrap_err();
    assert_eq!(error.position, Some((2, 19)));
    assert!(error.message.contains("(line 1 column"));

    let source = "{\"text\":\"ab\\u00";
    let error = parse_with_repair(source).unwrap_err();
    assert_eq!(error.position, Some((1, 16)));
    assert_eq!(
        error.message,
        "Unterminated string in JSON at position 16 (line 1 column 17)"
    );
}

#[test]
fn tolerates_only_a_leading_bom_and_tracks_it_in_config_coordinates() {
    let bom = '\u{feff}';
    let text = format!("{bom}{{\"mark\":\"{bom}\"}}");
    assert_eq!(strip_utf8_bom(&text), format!("{{\"mark\":\"{bom}\"}}"));
    let expected = json!({"mark": bom.to_string()});
    assert_eq!(parse_config_json(&text).unwrap(), expected);
    assert_eq!(parse_with_repair(&text).unwrap(), expected);
    assert_eq!(parse_llm_json(&text).unwrap(), expected);
    assert_eq!(
        parse_config_json("\u{feff}[?]").unwrap_err().position,
        Some((1, 3))
    );
    assert!(parse_config_json(" \u{feff}[]").is_err());
    assert!(parse_config_json("\u{feff}\u{feff}[]").is_err());
    assert!(parse_config_json("\u{feff}[1,]").is_err());
}

#[test]
fn native_string_repair_keeps_the_full_integer_range() {
    let text = "\u{feff}[18446744073709551615,-9223372036854775808,\"C:\\Users\"]";
    let value = parse_native_with_repair(text).unwrap();
    assert_eq!(value, json!([u64::MAX, i64::MIN, r"C:\Users"]));
}
