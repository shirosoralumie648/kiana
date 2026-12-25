use std::process::Command;
use std::sync::Once;
use std::time::{Duration, Instant};

use kiana_tui::TerminalColorMode;
use kiana_tui::theme::{ThemeColor, current_theme, list_available_themes, set_theme_instance};
use kiana_tui::ui_kit::{
    ConfigurableDiffOptions, render_diff, render_diff_page, render_diff_with_options,
};

fn setup_color(test: &str) -> bool {
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    let dumb_terminal = std::env::var_os("TERM").is_some_and(|value| value == "dumb");
    if no_color || dumb_terminal {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!(test), "--nocapture"])
            .env_remove("NO_COLOR")
            .env("TERM", "xterm-256color")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        if !child.stderr.is_empty() {
            eprint!("{}", String::from_utf8_lossy(&child.stderr));
        }
        return false;
    }

    static THEME: Once = Once::new();
    THEME.call_once(|| {
        let dark = &list_available_themes(&[]).themes[0];
        set_theme_instance(dark.resolve(Some(TerminalColorMode::Truecolor)).unwrap());
    });
    true
}

#[test]
fn diff_entries_strip_external_terminal_sequences() {
    let options = ConfigurableDiffOptions::default();
    for sequence in [
        "\x1b[31m\x1b[39m",
        "\u{009b}31m\u{009b}39m",
        "\x1b]8;;https://example.invalid\x1b\\\x1b]8;;\x1b\\",
        "\u{009d}999;unused\u{009c}",
        "\x1bPunused\x1b\\",
        "\x07\x08\x0b\x7f\u{0085}\u{202e}\u{2067}",
    ] {
        for (header, minus, plus) in [("", "-1 ", "+1 "), ("@@ -1 +1 @@\n", "-", "+")] {
            let clean = format!("{header}{minus}old text\n{plus}new text");
            let marked = format!("{header}{minus}old text\n{plus}new{sequence} text");
            assert_eq!(render_diff(&marked, None), render_diff(&clean, None));
            assert_eq!(
                render_diff_page(&marked, &options, 0),
                render_diff_page(&clean, &options, 0)
            );
        }
    }
}

#[test]
fn unterminated_control_string_does_not_consume_the_next_patch_line() {
    let clean = "@@ -1 +1 @@\n-old text\n+new text";
    let marked = "@@ -1 +1 @@\n-old text\x1b]999;unused\n+new text";
    let options = ConfigurableDiffOptions {
        no_color: true,
        ..Default::default()
    };

    assert_eq!(render_diff(marked, None), render_diff(clean, None));
    assert_eq!(
        render_diff_page(marked, &options, 0),
        render_diff_page(clean, &options, 0)
    );
}

#[test]
fn default_unified_diff_uses_added_and_removed_colors() {
    if !setup_color("default_unified_diff_uses_added_and_removed_colors") {
        return;
    }
    let hunk = "@@ -1 +1 @@\n-old text\n+new text";
    let patch =
        format!("diff --git a/example.js b/example.js\n--- a/example.js\n+++ b/example.js\n{hunk}");
    let page = render_diff_page(&patch, &ConfigurableDiffOptions::default(), 0);
    assert_eq!(page.total_lines, 6);
    assert_eq!(page.next_line, None);

    let theme = current_theme().unwrap();
    let removed = theme.get_fg_ansi(ThemeColor::ToolDiffRemoved);
    let added = theme.get_fg_ansi(ThemeColor::ToolDiffAdded);
    assert!(!removed.is_empty());
    assert_ne!(removed, added);
    for output in [page.text, render_diff(hunk, None)] {
        let mut lines = output.lines().rev();
        assert!(lines.next().unwrap().starts_with(&format!("{added}+")));
        assert!(lines.next().unwrap().starts_with(&format!("{removed}-")));
    }
}

fn render_page_with_word_highlight(input: &str) -> String {
    render_diff_with_options(
        input,
        &ConfigurableDiffOptions {
            word_level: true,
            ..Default::default()
        },
    )
}

fn assert_whole_line_colors(output: &str, old: &str, new: &str) {
    let theme = current_theme().unwrap();
    let mut lines = output.lines();
    let removed = theme.fg(ThemeColor::ToolDiffRemoved, &format!("-1 {old}"));
    let added = theme.fg(ThemeColor::ToolDiffAdded, &format!("+1 {new}"));
    assert!(
        lines.next() == Some(removed.as_str()),
        "removed line must retain its text and color"
    );
    assert!(
        lines.next() == Some(added.as_str()),
        "added line must retain its text and color"
    );
}

#[test]
fn minified_javascript_lines_fall_back_within_milliseconds() {
    if !setup_color("minified_javascript_lines_fall_back_within_milliseconds") {
        return;
    }
    const LINE_BYTES: usize = 100 * 1024;
    let old = "let a=0;".repeat(LINE_BYTES / 8);
    let new = "var b=1;".repeat(LINE_BYTES / 8);
    assert_eq!(old.len(), LINE_BYTES);
    assert_eq!(new.len(), LINE_BYTES);
    let input = format!("-1 {old}\n+1 {new}");

    let started = Instant::now();
    let legacy = render_diff(&input, None);
    let legacy_elapsed = started.elapsed();
    let started = Instant::now();
    let configurable = render_page_with_word_highlight(&input);
    let configurable_elapsed = started.elapsed();

    for (entry, output, elapsed) in [
        ("render_diff", legacy, legacy_elapsed),
        (
            "render_diff_with_options",
            configurable,
            configurable_elapsed,
        ),
    ] {
        eprintln!("{entry}, two 100 KiB lines: {elapsed:?}");
        assert!(
            elapsed < Duration::from_millis(500),
            "{entry} took {elapsed:?}"
        );
        assert_whole_line_colors(&output, &old, &new);
        assert_eq!(output.lines().count(), 2);
    }
}

#[test]
fn excessive_tokens_and_edit_distance_keep_whole_line_colors() {
    if !setup_color("excessive_tokens_and_edit_distance_keep_whole_line_colors") {
        return;
    }
    let shared = "[x];".repeat(150);
    let too_many_tokens = (format!("{shared}old"), format!("{shared}new"));
    // Each punctuation character is a separate token in both renderers.
    let too_many_edits = ("(".repeat(129), ")".repeat(128));
    for (old, new) in [too_many_tokens, too_many_edits] {
        let input = format!("-1 {old}\n+1 {new}");
        assert_whole_line_colors(&render_diff(&input, None), &old, &new);
        assert_whole_line_colors(&render_page_with_word_highlight(&input), &old, &new);
    }
}

#[test]
fn aggregate_diff_limits_disable_word_highlight_on_small_changes() {
    if !setup_color("aggregate_diff_limits_disable_word_highlight_on_small_changes") {
        return;
    }
    let old = "same old word";
    let new = "same new word";
    let change = format!("-1 {old}\n+1 {new}");
    let too_many_lines = "\n 2 context".repeat(4_096);
    let too_many_bytes = format!("\n 2 {}", "a".repeat(2_048)).repeat(257);
    for context in [too_many_lines, too_many_bytes] {
        let input = format!("{change}{context}");
        assert_whole_line_colors(&render_diff(&input, None), old, new);
        assert_whole_line_colors(&render_page_with_word_highlight(&input), old, new);
    }
}
