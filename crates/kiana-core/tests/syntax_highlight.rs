use std::sync::Arc;

use kiana_core::syntax_highlight::{
    HighlightFormatter, HighlightOptions, HighlightTheme, eager_languages, highlight,
    load_all_highlight_languages, render_highlighted_html, supports_language,
};

fn formatter<F>(f: F) -> HighlightFormatter
where
    F: Fn(&str) -> String + Send + Sync + 'static,
{
    Arc::new(f)
}

fn theme<const N: usize>(pairs: [(&str, HighlightFormatter); N]) -> HighlightTheme {
    pairs
        .into_iter()
        .map(|(name, formatter)| (name.to_string(), formatter))
        .collect()
}

fn marker(name: &'static str) -> HighlightFormatter {
    formatter(move |text| format!("[{name}:{text}]"))
}

fn highlight_with(code: &str, language: &str, theme: HighlightTheme) -> String {
    highlight(
        code,
        &HighlightOptions {
            language: Some(language.to_string()),
            ignore_illegals: true,
            theme,
            ..HighlightOptions::default()
        },
    )
}

#[test]
fn renders_highlighted_spans_with_the_provided_theme() {
    let rendered = render_highlighted_html(
        r#"<span class="hljs-keyword">const</span> value"#,
        &theme([("keyword", marker("keyword"))]),
    );
    assert_eq!(rendered, "[keyword:const] value");
}

#[test]
fn decodes_html_entities_emitted_by_highlight_js() {
    let rendered = render_highlighted_html(
        "&lt;tag attr=&quot;value&quot;&gt;&amp;#x41;&#65;&lt;/tag&gt;",
        &HighlightTheme::new(),
    );
    assert_eq!(rendered, "<tag attr=\"value\">&#x41;A</tag>");
}

#[test]
fn inherits_parent_formatting_for_unmapped_nested_scopes() {
    let interpolation = format!("${}{}", "{", "x}");
    let rendered = render_highlighted_html(
        &format!(
            r#"<span class="hljs-string">a<span class="hljs-subst">{interpolation}</span>b</span>"#
        ),
        &theme([("string", marker("string"))]),
    );
    assert_eq!(
        rendered,
        format!("[string:a][string:{interpolation}][string:b]")
    );
}

#[test]
fn keeps_parent_formatting_across_unscoped_nested_spans() {
    let rendered = render_highlighted_html(
        r#"<span class="hljs-string">a<span class="language-xml">b</span>c</span>"#,
        &theme([("string", marker("string"))]),
    );
    assert_eq!(rendered, "[string:a][string:b][string:c]");
}

#[test]
fn highlights_typescript_keywords_and_numbers() {
    assert!(supports_language("typescript"));
    let rendered = highlight(
        "const value = 1",
        &HighlightOptions {
            language: Some("typescript".to_string()),
            ignore_illegals: true,
            theme: theme([("keyword", marker("keyword")), ("number", marker("number"))]),
            ..HighlightOptions::default()
        },
    );
    assert!(rendered.contains("[keyword:const]"));
    assert!(rendered.contains("[number:1]"));
}

#[test]
fn leaves_empty_lines_unformatted() {
    let rendered = render_highlighted_html(
        "<span class=\"hljs-string\">a\n\nb</span>",
        &theme([("string", marker("s"))]),
    );
    assert_eq!(rendered, "[s:a]\n\n[s:b]");
}

#[test]
fn resolves_scope_by_dot_dash_prefix_and_default() {
    let rendered = render_highlighted_html(
        r#"<span class="hljs-string.regexp">a</span><span class="hljs-meta-keyword">b</span><span class="hljs-unknown">c</span>"#,
        &theme([
            ("string", marker("string")),
            ("meta", marker("meta")),
            ("default", marker("default")),
        ]),
    );
    assert_eq!(rendered, "[string:a][meta:b][default:c]");
}

