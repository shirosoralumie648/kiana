use kiana_tui::sanitizer::{SanitizeOptions, TRUNCATION_MARKER, sanitize, sanitize_single_line};

#[test]
fn strips_terminal_controls_and_bidi() {
    let controls = concat!(
        "\x1b[2J",
        "\x1b[?1049h",
        "\x1b[>4;2m",
        "\x1b]0;title\x07",
        "\x1b]2;title\x1b\\",
        "\x1b]52;c;clipboard\x07",
        "\x1b]777;notify;body\x07",
        "\x1bP1;2|payload\x1b\\",
        "\x1b_image\x1b\\",
        "\x1b(B",
        "\u{009b}2J",
        "\u{009d}52;c;clip\u{009c}",
        "\u{0090}payload\u{009c}",
        "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}",
        "\u{200e}\u{200f}\u{061c}\0\x07\x08\x0b\r\x7f"
    );
    let input = format!("before{controls}\n\tafter");
    assert_eq!(
        sanitize(&input, SanitizeOptions::default()),
        "before\n\tafter"
    );
    assert_eq!(sanitize_single_line(&input), "beforeafter");
    assert_eq!(
        sanitize_single_line("visible\x1b]52;c;unfinished"),
        "visible"
    );
}

#[test]
fn only_allows_valid_sgr_and_balances_styles() {
    let options = SanitizeOptions {
        allow_sgr: true,
        ..SanitizeOptions::default()
    };
    let styled = "\x1b[1;38;2;1;20;255mcolor\x1b[22;39m";
    assert_eq!(sanitize(styled, options), styled);
    assert_eq!(sanitize(styled, SanitizeOptions::default()), "color");
    assert_eq!(sanitize("\x1b[31mred", options), "\x1b[31mred\x1b[0m");
    assert_eq!(
        sanitize("\x1b[>4;2mA\x1b[38;5;999mB\x1b[12mC\x1b[31?mD", options),
        "ABCD"
    );
}

#[test]
fn only_allows_valid_hyperlinks() {
    let options = SanitizeOptions {
        allow_hyperlinks: true,
        ..SanitizeOptions::default()
    };
    for url in ["http://example.com", "https://example.com/a"] {
        let text = format!("\x1b]8;id=doc-1;{url}\x1b\\label\x1b]8;;\x1b\\");
        assert_eq!(sanitize(&text, options), text);
        assert_eq!(sanitize(&text, SanitizeOptions::default()), "label");
    }
    for url in [
        "kiana:work/123",
        "javascript:alert(1)",
        "file:///tmp/local",
        "mailto:person@example.com",
        "https://exa\nmp.le",
        "https://a\x7f",
        "https://example.com/\u{202e}x",
        "https://",
    ] {
        assert_eq!(
            sanitize(&format!("\x1b]8;;{url}\x1b\\label"), options),
            "label"
        );
    }
    assert_eq!(
        sanitize("\x1b]8;;https://example.com\u{009c}label", options),
        "label"
    );
    assert_eq!(
        sanitize("\x1b]8;;https://example.com\x07x", options),
        "\x1b]8;;https://example.com\x07x\x1b]8;;\x1b\\"
    );
}

#[test]
fn truncates_each_line_on_a_utf8_boundary_and_closes_style() {
    let options = SanitizeOptions {
        max_line_bytes: 5,
        ..SanitizeOptions::default()
    };
    assert_eq!(
        sanitize("💚é\nABCD💚\n12345", options),
        format!("💚{TRUNCATION_MARKER}\nABCD{TRUNCATION_MARKER}\n12345")
    );
    assert_eq!(
        sanitize(
            "\x1b[31m💚",
            SanitizeOptions {
                allow_sgr: true,
                max_line_bytes: 5,
                ..options
            },
        ),
        format!("\x1b[31m\x1b[0m{TRUNCATION_MARKER}")
    );
}
