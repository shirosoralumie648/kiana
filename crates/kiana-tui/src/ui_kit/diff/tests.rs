use super::*;
use crate::theme::test_lock;

fn diff_words(old: &str, new: &str) -> Vec<Change> {
    super::diff_words(old, new, &mut IntraLineBudget::new(""))
        .expect("fixture within the word diff limits")
}

fn added(value: &str) -> Change {
    Change {
        value: value.to_string(),
        added: true,
        removed: false,
    }
}

fn removed(value: &str) -> Change {
    Change {
        value: value.to_string(),
        added: false,
        removed: true,
    }
}

fn kept(value: &str) -> Change {
    Change {
        value: value.to_string(),
        added: false,
        removed: false,
    }
}

#[test]
fn diff_words_replaces_a_word() {
    assert_eq!(
        diff_words("foo bar", "foo baz"),
        vec![kept("foo "), removed("bar"), added("baz")]
    );
}

#[test]
fn diff_words_deletes_a_word_and_keeps_whitespace() {
    assert_eq!(
        diff_words("foo bar baz", "foo baz"),
        vec![kept("foo "), removed("bar "), kept("baz")]
    );
}

#[test]
fn diff_words_absorbs_pure_whitespace_differences() {
    // 公共片段取**新**文本的 token 拼接结果（jsdiff 的 buildValues 用 newTokens）。
    assert_eq!(diff_words("foo  bar", "foo bar"), vec![kept("foo bar")]);
    assert_eq!(diff_words("a\tb", "a b"), vec![kept("a b")]);
}

#[test]
fn diff_words_handles_identity_and_empty_inputs() {
    assert_eq!(diff_words("", ""), Vec::<Change>::new());
    assert_eq!(
        diff_words("same text", "same text"),
        vec![kept("same text")]
    );
    assert_eq!(diff_words("", "new"), vec![added("new")]);
    assert_eq!(diff_words("old", ""), vec![removed("old")]);
}

#[test]
fn diff_words_splits_cjk_per_character() {
    assert_eq!(
        diff_words("你好世界", "你好 Earth"),
        vec![kept("你好"), removed("世界"), added(" Earth")]
    );
}

#[test]
fn diff_words_multi_word_change() {
    assert_eq!(
        diff_words("the quick brown fox", "the slow brown fox"),
        vec![
            kept("the "),
            removed("quick"),
            added("slow"),
            kept(" brown fox")
        ]
    );
}

#[test]
fn diff_words_golden_fixtures() {
    let raw = include_str!("../../../tests/fixtures/diff_words.json");
    let cases: serde_json::Value = serde_json::from_str(raw).expect("parse fixture");
    let cases = cases.as_array().expect("fixture is an array");
    assert!(!cases.is_empty(), "fixture must not be empty");

    for case in cases {
        let old = case["old"].as_str().expect("old");
        let new = case["new"].as_str().expect("new");
        let expected: Vec<Change> = case["changes"]
            .as_array()
            .expect("changes")
            .iter()
            .map(|change| Change {
                value: change["value"].as_str().expect("value").to_string(),
                added: change["added"].as_bool().unwrap_or(false),
                removed: change["removed"].as_bool().unwrap_or(false),
            })
            .collect();
        assert_eq!(
            diff_words(old, new),
            expected,
            "diffWords({old:?}, {new:?}) mismatch"
        );
    }
}

#[test]
fn numbered_diff_golden_fixtures_match_marked_text() {
    let _guard = test_lock();
    let raw = include_str!("../../../tests/fixtures/diff_render.json");
    let cases: serde_json::Value = serde_json::from_str(raw).expect("parse fixture");
    let cases = cases.as_array().expect("fixture is an array");
    assert!(!cases.is_empty(), "fixture must not be empty");

    crate::theme::init_theme(Some("dark"), false);
    let theme = crate::theme::current_theme().unwrap();
    // The historical fixtures describe the numbered renderer before the public
    // entry point sanitizes controls and recognizes unified hunks.
    for case in cases {
        let diff_text = case["diffText"].as_str().expect("diffText");
        let expected = case["markedText"].as_str().expect("markedText");
        let rendered = render_numbered_diff(
            diff_text,
            Some(&theme),
            &mut IntraLineBudget::new(diff_text),
        );
        let marked = mark_inverse(&rendered);
        assert_eq!(marked, expected, "renderDiff({diff_text:?}) mismatch");
    }
}

fn mark_inverse(text: &str) -> String {
    strip_sgr(
        &text
            .replace("\x1b[7m", "<<INV>>")
            .replace("\x1b[27m", "<</INV>>"),
    )
}

