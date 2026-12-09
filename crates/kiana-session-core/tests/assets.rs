//! Kiana Native 导出资产的大小、哈希、模板占位符和脚本完整性校验。

use sha2::{Digest, Sha256};

use kiana_session_core::export::assets::{
    HIGHLIGHT_MIN_JS, MARKED_CJK_FRIENDLY_MIN_JS, MARKED_MIN_JS, TEMPLATE_CSS, TEMPLATE_HTML,
    TEMPLATE_JS,
};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

#[test]
fn assets_match_native_sizes_and_hashes() {
    let expected: [(&str, &str, usize, &str); 6] = [
        (
            "template.html",
            TEMPLATE_HTML,
            2517,
            "2737550348cec3ed31506a5724d34fe0e4f8bf729e149141e9269dc674bb4ebe",
        ),
        (
            "template.css",
            TEMPLATE_CSS,
            23131,
            "c9d26cc314336192021d604c0f1a4a63115172b24d03500571379f9172c06fc9",
        ),
        (
            "template.js",
            TEMPLATE_JS,
            91977,
            "03b9f452d8bf953914527c4214a0984d752e984ffe5e1c58543bbf6732aed95b",
        ),
        (
            "vendor/marked.min.js",
            MARKED_MIN_JS,
            44640,
            "438eedfcf932a414d0d0bfeea32dc365c063563b8ca713b4687fc8f8b501e5e4",
        ),
        (
            "vendor/marked-cjk-friendly.min.js",
            MARKED_CJK_FRIENDLY_MIN_JS,
            4754,
            "93d2c938754cb24eef5b9ffecc268a98ef6beeb75dad614b0e874176aeeba565",
        ),
        (
            "vendor/highlight.min.js",
            HIGHLIGHT_MIN_JS,
            121727,
            "837a6fa5b0c736b52bbde2b2b6190f305da3fc9ed41681db5321507057b5c846",
        ),
    ];
    for (name, contents, size, hash) in expected {
        assert_eq!(contents.len(), size, "{name} size");
        assert_eq!(sha256_hex(contents.as_bytes()), hash, "{name} sha256");
    }
}

#[test]
fn template_placeholders_occur_exactly_once() {
    let html_placeholders = [
        "{{CSS}}",
        "{{JS}}",
        "{{SESSION_DATA}}",
        "{{MARKED_JS}}",
        "{{MARKED_CJK_FRIENDLY_JS}}",
        "{{HIGHLIGHT_JS}}",
    ];
    for placeholder in html_placeholders {
        assert_eq!(
            count(TEMPLATE_HTML, placeholder),
            1,
            "{placeholder} in template.html"
        );
    }
    assert_eq!(
        count(TEMPLATE_HTML, "{{"),
        6,
        "template.html placeholder total"
    );

    let css_placeholders = [
        "{{THEME_VARS}}",
        "{{BODY_BG}}",
        "{{CONTAINER_BG}}",
        "{{INFO_BG}}",
    ];
    for placeholder in css_placeholders {
        assert_eq!(
            count(TEMPLATE_CSS, placeholder),
            1,
            "{placeholder} in template.css"
        );
    }
    assert_eq!(
        count(TEMPLATE_CSS, "{{"),
        4,
        "template.css placeholder total"
    );
}

#[test]
fn vendor_version_headers_are_pinned() {
    assert!(MARKED_MIN_JS.contains("marked v18.0.11"));
    assert!(MARKED_CJK_FRIENDLY_MIN_JS.contains("marked-cjk-friendly v0.1.2"));
    assert!(HIGHLIGHT_MIN_JS.contains("Highlight.js v11.9.0"));
}

#[test]
fn assets_contain_the_markers_the_ported_tests_assert() {
    // whitespace 测试（template.css）。
    assert!(TEMPLATE_CSS.contains(".ansi-line"));
    assert!(TEMPLATE_CSS.contains("white-space: pre-wrap"));
    assert!(TEMPLATE_CSS.contains("white-space: pre;"));
    assert!(TEMPLATE_CSS.contains(".output-preview > div:not(.expand-hint)"));
    assert!(TEMPLATE_CSS.contains(".output-full > div:not(.expand-hint)"));

    // xss / skill-block / system-message 测试（template.js）。
    for marker in [
        "sanitizeMarkdownUrl",
        "parseSkillBlock",
        "skillBlock.userMessage",
        "hasUserContent",
        "tree-role-skill",
        "renderSystemPromptBlock",
        "renderToolsList",
        "describeSystemUpdate",
        "renderSystemMessageUpdate",
        "getSystemMessageText",
        "isLeadingSystemEntry",
        "safeMarkedParse",
    ] {
        assert!(TEMPLATE_JS.contains(marker), "template.js marker {marker}");
    }
}

#[test]
fn inlined_scripts_preserve_javascript_literals_and_regexes() {
    let data = kiana_session_core::export::SessionData {
        header: serde_json::Value::Null,
        entries: Vec::new(),
        leaf_id: None,
        system_prompt: None,
        tools: None,
        rendered_tools: None,
    };
    let html = kiana_session_core::export::generate_html(&data, Some("dark")).expect("generate");
    assert!(
        html.contains(TEMPLATE_JS),
        "viewer source must be preserved"
    );
    assert!(html.contains("$${totalCost.toFixed(3)}"));
    assert!(html.contains(&HIGHLIGHT_MIN_JS.replace("<!--", r"\x3C!--")));
    assert!(html.contains(&MARKED_MIN_JS.replace("<!--", r"\x3C!--")));
    assert!(html.contains(MARKED_CJK_FRIENDLY_MIN_JS));
}
