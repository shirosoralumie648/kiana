use kiana_json::{
    RadixOutOfRangeError, is_array_index, parse_native, stringify, stringify_native,
    stringify_native_pretty, stringify_pretty, stringify_pretty_with_indent, to_radix_string,
    try_to_radix_string,
};
use serde_json::json;

#[test]
fn native_pretty_round_trips_signed_and_unsigned_integers() {
    let input = r#"{"10":18446744073709551615,"2":[-9223372036854775808,9223372036854775807,9007199254740993],"empty":[{},[]]}"#;
    let value = parse_native(input).unwrap();
    let pretty = stringify_native_pretty(&value, 2);
    assert_eq!(
        pretty,
        concat!(
            "{\n  \"10\": 18446744073709551615,\n",
            "  \"2\": [\n    -9223372036854775808,\n    9223372036854775807,\n",
            "    9007199254740993\n  ],\n  \"empty\": [\n    {},\n    []\n  ]\n}",
        )
    );
    assert_eq!(parse_native(&pretty).unwrap(), value);
    assert_eq!(stringify_native_pretty(&value, 0), stringify_native(&value));
    assert_eq!(stringify_native_pretty(&value, 0), input);
    assert_eq!(
        stringify_native_pretty(&value, usize::MAX),
        stringify_native_pretty(&value, 10)
    );
}

#[test]
fn string_indentation_preserves_js_key_order_and_escaping() {
    let value = json!({"2": ["\t", {}, []], "1": true});
    assert_eq!(
        stringify_pretty_with_indent(&value, "\t"),
        "{\n\t\"1\": true,\n\t\"2\": [\n\t\t\"\\t\",\n\t\t{},\n\t\t[]\n\t]\n}"
    );
    assert_eq!(stringify_pretty_with_indent(&value, ""), stringify(&value));
    assert_eq!(
        stringify_pretty_with_indent(&value, "           \t"),
        stringify_pretty(&value, 10)
    );
}

#[test]
fn string_indentation_caps_utf16_code_units() {
    assert_eq!(
        stringify_pretty_with_indent(&json!([0]), ".........😀."),
        "[\n.........\u{fffd}0\n]"
    );
    assert_eq!(
        stringify_pretty_with_indent(&json!([0]), "😀😀😀😀😀😀"),
        "[\n😀😀😀😀😀0\n]"
    );
}

#[test]
fn exported_array_index_checks_ecmascript_boundaries() {
    for (key, index) in [("0", 0), ("42", 42), ("4294967294", u32::MAX - 1)] {
        assert_eq!(is_array_index(key), Some(index));
    }
    for key in [
        "",
        "00",
        "01",
        "-0",
        "+1",
        "1.0",
        "１",
        "4294967295",
        "4294967296",
    ] {
        assert_eq!(is_array_index(key), None, "{key:?}");
    }
}

#[test]
fn invalid_radix_is_safe_and_can_be_reported() {
    for radix in [0, 1, 37, u32::MAX] {
        assert_eq!(to_radix_string(-42.5, radix), "-42.5");
        assert_eq!(to_radix_string(f64::NAN, radix), "NaN");
        assert_eq!(
            try_to_radix_string(-42.5, radix),
            Err(RadixOutOfRangeError { radix })
        );
    }
    assert_eq!(try_to_radix_string(42.0, 2).unwrap(), "101010");
    assert_eq!(try_to_radix_string(42.0, 36).unwrap(), "16");
}
