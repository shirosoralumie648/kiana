use std::process::Command;
use std::sync::Once;

use kiana_tui::TerminalColorMode;
use kiana_tui::text::strip_terminal_sequences;
use kiana_tui::theme::{ThemeColor, list_available_themes, set_theme_instance};
use kiana_tui::ui_kit::{
    ConfigurableDiffOptions, render_diff, render_diff_page, render_diff_with_options,
};

fn setup() {
    static THEME: Once = Once::new();
    THEME.call_once(|| {
        let dark = &list_available_themes(&[]).themes[0];
        set_theme_instance(dark.resolve(Some(TerminalColorMode::Truecolor)).unwrap());
    });
}

// Keep the ANSI golden cases deterministic under a caller's NO_COLOR setting.
fn rerun_in_color(test: &str) -> bool {
    if !std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return false;
    }
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!(test), "--nocapture"])
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    true
}

fn assert_snapshot(output: &str, snapshot: &str) {
    let (_, expected) = snapshot.split_once("\n---\n").unwrap();
    let actual = output.replace('\x1b', "<ESC>");
    assert_eq!(format!("{actual}\n"), expected);
}

#[test]
fn default_matches_legacy() {
    if rerun_in_color("default_matches_legacy") {
        return;
    }
    setup();
    let options = ConfigurableDiffOptions::default();
    assert!(!options.syntax_highlight);
    assert!(!options.word_level);
    assert_eq!(options.context_lines, 3);
    assert!(options.show_line_numbers);
    assert_eq!(options.max_bytes, None);
    assert!(!options.no_color);
    for input in [
        "-1 foo bar\n+1 foo baz",
        "-1 line a\r\n+1 line b\r\n",
        "+2 internal\rcarriage return",
        "  12 ctx\n   ...\n+13 new\n",
        "\\ No newline at end of file",
        "",
    ] {
        assert_eq!(
            render_diff_with_options(input, &options),
            render_diff(input, None),
            "{input:?}"
        );
    }
    let output = render_diff_with_options("-1 foo bar\n+1 foo baz", &options);
    assert_snapshot(
        &output,
        include_str!("snapshots/suite_theme__diff_golden__default_matches_legacy.snap"),
    );
}

#[test]
fn syntax_highlight() {
    if rerun_in_color("syntax_highlight") {
        return;
    }
    setup();
    let options = ConfigurableDiffOptions {
        syntax_highlight: true,
        file_path: Some("example.rs".to_owned()),
        ..Default::default()
    };
    let output = render_diff_with_options("+1 let value = \"hello\"; // note", &options);
    let theme = kiana_tui::theme::current_theme().unwrap();
    for (token, text) in [
        (ThemeColor::SyntaxKeyword, "let"),
        (ThemeColor::SyntaxOperator, "="),
        (ThemeColor::SyntaxString, "\"hello\""),
        (ThemeColor::SyntaxComment, "// note"),
    ] {
        assert!(
            output.contains(&format!("{}{text}", theme.get_fg_ansi(token))),
            "{output:?}"
        );
    }
    assert!(!output.contains("\x1b[39m\x1b[39m"), "{output:?}");
    assert_snapshot(
        &output,
        include_str!("snapshots/suite_theme__diff_golden__syntax_highlight.snap"),
    );
}

#[test]
fn word_level() {
    if rerun_in_color("word_level") {
        return;
    }
    setup();
    let options = ConfigurableDiffOptions {
        word_level: true,
        show_line_numbers: false,
        ..Default::default()
    };
    let input = "-1 alpha old tail\n-2 beta before tail\n+1 alpha new tail\n+2 beta after tail";
    let output = render_diff_with_options(input, &options);
    for word in ["old", "new", "before", "after"] {
        assert!(output.contains(&format!("\x1b[7m{word}\x1b[27m")));
    }
    assert!(!output.contains("\x1b[7malpha"));
    assert_eq!(
        strip_terminal_sequences(&output),
        "-alpha old tail\n-beta before tail\n+alpha new tail\n+beta after tail"
    );
    assert_snapshot(
        &output,
        include_str!("snapshots/suite_theme__diff_golden__word_level.snap"),
    );
}

