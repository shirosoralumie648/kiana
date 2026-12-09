// Keep the former highlight.js fixture corpus as multilingual source inputs.
use std::sync::{Arc, LazyLock};

use kiana_core::syntax_highlight::{
    HighlightFormatter, HighlightOptions, HighlightTheme, highlight, render_highlighted_html,
    supports_language,
};

/// highlight.js 10.7.3 的全部 scope 名（CSS class 去掉 `hljs-` 前缀）。
const GATE_SCOPES: &[&str] = &[
    "keyword",
    "built_in",
    "type",
    "literal",
    "number",
    "regexp",
    "string",
    "subst",
    "symbol",
    "class",
    "function",
    "title",
    "params",
    "comment",
    "doctag",
    "meta",
    "meta-keyword",
    "meta-string",
    "section",
    "tag",
    "name",
    "attr",
    "attribute",
    "variable",
    "bullet",
    "code",
    "emphasis",
    "strong",
    "formula",
    "link",
    "quote",
    "selector-tag",
    "selector-id",
    "selector-class",
    "selector-attr",
    "selector-pseudo",
    "template-tag",
    "template-variable",
    "addition",
    "deletion",
];

fn gate_theme() -> HighlightTheme {
    let mk = |scope: &'static str| -> HighlightFormatter {
        Arc::new(move |t: &str| format!("⟦{scope}⟧{t}"))
    };
    GATE_SCOPES
        .iter()
        .map(|s| ((*s).to_string(), mk(s)))
        .collect()
}

fn read_fixture() -> serde_json::Value {
    let text = include_str!("fixtures/syntax_port_corpus.json");
    serde_json::from_str(text).expect("valid fixture json")
}

#[test]
fn render_output_matches_the_typescript_reference() {
    let fixture = read_fixture();
    let theme: HighlightTheme = GATE_SCOPES
        .iter()
        .copied()
        .chain(["default"])
        .map(|scope| {
            let formatter: HighlightFormatter =
                Arc::new(move |text| format!("[{scope}]{text}[/{scope}]"));
            (scope.to_owned(), formatter)
        })
        .collect();
    for entry in fixture["render"].as_array().unwrap() {
        let html = entry["html"].as_str().unwrap();
        let expected = entry["output"].as_str().unwrap();
        let actual = render_highlighted_html(html, &theme);
        assert_eq!(actual, expected, "html={html:?}");
    }
}

fn check_highlight(code: &str, language: &str, theme: &HighlightTheme) -> bool {
    assert!(supports_language(language), "missing {language} grammar");
    let rendered = highlight(
        code,
        &HighlightOptions {
            language: Some(language.to_owned()),
            ignore_illegals: true,
            theme: theme.clone(),
            ..HighlightOptions::default()
        },
    );
    static ANNOTATIONS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new("⟦[a-z_-]+⟧").unwrap());
    assert_eq!(ANNOTATIONS.replace_all(&rendered, ""), code, "{language}");
    rendered != code
}

#[test]
fn multilingual_corpus_preserves_source_and_uses_each_grammar() {
    let fixture = read_fixture();
    let theme = gate_theme();
    for (language, entries) in fixture["languages"].as_object().unwrap() {
        assert!(
            entries
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| check_highlight(entry["code"].as_str().unwrap(), language, &theme))
                .collect::<Vec<_>>()
                .contains(&true),
            "{language} yielded no colored tokens in the corpus"
        );
    }
}

#[test]
fn historical_declaration_cases_preserve_all_text() {
    let source = include_str!("fixtures/syntax_regressions.json");
    let fixture: serde_json::Value = serde_json::from_str(source).unwrap();
    let theme = gate_theme();
    let mut uncolored = Vec::new();
    for entry in fixture["cases"].as_array().unwrap() {
        let code = entry["code"].as_str().unwrap();
        let language = entry["language"].as_str().unwrap();
        if !check_highlight(code, language, &theme) {
            uncolored.push(format!("{language}: {code:?}"));
        }
    }
    assert!(uncolored.is_empty(), "uncolored inputs: {uncolored:?}");
}
