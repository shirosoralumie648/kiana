//! `theme-detection.test.ts` 的逐条移植。

use crate::theme_common;

use kiana_tui::theme::{
    TerminalColorMode, ThemeBg, ThemeColor, ThemeStyle, detect_color_fg_bg_theme_from,
    detect_terminal_theme_with_env, get_theme_by_name, highlight_code, parse_auto_theme_setting,
    resolve_theme_setting,
};
use kiana_tui::{RgbColor, TerminalColorScheme, TerminalColors, indexed_color, rgb_color};
use theme_common::{EnvGuard, color_environment, lock, reset_theme_state, set_truecolor};

fn rgb(r: u8, g: u8, b: u8) -> RgbColor {
    RgbColor { r, g, b }
}

#[test]
fn classifies_the_last_field_by_palette_index_like_vim() {
    assert_eq!(
        detect_color_fg_bg_theme_from(Some("15;0")),
        Some(TerminalColorScheme::Dark)
    );
    assert_eq!(
        detect_color_fg_bg_theme_from(Some("0;7;15")),
        Some(TerminalColorScheme::Light)
    );
    // Solarized Dark's background is bright black.
    assert_eq!(
        detect_color_fg_bg_theme_from(Some("12;8")),
        Some(TerminalColorScheme::Dark)
    );
    // rxvt writes "default" when the background is not a palette color.
    assert_eq!(detect_color_fg_bg_theme_from(Some("15;default")), None);
    assert_eq!(detect_color_fg_bg_theme_from(None), None);
}

#[test]
fn prefers_the_background_then_the_reported_scheme_then_colorfgbg_then_dark() {
    let env = Some("0;15");
    assert_eq!(
        detect_terminal_theme_with_env(
            &TerminalColors {
                background: Some(rgb(8, 8, 8)),
                ..TerminalColors::default()
            },
            Some(TerminalColorScheme::Light),
            env,
        ),
        TerminalColorScheme::Dark
    );
    assert_eq!(
        detect_terminal_theme_with_env(
            &TerminalColors::default(),
            Some(TerminalColorScheme::Dark),
            env,
        ),
        TerminalColorScheme::Dark
    );
    assert_eq!(
        detect_terminal_theme_with_env(&TerminalColors::default(), None, env),
        TerminalColorScheme::Light
    );
    assert_eq!(
        detect_terminal_theme_with_env(&TerminalColors::default(), None, None),
        TerminalColorScheme::Dark
    );
}

#[test]
fn follows_the_foreground_when_text_is_readable_that_way() {
    let background = rgb(118, 118, 118);
    assert_eq!(
        detect_terminal_theme_with_env(
            &TerminalColors {
                background: Some(background),
                ..TerminalColors::default()
            },
            None,
            None,
        ),
        TerminalColorScheme::Light
    );
    assert_eq!(
        detect_terminal_theme_with_env(
            &TerminalColors {
                background: Some(background),
                foreground: Some(rgb(255, 255, 255)),
                ..TerminalColors::default()
            },
            None,
            None,
        ),
        TerminalColorScheme::Dark
    );
    // White text cannot reach 4.5:1 on mid-gray.
    let mid_gray = rgb(128, 128, 128);
    assert_eq!(
        detect_terminal_theme_with_env(
            &TerminalColors {
                background: Some(mid_gray),
                foreground: Some(rgb(255, 255, 255)),
                ..TerminalColors::default()
            },
            None,
            None,
        ),
        TerminalColorScheme::Light
    );
}

#[test]
fn uses_terminal_capabilities() {
    let _guard = lock();
    let _environment = color_environment();
    reset_theme_state();

    set_truecolor(false);
    let ansi256_theme = get_theme_by_name("dark").expect("dark theme not found");
    assert_eq!(
        ansi256_theme.get_color_mode(),
        kiana_tui::TerminalColorMode::Palette256
    );
    let ansi = ansi256_theme.get_fg_ansi(ThemeColor::Accent);
    let pattern = regex::Regex::new(r"^\x1b\[38;5;\d+m$").expect("pattern");
    assert!(pattern.is_match(&ansi), "{ansi:?}");

    set_truecolor(true);
    let truecolor_theme = get_theme_by_name("dark").expect("dark theme not found");
    assert_eq!(
        truecolor_theme.get_color_mode(),
        kiana_tui::TerminalColorMode::Truecolor
    );
    let ansi = truecolor_theme.get_fg_ansi(ThemeColor::Accent);
    let pattern = regex::Regex::new(r"^\x1b\[38;2;\d+;\d+;\d+m$").expect("pattern");
    assert!(pattern.is_match(&ansi), "{ansi:?}");
}