/// 只去掉 SGR（主题的 fg/inverse 只产生 SGR 序列）。
fn strip_sgr(text: &str) -> String {
    static SGR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("\x1b\\[[0-9;]*m").expect("valid SGR regex"));
    SGR.replace_all(text, "").into_owned()
}

#[test]
fn parse_diff_line_preserves_captures_verbatim() {
    let parsed = parse_diff_line("+123 hello").expect("matches");
    assert_eq!(parsed.prefix, '+');
    assert_eq!(parsed.line_num, "123");
    assert_eq!(parsed.content, "hello");

    let parsed = parse_diff_line("  abc").expect("matches");
    assert_eq!(parsed.prefix, ' ');
    assert_eq!(parsed.line_num, "");
    assert_eq!(parsed.content, "abc");

    let parsed = parse_diff_line("  12 abc").expect("matches");
    assert_eq!(parsed.prefix, ' ');
    assert_eq!(parsed.line_num, " 12");
    assert_eq!(parsed.content, "abc");

    assert!(parse_diff_line("--- a/file").is_none());
    assert!(parse_diff_line("+++ b/file").is_none());
    assert!(parse_diff_line("+1").is_none());
    assert!(parse_diff_line("\\ No newline at end of file").is_none());
    assert!(parse_diff_line("").is_none());
    // JS 的 `.` 不匹配 `\r`，所以 CRLF 行解析失败。
    assert!(parse_diff_line("+123 hello\r").is_none());
}

#[test]
fn replace_tabs_uses_three_spaces() {
    assert_eq!(replace_tabs("a\tb\tc"), "a   b   c");
}

#[test]
fn render_intra_line_diff_strips_only_the_first_leading_whitespace() {
    let _guard = test_lock();
    crate::theme::init_theme(Some("dark"), false);
    let theme = crate::theme::current_theme().unwrap();
    let (removed_line, added_line) = render_intra_line_diff(
        "  foo bar",
        "  foo baz",
        Some(&theme),
        &mut IntraLineBudget::new(""),
    );
    let inverse_bar = theme.inverse("bar");
    assert_eq!(
        removed_line,
        format!("  foo {}", inverse_bar),
        "leading whitespace of the first removed part stays uncolored"
    );
    assert!(added_line.contains(&theme.inverse("baz")));
}

#[test]
fn render_diff_single_line_change_uses_intra_line_diff() {
    let _guard = test_lock();
    crate::theme::init_theme(Some("dark"), false);
    let theme = crate::theme::current_theme().unwrap();
    let output = render_diff("--- a/file\n-1 foo bar\n+1 foo baz", None);
    let lines: Vec<&str> = output.split('\n').collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].starts_with(&theme.get_fg_ansi(ThemeColor::ToolDiffContext)));
    assert!(lines[1].contains(&theme.inverse("bar")));
    assert!(lines[2].contains(&theme.inverse("baz")));
    assert_eq!(strip_sgr(&output), "--- a/file\n-1 foo bar\n+1 foo baz");
}

#[test]
fn render_diff_multi_line_block_shows_removed_before_added() {
    let _guard = test_lock();
    crate::theme::init_theme(Some("dark"), false);
    let output = render_diff("-1 a\n-2 b\n+1 c", None);
    assert_eq!(strip_sgr(&output), "-1 a\n-2 b\n+1 c");
    let lines: Vec<&str> = output.split('\n').collect();
    let theme = crate::theme::current_theme().unwrap();
    let removed_ansi = theme.get_fg_ansi(ThemeColor::ToolDiffRemoved);
    let added_ansi = theme.get_fg_ansi(ThemeColor::ToolDiffAdded);
    assert!(lines[0].starts_with(&removed_ansi));
    assert!(lines[1].starts_with(&removed_ansi));
    assert!(lines[2].starts_with(&added_ansi));
}

#[test]
fn render_diff_trailing_newline_keeps_an_empty_context_line() {
    let _guard = test_lock();
    crate::theme::init_theme(Some("dark"), false);
    let output = render_diff("abc\n", None);
    assert_eq!(strip_sgr(&output), "abc\n");
    assert_eq!(output.split('\n').count(), 2);
}

#[test]
fn render_diff_empty_input_renders_one_empty_context_line() {
    let _guard = test_lock();
    crate::theme::init_theme(Some("dark"), false);
    let output = render_diff("", None);
    assert_eq!(strip_sgr(&output), "");
    assert!(
        !output.is_empty(),
        "theme context still wraps the empty line"
    );
}
