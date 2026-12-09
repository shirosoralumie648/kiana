use kiana_json::{stringify_canonical_lexical, stringify_canonical_utf16, stringify_native};
use serde_json::{Map, Value, json};

#[test]
fn lexical_order_applies_to_raw_keys_at_every_depth() {
    let value = json!({
        "2": { "a": [], "10": {}, "2": true },
        "!": [3, { "z": false, "a": null }, 1],
        "\u{e000}": 1,
        "\u{10000}": 2,
        "\n": "quote\" slash\\ \u{000f} \u{2028} 😀"
    });
    let lexical = format!(
        r#"{{"\n":"quote\" slash\\ \u000f {} 😀","!":[3,{{"a":null,"z":false}},1],"2":{{"10":{{}},"2":true,"a":[]}},"{}":1,"{}":2}}"#,
        '\u{2028}', '\u{e000}', '\u{10000}'
    );

    assert_eq!(stringify_canonical_lexical(&value), lexical);
    let mut swapped = value.as_object().unwrap().clone();
    swapped.shift_remove("\n");
    swapped.insert("\n".into(), value["\n"].clone());
    assert_eq!(
        stringify_canonical_lexical(&Value::Object(swapped)),
        lexical
    );
}

#[test]
fn utf16_order_and_js_numbers_match_chord_fingerprint_input() {
    let value = json!({
        "\u{e000}": [i64::MAX, -0.0, 1e-7],
        "\u{10000}": u64::MAX,
        "2": "\u{000b}😀",
        "10": "\"\\\u{0008}\t\n\r\u{000c}",
    });

    let expected = format!(
        r#"{{"10":"\"\\\b\t\n\r\f","2":"\u000b😀","{}":18446744073709552000,"{}":[9223372036854776000,0,1e-7]}}"#,
        '\u{10000}', '\u{e000}'
    );
    assert_eq!(stringify_canonical_utf16(&value), expected);
}

#[test]
fn native_and_lexical_writers_preserve_64_bit_integers() {
    let value = json!({
        "unsigned": [u64::MAX, 9_007_199_254_740_993u64],
        "2": [1e21, -0.0],
        "signed": [i64::MIN, i64::MAX, -9_007_199_254_740_993i64],
    });

    assert_eq!(
        stringify_native(&value),
        r#"{"unsigned":[18446744073709551615,9007199254740993],"2":[1e+21,0],"signed":[-9223372036854775808,9223372036854775807,-9007199254740993]}"#
    );
    assert_eq!(
        stringify_canonical_lexical(&value),
        r#"{"2":[1e+21,0],"signed":[-9223372036854775808,9223372036854775807,-9007199254740993],"unsigned":[18446744073709551615,9007199254740993]}"#
    );
}

#[test]
fn serializers_handle_deep_values_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            const DEPTH: usize = 4_096;
            let mut value = Value::Null;
            for _ in 0..DEPTH {
                let object = Map::from_iter([("a".to_owned(), value)]);
                value = Value::Array(vec![Value::Object(object)]);
            }

            let outputs = [
                stringify_canonical_lexical(&value),
                stringify_canonical_utf16(&value),
                stringify_native(&value),
            ];

            // Unwrap the test input iteratively because Value's destructor is recursive.
            for _ in 0..DEPTH {
                let Value::Array(mut array) = value else {
                    unreachable!();
                };
                let Value::Object(mut object) = array.pop().unwrap() else {
                    unreachable!();
                };
                value = object.remove("a").unwrap();
            }

            let expected = format!("{}null{}", r#"[{"a":"#.repeat(DEPTH), "}]".repeat(DEPTH));
            for output in outputs {
                assert_eq!(output, expected);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
