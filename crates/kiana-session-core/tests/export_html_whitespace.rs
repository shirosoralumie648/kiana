//! Preserve whitespace in the export template and ANSI line rendering.

use kiana_session_core::export::ansi_lines_to_html;
use kiana_session_core::export::assets::TEMPLATE_CSS;
use regex::Regex;

// it("preserves whitespace for plain-text tool output lines without preserving template
//     whitespace")
#[test]
fn preserves_whitespace_for_plain_text_tool_output_lines_without_preserving_template_whitespace() {
    let css = TEMPLATE_CSS;

    assert!(
        Regex::new(
            r"\.output-preview > div:not\(\.expand-hint\),\s*\.output-full > div:not\(\.expand-hint\) \{[\s\S]*?white-space:\s*pre-wrap;"
        )
        .unwrap()
        .is_match(css),
        "expected per-line pre-wrap rule"
    );
    assert!(
        Regex::new(r"\.ansi-line\s*\{[\s\S]*?white-space:\s*pre;")
            .unwrap()
            .is_match(css),
        "expected .ansi-line pre"
    );
    assert!(
        !Regex::new(r"\.output-preview,\s*\.output-full\s*\{[\s\S]*?white-space:\s*pre-wrap;")
            .unwrap()
            .is_match(css),
        "must not apply pre-wrap to the whole output block"
    );
}

// it("does not insert source whitespace between ANSI-rendered lines")
#[test]
fn does_not_insert_source_whitespace_between_ansi_rendered_lines() {
    assert_eq!(
        ansi_lines_to_html(&["one".to_string(), "two".to_string()]),
        "<div class=\"ansi-line\">one</div><div class=\"ansi-line\">two</div>"
    );
}
