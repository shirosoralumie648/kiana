use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use kiana_tui::components::markdown::{Markdown, MarkdownTheme};
use kiana_tui::sanitizer::{SanitizeOptions, sanitize};
use kiana_tui::terminal::ProcessTerminal;
use kiana_tui::terminal_colors::Terminal;
use kiana_tui::{Component, Text};

#[test]
fn generated_control_sequences_cannot_escape_the_allowlist() {
    let options = SanitizeOptions {
        allow_sgr: true,
        allow_hyperlinks: true,
        ..SanitizeOptions::default()
    };
    for open in ["\x1b[", "\x1b]", "\x1bP", "\x1b_", "\u{009b}", "\u{009d}"] {
        for payload in [
            "2J",
            "?25l",
            "52;c;hidden",
            "777;notify",
            "8;;javascript:command",
            "rgb\u{202e}",
            "123;foo\x1b[?1000h",
        ] {
            for end in ["\x07", "\x1b\\", "\u{009c}", "\x1b", ""] {
                let input = format!("text{open}{payload}{end}");
                let output = sanitize(&input, options);
                assert!(
                    !output.chars().any(char::is_control),
                    "{input:?} -> {output:?}"
                );
                assert!(!output.contains('\u{202e}'));
            }
        }
    }
}

#[test]
fn plain_and_markdown_components_remove_unsafe_sequences() {
    let input = "hello\x1b]52;c;clipboard\x07\x1b[?1049h\u{2066} world";
    let mut text = Text::with_padding(format!("\x1b[32m{input}\x1b[39m"), 0, 0).with_sanitizer(
        SanitizeOptions {
            allow_sgr: true,
            ..SanitizeOptions::default()
        },
    );
    let rendered = text.render(80).join("\n");
    assert!(rendered.contains("\x1b[32mhello world\x1b[39m"));
    assert!(!rendered.contains("clipboard"));
    assert!(!rendered.contains("\x1b[?1049h"));

    let no_style = || -> kiana_tui::components::text_component::StyleFn { Arc::new(str::to_owned) };
    let theme = MarkdownTheme {
        heading: no_style(),
        link: no_style(),
        link_url: no_style(),
        code: no_style(),
        code_block: no_style(),
        code_block_border: no_style(),
        quote: no_style(),
        quote_border: no_style(),
        hr: no_style(),
        list_bullet: no_style(),
        bold: no_style(),
        italic: no_style(),
        strikethrough: no_style(),
        underline: no_style(),
        highlight_code: None,
        code_block_indent: None,
    };
    kiana_tui::set_capabilities(kiana_tui::TerminalCapabilities {
        hyperlinks: true,
        ..kiana_tui::TerminalCapabilities::default()
    });
    let mut markdown = Markdown::new(
        format!("**{input}** [local](file:///tmp/example)"),
        0,
        0,
        theme,
    );
    let rendered = markdown.render(80).join("\n");
    assert!(rendered.contains("hello world"));
    assert!(!rendered.contains("clipboard"));
    assert!(!rendered.contains("\x1b"));
}

struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn terminal_title_and_notification_contain_only_their_own_control_sequences() {
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut terminal = ProcessTerminal::with_output(Box::new(Output(output.clone())));
    terminal.set_title("title\x1b]2;forged\x07\u{202e}");
    terminal.notify("kiana\u{200e}", "message\x1b]777;forged\x1b\\\r");
    let bytes = output.lock().unwrap();
    let data = std::str::from_utf8(&bytes).unwrap();
    let notification = data.strip_prefix("\x1b]0;title\x07").unwrap();
    assert!(!notification.contains("forged"));
    assert!(!notification.contains(['\u{200e}', '\u{202e}', '\r']));
    if !notification.is_empty() {
        assert!(notification.contains("kiana") && notification.contains("message"));
        assert!(
            ["]9;", "]99;", "]777;"]
                .iter()
                .any(|prefix| notification.contains(prefix))
        );
    }
}
