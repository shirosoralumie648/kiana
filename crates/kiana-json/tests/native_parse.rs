use kiana_json::{parse, parse_native, stringify, stringify_native};
use serde_json::Value;

#[test]
fn native_round_trip_preserves_nested_integer_values_and_key_order() {
    let text = r#"{"z":[9007199254740993,9007199254740994,-9007199254740993],"2":{"__proto__":-9223372036854775808,"a":9223372036854775807},"1":18446744073709551615}"#;
    let value = parse_native(text).unwrap();
    assert_eq!(value["z"][0].as_u64(), Some(9_007_199_254_740_993));
    assert_eq!(value["z"][1].as_u64(), Some(9_007_199_254_740_994));
    assert_eq!(value["z"][2].as_i64(), Some(-9_007_199_254_740_993));
    assert_eq!(value["2"]["__proto__"].as_i64(), Some(i64::MIN));
    assert_eq!(value["2"]["a"].as_i64(), Some(i64::MAX));
    assert_eq!(value["1"].as_u64(), Some(u64::MAX));
    assert_eq!(stringify_native(&value), text);

    let js = parse(text).unwrap();
    assert_eq!(js["z"][0].as_u64(), Some(9_007_199_254_740_992));
    assert!(js["z"][1].as_u64().is_none());
    assert_eq!(js["z"][0].as_f64(), Some(9_007_199_254_740_992.0));
    assert_eq!(
        stringify(&js),
        r#"{"1":18446744073709552000,"2":{"__proto__":-9223372036854776000,"a":9223372036854776000},"z":[9007199254740992,9007199254740994,-9007199254740992]}"#
    );
}

#[test]
fn native_float_fallback_and_signed_zero() {
    let floats: [(&str, f64); 5] = [
        ("1.0", 1.0),
        ("1E+2", 100.0),
        ("18446744073709551616", 18_446_744_073_709_551_616.0),
        ("-9223372036854775809", -9_223_372_036_854_775_808.0),
        ("-0", -0.0),
    ];
    for (text, expected) in floats {
        let number = parse_native(text).unwrap();
        assert!(number.is_f64(), "{text}");
        assert_eq!(
            number.as_f64().unwrap().to_bits(),
            expected.to_bits(),
            "{text}"
        );
    }

    assert!(parse_native("1e400").is_err());
    assert_eq!(parse("1e400").unwrap(), Value::Null);
}

#[test]
fn native_parse_shares_strict_syntax_and_depth_limit() {
    for text in ["+1", "01", "1.", "1E+", "[1,]", r#"{"a":1}2"#] {
        assert_eq!(parse_native(text).unwrap_err(), parse(text).unwrap_err());
    }

    let mut nested = format!("{}1{}", "[".repeat(512), "]".repeat(512));
    assert!(parse_native(&nested).is_ok());
    nested.insert(0, '[');
    nested.push(']');
    assert_eq!(
        parse_native(&nested).unwrap_err().message,
        "JSON nesting limit exceeded"
    );
}
