use kiana_json::JsonPrefixState::{Complete, Invalid, Prefix};
use kiana_json::{classify_json_prefix, parse};

#[test]
fn classifies_complete_values_with_json_whitespace() {
    for text in [
        "{}",
        " [ ] \n\r\t",
        "true",
        " false ",
        "null",
        "12",
        "-0",
        "0e-2",
        "3.14E+2",
        r#"{"😀":[0,{"empty":{},"value":"\u1234\\\/\"\b\f\n\r\t"}]}"#,
        r#""\uD800""#,
    ] {
        assert_eq!(classify_json_prefix(text), Complete, "input {text:?}");
        assert!(parse(text).is_ok(), "input {text:?}");
    }
}

#[test]
fn classifies_every_split_of_a_nested_document() {
    let text = r#"{"雪😀":[true,false,null,-0.125E+2,{"a":"\u1234\""}]}"#;
    for (index, _) in text.char_indices() {
        assert_eq!(
            classify_json_prefix(&text[..index]),
            Prefix,
            "input {:?}",
            &text[..index]
        );
    }
    assert_eq!(classify_json_prefix(text), Complete);
}

#[test]
fn distinguishes_truncated_tokens_from_invalid_syntax() {
    for text in [
        "", " \t\r\n", "tru", "f", "nul", "-", "123.", "1E+", "0e-", "\"\\", "\"\\u12",
    ] {
        assert_eq!(classify_json_prefix(text), Prefix, "input {text:?}");
    }
    for text in [
        "trux",
        "tru ",
        "01",
        "-01",
        "-.5",
        "123. ",
        "[1E+]",
        "1E+x",
        "+1",
        "1 2",
        "1\x0b",
        "\u{feff}{}",
        "NaN",
        "Infinity",
        "undefined",
        "\"\\q",
        "\"\\u12x",
        "\"\\u12\"",
        "\"a\nb\"",
        "\"a\tb",
        "[,",
        "[1,]",
        "{\"a\":1,}",
        "{\"a\" 1}",
        "{\"a\":]",
        "[1}",
        "{} []",
        "{foo:",
        "// comment\n{}",
    ] {
        assert_eq!(classify_json_prefix(text), Invalid, "input {text:?}");
        assert!(parse(text).is_err(), "input {text:?}");
    }
}

#[test]
fn classification_respects_the_parser_depth_limit() {
    let nested = "[".repeat(512);
    assert_eq!(classify_json_prefix(&nested), Prefix);
    let text = format!("{nested}{}", "]".repeat(512));
    assert_eq!(classify_json_prefix(&text), Complete);
    assert!(parse(&text).is_ok());
    let text = format!("{nested}[]{}", "]".repeat(512));
    assert_eq!(classify_json_prefix(&text), Invalid);
    assert!(parse(&text).is_err());
}