#[test]
fn syntax_and_word_highlighting_can_be_combined() {
    if rerun_in_color("syntax_and_word_highlighting_can_be_combined") {
        return;
    }
    setup();
    let options = ConfigurableDiffOptions {
        syntax_highlight: true,
        word_level: true,
        file_path: Some("example.rs".to_owned()),
        ..Default::default()
    };
    let input = "-1 let n = \"old\";\n+1 let n = \"new\";";
    let output = render_diff_with_options(input, &options);
    assert!(output.contains("\x1b[7mold\x1b[27m"), "{output:?}");
    assert!(output.contains("\x1b[7mnew\x1b[27m"));
    assert_eq!(strip_terminal_sequences(&output), input);
}

#[test]
fn context_lines() {
    setup();
    let input = "@@ -1,9 +1,9 @@\n a\n b\n c\n d\n-previous\n+current\n e\n f\n g\n h";
    let output = render_diff_with_options(
        input,
        &ConfigurableDiffOptions {
            context_lines: 2,
            no_color: true,
            ..Default::default()
        },
    );
    assert_eq!(output.lines().filter(|line| *line == "...").count(), 2);
    assert_snapshot(
        &output,
        include_str!("snapshots/suite_theme__diff_golden__context_lines.snap"),
    );
}

#[test]
fn binary_malformed_unterminated_and_unknown_language() {
    setup();
    let defaults = ConfigurableDiffOptions::default();
    assert_eq!(render_diff_with_options("a\0b", &defaults), "Binary file");
    assert_eq!(
        render_diff_with_options(
            "diff --git a/a.bin b/a.bin\nindex 1..2\nGIT binary patch\nliteral 2\nencoded\n",
            &defaults
        ),
        "Binary file"
    );
    assert_eq!(
        render_diff_with_options("Binary files a/a.bin and b/a.bin differ\n", &defaults),
        "Binary file"
    );
    assert_eq!(
        render_diff_with_options("@@ malformed @@\n+1 plain\n-1 plain", &defaults),
        "@@ malformed @@\n+1 plain\n-1 plain"
    );
    let output = render_diff_with_options(
        "@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file",
        &ConfigurableDiffOptions {
            syntax_highlight: true,
            file_path: Some("source.unknown".to_owned()),
            no_color: true,
            ..defaults
        },
    );
    assert_eq!(
        output,
        "@@ -1 +1 @@\n-1 old\n+1 new\n\\ No newline at end of file"
    );
}

#[test]
fn page_budget_preserves_symbols_and_counts() {
    let options = ConfigurableDiffOptions {
        no_color: true,
        max_bytes: Some(7),
        ..Default::default()
    };
    let input = "-1 old\n+1 new\n 2 💚💚💚\n 3 end";
    let first = render_diff_page(input, &options, 0);
    assert_eq!(first.total_lines, 4);
    assert_eq!(first.next_line, Some(1));
    assert_eq!(first.text, "-1 old\nLines 1–1 of 4");
    let second = render_diff_page(input, &options, first.next_line.unwrap());
    assert_eq!(second.next_line, Some(2));
    assert_eq!(second.text, "+1 new\nLines 2–2 of 4");
    let third = render_diff_page(input, &options, second.next_line.unwrap());
    assert_eq!(third.next_line, Some(3));
    assert_eq!(third.text, " 2 💚… [truncated]\nLines 3–3 of 4");
    let fourth = render_diff_page(input, &options, third.next_line.unwrap());
    assert_eq!(fourth.next_line, None);
    assert_eq!(fourth.text, " 3 end\nLines 4–4 of 4");
    assert!(
        [first, second, third, fourth]
            .iter()
            .all(|page| !page.text.contains('\x1b'))
    );
}
