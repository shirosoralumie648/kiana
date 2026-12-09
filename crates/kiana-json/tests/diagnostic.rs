use kiana_json::{
    JsonDiagnosticKind, ParseError, parse, parse_config_json_diagnostic, parse_diagnostic,
};

#[test]
fn unexpected_tokens_have_original_utf16_coordinates_and_a_code_frame() {
    let input = "{\r\n\t\"城市\": [\"😀\", @]\r\n}";
    let legacy = parse(input).unwrap_err();
    assert!(legacy.message.starts_with("Unexpected token '@'"));
    assert_eq!(legacy.position, Some((2, 15)));

    let error = parse_diagnostic(input).unwrap_err();
    assert_eq!(error.kind, JsonDiagnosticKind::UnexpectedToken);
    assert_eq!((error.line, error.column), (2, 15));
    assert_eq!(error.excerpt(), "\t\"城市\": [\"😀\", @]");
    assert_eq!(
        error.format_user_error(false),
        "JSON 2:15 Unexpected token.\n2 | \t\"城市\": [\"😀\", @]\n  | \t               ^"
    );
}

#[test]
fn structured_kinds_keep_specific_summaries() {
    for (input, kind, location) in [
        ("[1,]", JsonDiagnosticKind::TrailingComma, (1, 4)),
        ("{\"a\":1,}", JsonDiagnosticKind::TrailingComma, (1, 8)),
        ("/* boo */{}", JsonDiagnosticKind::CommentNotAllowed, (1, 1)),
        ("{'a':1}", JsonDiagnosticKind::SingleQuotedString, (1, 2)),
        ("{\"a\" 1}", JsonDiagnosticKind::MissingColon, (1, 6)),
        ("[1 2]", JsonDiagnosticKind::MissingCommaOrCloser, (1, 4)),
        ("\"a", JsonDiagnosticKind::UnterminatedString, (1, 3)),
        ("tr\r", JsonDiagnosticKind::UnexpectedToken, (1, 3)),
        ("\r\n", JsonDiagnosticKind::EmptyInput, (2, 1)),
        ("\r\ntru", JsonDiagnosticKind::UnexpectedEnd, (2, 4)),
    ] {
        let error = parse_diagnostic(input).unwrap_err();
        assert_eq!(error.kind, kind, "{input:?}");
        assert_eq!((error.line, error.column), location, "{input:?}");
    }
}

#[test]
fn redaction_omits_input_even_when_the_error_token_contains_it() {
    let input = "{\n  \"token\": \"secret-987654\", \"api_key\": private_token\n}";
    let legacy = parse(input).unwrap_err();
    assert!(legacy.message.contains("private"));
    let error = legacy.diagnostic(input);
    let visible = error.format_user_error(false);
    assert!(visible.contains("secret-987654"));
    assert!(visible.contains("private_token"));

    let redacted = error.format_user_error(true);
    assert!(redacted.starts_with("JSON 2:"));
    assert!(redacted.contains("^"));
    for shown in [redacted, error.to_string(), format!("{error:?}")] {
        for secret in ["secret-987654", "private_token", "api_key"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}

#[test]
fn strict_bom_is_visible_but_config_bom_is_stripped_at_the_start_only() {
    let legacy = parse("\u{feff}{}").unwrap_err();
    assert!(legacy.to_string().contains("UTF-8 BOM (U+FEFF)"));
    assert_eq!(
        legacy.message,
        "Unexpected token '\u{feff}', \"\u{feff}{}\" is not valid JSON"
    );
    let error = parse_diagnostic("\u{feff}{}").unwrap_err();
    assert_eq!(error.kind, JsonDiagnosticKind::LeadingBom);
    assert_eq!((error.line, error.column), (1, 1));
    assert!(error.to_string().contains("UTF-8 BOM (U+FEFF)"));
    assert!(
        error
            .format_user_error(false)
            .contains("<U+FEFF UTF-8 BOM>")
    );
    assert_eq!(
        parse_config_json_diagnostic("\u{feff}\"\u{feff}\"").unwrap(),
        "\u{feff}"
    );
    let failure = parse_config_json_diagnostic("\u{feff}[1,]").unwrap_err();
    assert_eq!((failure.line, failure.column), (1, 5));
    assert_eq!(failure.kind, JsonDiagnosticKind::TrailingComma);
    let interior = parse_config_json_diagnostic(" \u{feff}{}").unwrap_err();
    assert_eq!(interior.kind, JsonDiagnosticKind::UnexpectedToken);
    assert_eq!((interior.line, interior.column), (1, 2));
}

#[test]
fn opt_in_source_view_escapes_terminal_control_characters() {
    let error = parse_diagnostic("\"\x1b[2J\"").unwrap_err();
    let rendered = error.format_user_error(false);
    assert!(rendered.contains("\\u{1b}"));
    assert!(!rendered.contains('\x1b'));
    let manual = ParseError::new("external failure");
    assert_eq!(manual.position, None);
    assert_eq!(manual.to_string(), "external failure");
}