#[test]
fn ignores_tags_that_are_not_span_openers() {
    let rendered = render_highlighted_html("<spanner>x</spanner>", &HighlightTheme::new());
    assert_eq!(rendered, "<spanner>x</spanner>");
}

#[test]
fn handles_span_openers_without_a_class() {
    let rendered = render_highlighted_html(r#"<span>a</span>"#, &theme([("default", marker("d"))]));
    assert_eq!(rendered, "[d:a]");
}

#[test]
fn decodes_entities_at_utf16_indices() {
    let rendered = render_highlighted_html("😀&amp;🙂&#65;", &HighlightTheme::new());
    assert_eq!(rendered, "😀&🙂A");
}

#[test]
fn leaves_unknown_and_overlong_entities_untouched() {
    let rendered = render_highlighted_html("&nbsp;&amp&#123456789012345;", &HighlightTheme::new());
    assert_eq!(rendered, "&nbsp;&amp&#123456789012345;");
}

#[test]
fn formats_text_after_unclosed_span_tag_verbatim() {
    let rendered = render_highlighted_html("<span class", &HighlightTheme::new());
    assert_eq!(rendered, "<span class");
}

#[test]
fn formats_across_adjacent_spans() {
    let rendered = render_highlighted_html(
        r#"<span class="hljs-keyword">a</span><span class="hljs-number">b</span>"#,
        &theme([("keyword", marker("k")), ("number", marker("n"))]),
    );
    assert_eq!(rendered, "[k:a][n:b]");
}

#[test]
fn eager_languages_lists_twenty_one_names() {
    assert_eq!(eager_languages().len(), 21);
    assert_eq!(eager_languages()[0], "python");
    assert_eq!(eager_languages()[20], "lua");
    assert!(eager_languages().iter().all(|name| supports_language(name)));
}

#[test]
fn colors_each_line_of_python_docstrings_independently() {
    let code = "\"\"\"\nline one\n\nline two\n\"\"\"\nafter";
    let rendered = highlight_with(code, "python", theme([("string", marker("string"))]));
    assert_eq!(
        rendered,
        "[string:\"\"\"]\n[string:line one]\n\n[string:line two]\n[string:\"\"\"]\nafter"
    );
}

#[test]
fn marks_python_decorators_as_meta() {
    let rendered = highlight_with("@decorator", "python", theme([("meta", marker("muted"))]));
    assert_eq!(rendered, "[muted:@decorator]");
}

#[test]
fn marks_javascript_regexp_literals() {
    let rendered = highlight_with(
        "const re = /foo+/gi;",
        "javascript",
        theme([("regexp", marker("string"))]),
    );
    assert_eq!(rendered, "const re = [string:/foo+/gi];");
}

#[test]
fn colors_diff_additions_and_deletions() {
    let rendered = highlight_with(
        "-old\n+new\n",
        "diff",
        theme([
            ("addition", marker("added")),
            ("deletion", marker("removed")),
        ]),
    );
    assert_eq!(rendered, "[removed:-old]\n[added:+new]\n");
}

#[test]
fn marks_html_tag_names() {
    let rendered = highlight_with("<div></div>", "html", theme([("name", marker("keyword"))]));
    assert_eq!(rendered, "<[keyword:div]></[keyword:div]>");
}

#[test]
fn colors_json_attribute_names_and_literals() {
    let rendered = highlight_with(
        r#"{"a": 1, "b": true}"#,
        "json",
        theme([
            ("attr", marker("attr")),
            ("number", marker("number")),
            ("literal", marker("literal")),
        ]),
    );
    assert_eq!(
        rendered,
        "{[attr:\"a\"]: [number:1], [attr:\"b\"]: [literal:true]}"
    );
}

#[test]
fn falls_back_to_plaintext_for_unknown_languages() {
    let rendered = highlight_with(
        "<tag> & \"quoted\"",
        "not-a-language",
        HighlightTheme::new(),
    );
    assert_eq!(rendered, "<tag> & \"quoted\"");
}

#[test]
fn highlight_round_trips_with_an_empty_theme() {
    let cases = [
        (
            "python",
            "\"\"\"doc\"\"\"\n@dec\ndef f(a=1):  # c\n    return '<&>'",
        ),
        (
            "typescript",
            "const x: number = 1; // hi\nconst s = `a${x}b`;",
        ),
        ("javascript", "const re = /foo+/gi; <div> & 'x'"),
        ("html", "<div class=\"a\">&amp;</div>"),
        ("diff", "--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n-old\n+new\n"),
        ("json", "{\"a\": \"b\\\"c\", \"n\": -1.5e3}"),
        (
            "rust",
            "fn f<'a>(x: &'a str) -> String { x.to_owned() } // é",
        ),
        ("bash", "echo \"hi $x\" && echo 'a&b'"),
        ("ruby", "def f(a = 1)\n  \"x#{a}\"\nend"),
    ];
    for (language, code) in cases {
        let rendered = highlight_with(code, language, HighlightTheme::new());
        assert_eq!(rendered, code, "round trip failed for {language}");
    }
}

#[test]
fn highlight_without_language_uses_auto_detection() {
    let code = "fn main() { let x = 1; }";
    let rendered = highlight(
        code,
        &HighlightOptions {
            language_subset: Some(vec!["rust".to_string()]),
            theme: theme([("keyword", marker("k"))]),
            ..HighlightOptions::default()
        },
    );
    assert!(rendered.contains("[k:fn]"));
}

#[test]
fn auto_detection_ignores_unknown_language_subset_entries() {
    let rendered = highlight(
        "def foo():\n    pass\n",
        &HighlightOptions {
            language_subset: Some(vec!["not-a-language".to_string()]),
            ..HighlightOptions::default()
        },
    );
    assert_eq!(rendered, "def foo():\n    pass\n");
}

#[test]
fn decodes_entities_with_leading_whitespace_inside_the_name() {
    // `Number.parseInt` 会跳过前导空白（含 U+3000/U+FEFF），解码长度按 UTF-16 计。
    let cases = [
        ("&#\u{3000} 65;x", "Ax"),
        ("&#\u{3000}65;x", "Ax"),
        ("&#x\u{3000}41;y", "Ay"),
        ("&#\u{FEFF}65;z", "Az"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            render_highlighted_html(input, &HighlightTheme::new()),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn renders_thousands_of_entities_linearly() {
    let mut html = String::new();
    for _ in 0..4000 {
        html.push_str("&amp;");
    }
    let rendered = render_highlighted_html(&html, &HighlightTheme::new());
    assert_eq!(rendered, "&".repeat(4000));
}

#[test]
fn matches_js_whitespace_semantics_in_class_attributes() {
    let theme = theme([("keyword", marker("k")), ("default", marker("d"))]);
    let cases = [
        ("<span \u{FEFF}class=\"hljs-keyword\">a</span>", "[k:a]"),
        ("<span \u{85}class=\"hljs-keyword\">a</span>", "[d:a]"),
        ("<span class=\"hljs-keyword\u{85}foo\">a</span>", "[d:a]"),
        ("<span class=\"hljs-keyword\u{FEFF}foo\">a</span>", "[k:a]"),
        (
            "<span\u{2028}class=\"hljs-keyword\">a</span>",
            "[d:<span\u{2028}class=\"hljs-keyword\">a]",
        ),
        (
            "<span\u{A0}class=\"hljs-keyword\">a</span>",
            "[d:<span\u{A0}class=\"hljs-keyword\">a]",
        ),
        ("<span class=\"hljs-keyword\u{2029}foo\">a</span>", "[k:a]"),
        ("<span class=\"hljs-keyword\u{3000}foo\">a</span>", "[k:a]"),
        ("<span class=\"hljs-keyword\u{A0}foo\">a</span>", "[k:a]"),
    ];
    for (html, expected) in cases {
        assert_eq!(render_highlighted_html(html, &theme), expected, "{html:?}");
    }
}

#[tokio::test]
async fn resolves_real_syntaxes_and_aliases_before_and_after_preloading() {
    let languages = [
        "RUST",
        "rs",
        "PYTHON",
        "py",
        "TypeScript",
        "ts",
        "tsx",
        "JavaScript",
        "mjs",
        "Go",
        "go",
        "yaml",
        "yml",
        "toml",
        "json",
        "sql",
        "markdown",
        "md",
        "html",
        "xml",
        "css",
        "bash",
        "sh",
        "diff",
        "patch",
        "txt",
        "plaintext",
        "Makefile",
    ];
    for name in languages {
        assert!(supports_language(name), "language {name}");
    }
    load_all_highlight_languages().await;
    for name in languages {
        assert!(supports_language(name), "language {name}");
    }
    assert!(!supports_language(""));
    assert!(!supports_language("not-a-language"));
}

#[test]
fn highlights_the_required_languages_with_theme_scopes() {
    let cases = [
        ("rs", "const NUM: i32 = 1;", "keyword", "const"),
        (
            "ts",
            "interface Service { run(): void; }",
            "keyword",
            "interface",
        ),
        ("js", "const re = /foo+/gi;", "regexp", "/foo+/gi"),
        ("py", "def func(): pass", "keyword", "def"),
        ("go", "package main\nfunc main() {}", "keyword", "package"),
        ("yaml", "enabled: true", "attr", "enabled"),
        ("toml", "[tool]\ncount = 12", "attr", "count"),
        ("toml", "title = \"Kiana\"", "string", "\"Kiana\""),
        ("json", "{\"enabled\": true}", "literal", "true"),
        ("sql", "SELECT id FROM users;", "keyword", "SELECT"),
        ("md", "# Heading\n\n**bold**", "strong", "**bold**"),
        ("html", "<script>const x = 1;</script>", "keyword", "const"),
        (
            "html",
            "<style>.box { color: red; }</style>",
            "attr",
            ".box",
        ),
        ("css", ".box { margin: 1px; }", "number", "1"),
        ("bash", "if true; then echo yes; fi", "keyword", "if"),
    ];
    for (language, code, scope, token) in cases {
        let rendered = highlight_with(code, language, theme([(scope, marker(scope))]));
        let expected = format!("[{scope}:{token}]");
        assert!(
            rendered.contains(&expected),
            "{language}: expected {expected} in {rendered}"
        );
    }
}

#[test]
fn applies_the_default_formatter_to_plaintext_per_nonempty_line() {
    let code = "<hi>&\n\n🚲\n";
    let rendered = highlight_with(code, "not-a-language", theme([("default", marker("d"))]));
    assert_eq!(rendered, "[d:<hi>&]\n\n[d:🚲]\n");
}

#[test]
fn falls_back_when_line_size_line_count_or_block_size_exceeds_budget() {
    let short = "const n: i32 = 1;\n";
    let colors = theme([("keyword", marker("k"))]);
    assert!(highlight_with(short, "rust", colors.clone()).contains("[k:const]"));
    for code in [
        format!("{short}//{}", "ä".repeat(4096)),
        short.repeat(10_001),
        format!("{short}{}", format!("{}\n", " ".repeat(3500)).repeat(150)),
    ] {
        assert_eq!(highlight_with(&code, "rust", colors.clone()), code);
    }
}

#[test]
fn strict_mode_rejects_illegal_grammar_tokens() {
    let code = "{\"one\": 1, bogus}";
    let mut options = HighlightOptions {
        language: Some("json".into()),
        theme: theme([("number", marker("n"))]),
        ..HighlightOptions::default()
    };
    assert_eq!(highlight(code, &options), code);
    options.ignore_illegals = true;
    assert!(highlight(code, &options).contains("[n:1]"));
}
