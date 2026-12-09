use std::error::Error;

use kiana_json::js_parse::partial::{allow, errors as partial_errors, parse, parse_partial_native};
use kiana_json::{parse_streaming_native, stringify_native};
use serde_json::Value;

#[test]
fn positions_and_sources_follow_nested_errors_in_the_original_input() {
    let input = "\u{feff}\r\n  {\"🐙\":[1, @]}";
    let error = parse(input, allow::ALL & !allow::COLLECTION).unwrap_err();
    assert_eq!(error.kind, partial_errors::PartialErrorKind::Partial);
    assert!(error.message.starts_with("Expected '}' at end of object"));
    let array = error.cause.as_deref().unwrap();
    assert!(array.message.starts_with("Expected ']' at end of array"));

    let number = array.cause.as_deref().unwrap();
    assert_eq!(number.kind, partial_errors::PartialErrorKind::Malformed);
    let syntax = number.cause.as_deref().unwrap();
    assert_eq!(syntax.kind, partial_errors::PartialErrorKind::Syntax);
    assert_eq!(syntax.position, Some((2, 13)));
    assert!(syntax.message.contains("Unexpected token '@'"));
    assert!(syntax.display_friendly().ends_with("(line 2, column 13)"));
    assert_eq!(
        error
            .source()
            .unwrap()
            .downcast_ref::<partial_errors::PartialError>(),
        Some(array)
    );
    assert!(syntax.source().is_none());
}

#[test]
fn empty_partial_input_has_a_friendly_message_and_original_position() {
    for (input, position) in [("", (1, 1)), ("   ", (1, 4)), ("\u{feff}\r\n", (2, 1))] {
        let error = parse(input, allow::ALL).unwrap_err();
        assert_eq!(error.kind, partial_errors::PartialErrorKind::Plain);
        assert_eq!(error.to_string(), "JSON input is empty");
        assert_eq!(error.position, Some(position));
        assert!(error.display_friendly().starts_with("JSON input is empty"));
    }
}

#[test]
fn native_streaming_and_partial_recovery_keep_integer_precision() {
    let input = "\u{feff}{\"9\":[9007199254740993,-9223372036854775808,18446744073709551615],\"1\":18446744073709551615e+";
    let expected = r#"{"9":[9007199254740993,-9223372036854775808,18446744073709551615],"1":18446744073709551615}"#;
    let (snapshot, complete) = parse_streaming_native(input);
    assert!(!complete);
    assert_eq!(snapshot["9"][0].as_u64(), Some(9_007_199_254_740_993));
    assert_eq!(snapshot["9"][1].as_i64(), Some(i64::MIN));
    assert_eq!(snapshot["9"][2].as_u64(), Some(u64::MAX));
    assert_eq!(snapshot["1"].as_u64(), Some(u64::MAX));
    assert_eq!(stringify_native(&snapshot), expected);
    assert_eq!(parse_partial_native(input).unwrap(), snapshot);

    let (value, complete) = parse_streaming_native("9007199254740993.");
    assert!(!complete);
    assert_eq!(value.as_u64(), Some(9_007_199_254_740_993));
}

#[test]
fn native_streaming_repairs_string_escapes_without_rounding_sibling_numbers() {
    let input = "\u{feff}{\"2\":\"\\url{x}\",\"1\":9223372036854775807}";
    let (value, complete) = parse_streaming_native(input);
    assert!(complete);
    assert_eq!(value["2"], Value::String(r"\url{x}".into()));
    assert_eq!(value["1"].as_i64(), Some(i64::MAX));
    assert_eq!(
        stringify_native(&value),
        r#"{"2":"\\url{x}","1":9223372036854775807}"#
    );
}