#[test]
fn honors_no_color_dumb_term_and_basic_ansi_palette() {
    let _guard = lock();
    let _environment = color_environment();
    set_truecolor(true);
    for (term, no_color) in [("xterm-256color", "0"), ("dumb", "")] {
        let _term = EnvGuard::set("TERM", term);
        let _no_color = EnvGuard::set("NO_COLOR", no_color);
        let theme = get_theme_by_name("dark").expect("dark theme");
        assert_eq!(theme.terminal_color_mode(), TerminalColorMode::NoColor);
        assert_eq!(theme.fg(ThemeColor::Accent, "x"), "x");
        assert_eq!(theme.bg(ThemeBg::UserMessageBg, "x"), "x");
        assert_eq!(theme.bg(ThemeBg::SelectedBg, "x"), "\x1b[7mx\x1b[27m");
        assert_eq!(theme.get_fg_ansi_named("accent").unwrap(), "");
        let style = ThemeStyle::new()
            .fg(ThemeColor::Accent)
            .bg(indexed_color(1))
            .bold();
        assert_eq!(theme.style("x", &style).unwrap(), "\x1b[1mx\x1b[22m");
        assert_eq!((theme.get_thinking_border_color("high"))("x"), "x");
        assert_eq!((theme.get_bash_mode_border_color())("x"), "x");
        assert!(kiana_tui::theme::set_theme("islands-dark", false).success);
        assert_eq!(
            highlight_code("const X: i32 = 1;\nprintln!(\"hello\");", Some("rust")),
            ["const X: i32 = 1;", "println!(\"hello\");"]
        );
    }

    let _term = EnvGuard::set("TERM", "xterm");
    let _empty_no_color = EnvGuard::set("NO_COLOR", "");
    set_truecolor(false);
    let theme = get_theme_by_name("dark").expect("dark theme");
    assert_eq!(theme.terminal_color_mode(), TerminalColorMode::Ansi16);
    let indexed = ThemeStyle::new().fg(indexed_color(1)).bg(indexed_color(12));
    assert_eq!(
        theme.style("x", &indexed).unwrap(),
        "\x1b[31m\x1b[104mx\x1b[49m\x1b[39m"
    );
    let rgb = ThemeStyle::new()
        .fg(rgb_color(255.0, 0.0, 0.0))
        .bg(indexed_color(196));
    assert_eq!(
        theme.style("x", &rgb).unwrap(),
        "\x1b[91m\x1b[101mx\x1b[49m\x1b[39m"
    );
    assert!(kiana_tui::theme::set_theme("islands-dark", false).success);
    let code = highlight_code("const X: i32 = 1;", Some("rust"));
    let color = regex::Regex::new(r"\x1b\[(?:3[0-7]|9[0-7])m").unwrap();
    assert!(color.is_match(&code[0]), "{code:?}");
    assert!(!code[0].contains("\x1b[38;"), "{code:?}");
    set_truecolor(true);
    reset_theme_state();
}

#[test]
fn highlights_recognized_syntax_and_falls_back_at_each_input_limit() {
    let _guard = lock();
    let _environment = color_environment();
    reset_theme_state();
    let theme = kiana_tui::theme::current_theme().expect("current theme");
    let colorize = |line: &str| theme.fg(ThemeColor::MdCodeBlock, line);

    assert!(kiana_core::syntax_highlight::supports_language("rust"));
    let rust = highlight_code("const X: i32 = 1;", Some("rust"));
    assert_eq!(rust.len(), 1);
    assert!(rust[0].contains(&theme.fg(ThemeColor::SyntaxKeyword, "const")));
    assert!(kiana_core::syntax_highlight::supports_language("plaintext"));
    assert_eq!(
        highlight_code("hello\nworld", Some("plaintext")),
        [colorize("hello"), colorize("world")]
    );

    let long_line = format!("const X: i32 = 1;{}", " ".repeat(4 * 1024));
    let many_lines = "const X: i32 = 1;\n".repeat(10_000);
    let many_bytes = format!("const X: i32 = 1;{}\n", " ".repeat(4096 - 17)).repeat(128);
    assert!(many_bytes.len() > 512 * 1024);
    for code in [long_line, many_lines, many_bytes] {
        let expected: Vec<_> = code.split('\n').map(colorize).collect();
        assert_eq!(highlight_code(&code, Some("rust")), expected);
    }
}

#[test]
fn parses_and_resolves_automatic_theme_settings() {
    let _guard = lock();
    reset_theme_state();
    let _env = EnvGuard::unset("COLORFGBG");

    let auto = parse_auto_theme_setting(Some("light/dark")).expect("auto theme");
    assert_eq!(auto.light_theme, "light");
    assert_eq!(auto.dark_theme, "dark");

    assert_eq!(
        resolve_theme_setting(Some("dark"), TerminalColorScheme::Light),
        Some("dark".to_string())
    );
    assert_eq!(
        resolve_theme_setting(Some("light/dark"), TerminalColorScheme::Light),
        Some("light".to_string())
    );
    assert_eq!(
        resolve_theme_setting(Some("light/dark"), TerminalColorScheme::Dark),
        Some("dark".to_string())
    );
    assert_eq!(
        resolve_theme_setting(Some("light/dark/extra"), TerminalColorScheme::Dark),
        None
    );
}
