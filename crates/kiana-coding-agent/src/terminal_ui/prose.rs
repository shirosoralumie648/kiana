//! Compact streaming-friendly Markdown. Styling never accepts escape
//! sequences from messages, model output, project names or tools.
use super::{clean, style::*};
use kiana_tui::text::{visible_width, wrap_text_with_ansi};

fn inline(theme: Theme, mut s: &str) -> String {
    let mut out = String::new();
    while let Some(i) = s.find(['`', '*']) {
        out.push_str(&s[..i]);
        s = &s[i..];
        let (marker, color) = if s.starts_with('`') {
            ("`", Blue)
        } else if s.starts_with("**") {
            ("**", Strong)
        } else {
            out.push('*');
            s = &s[1..];
            continue;
        };
        let rest = &s[marker.len()..];
        if let Some(stop) = rest.find(marker) {
            out.push_str(&theme.ink(color, &rest[..stop]));
            s = &rest[stop + marker.len()..];
        } else {
            out.push_str(marker);
            s = rest
        }
    }
    out.push_str(s);
    out
}

// Keep only line-internal change markers on diff rows. Reject any overlay
// which hides, rewrites or inserts visible text or uses other ANSI codes.
pub(super) fn word_overlay(mut plain: &str, mut styled: &str) -> Option<String> {
    let mut result = String::with_capacity(plain.len());
    while let Some(at) = styled.find('\x1b') {
        let (visible, rest) = styled.split_at(at);
        plain = plain.strip_prefix(visible)?;
        result.push_str(visible);
        let len = kiana_tui::text::ansi_code_length(rest, 0);
        if len == 0 {
            return None;
        }
        let (code, tail) = rest.split_at(len);
        if matches!(code, "\x1b[7m" | "\x1b[27m" | "\x1b[4m" | "\x1b[24m") {
            result.push_str(code);
        }
        styled = tail;
    }
    if styled != plain {
        return None;
    }
    result.push_str(plain);
    Some(result)
}

fn is_diff(text: &str) -> bool {
    let has_hunk = text.lines().any(|line| line.starts_with("@@ -"));
    let has_row = text
        .lines()
        .any(|line| line.starts_with('+') || line.starts_with('-') || line.starts_with(' '));
    has_hunk && has_row
}

pub(crate) fn code(theme: Theme, text: &str, width: usize) -> Vec<String> {
    let text = clean(text);
    // Preserve all visible characters in a permission preview. Unified diffs
    // render through the shared preview renderer; every other text keeps the
    // original gutter layout.
    if is_diff(&text) && text.len() <= 512 * 1024 {
        return super::diff_preview::render_text(theme, &text, width);
    }
    text.split('\n')
        .flat_map(|line| {
            let tone = match line.chars().next() {
                Some('+') => Mint,
                Some('-') => Red,
                Some('@') => Blue,
                _ => Text,
            };
            let pieces = if line.is_empty() {
                vec![String::new()]
            } else {
                wrap_text_with_ansi(line, width.saturating_sub(3).max(2))
            };
            pieces.into_iter().map(move |s| {
                let label = format!(" {} {}", theme.ink(Rule, "│"), theme.ink(tone, &s));
                theme.paper(Sheet, &fill(&label, width))
            })
        })
        .collect()
}

pub(crate) fn render(theme: Theme, text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut fence = None;
    let cleaned = clean(text);
    let input: Vec<_> = cleaned.split('\n').collect();
    let mut index = 0;
    while index < input.len() {
        let line = input[index];
        index += 1;
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None
            } else {
                rows.extend(code(theme, line, width))
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
            fence = Some(marker);
            let lang = trimmed[marker.len()..].trim();
            if !lang.is_empty() {
                rows.push(
                    theme.paper(Sheet, &fill(&theme.ink(Blue, &format!("   {lang}")), width)),
                );
            }
            continue;
        }
        // Parse candidate tables using the shared Markdown lexer, then render
        // them through the same width-aware component used by other clients.
        if line.contains('|') && index < input.len() && input[index].contains('-') {
            use kiana_tui::markdown::{Lexer, Token};
            let remaining = input[index - 1..].join("\n");
            if let Some(Token::Table(table)) = Lexer::new().lex(&remaining).first() {
                use kiana_tui::components::markdown::{Markdown, MarkdownTheme, StyleFn};
                use kiana_tui::tui::Component;
                use std::sync::Arc;
                let plain: StyleFn = Arc::new(str::to_owned);
                let bold: StyleFn = Arc::new(move |text| theme.ink(Strong, text));
                let styles = MarkdownTheme {
                    heading: bold.clone(),
                    link: plain.clone(),
                    link_url: plain.clone(),
                    code: plain.clone(),
                    code_block: plain.clone(),
                    code_block_border: plain.clone(),
                    quote: plain.clone(),
                    quote_border: plain.clone(),
                    hr: plain.clone(),
                    list_bullet: plain.clone(),
                    bold,
                    italic: plain.clone(),
                    strikethrough: plain.clone(),
                    underline: plain,
                    highlight_code: None,
                    code_block_indent: None,
                };
                let mut markdown = Markdown::new(&table.raw, 0, 0, styles);
                rows.extend(markdown.render(width));
                index += table.raw.lines().count().saturating_sub(1);
                continue;
            }
        }
        let heading = trimmed.trim_start_matches('#');
        let (first, body) = if trimmed.is_empty() {
            rows.push(String::new());
            continue;
        } else if heading.len() < trimmed.len() && heading.starts_with(' ') {
            (
                String::new(),
                theme.ink(Strong, heading.trim().trim_matches('*')),
            )
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            (
                format!(
                    "{}{} ",
                    " ".repeat((line.len() - trimmed.len()).min(8)),
                    theme.ink(Mint, "•")
                ),
                inline(theme, rest),
            )
        } else if let Some(rest) = trimmed.strip_prefix("> ") {
            (theme.ink(Rule, "▏ "), theme.ink(Hint, rest))
        } else {
            (String::new(), inline(theme, line))
        };
        let indent = visible_width(&first);
        for (i, part) in wrap_text_with_ansi(&body, width.saturating_sub(indent).max(2))
            .into_iter()
            .enumerate()
        {
            rows.push(format!(
                "{}{part}",
                if i == 0 {
                    first.clone()
                } else {
                    " ".repeat(indent)
                }
            ));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tables_render_at_wide_and_narrow_widths_and_code_is_literal() {
        use kiana_tui::accessibility::set_ascii_only_override;
        use kiana_tui::text::strip_terminal_sequences;

        let source = "| 文件 | 改动 | 说明 |\n| --- | --- | --- |\n| main.rs | 修改 | 中文内容 |";
        for ascii in [false, true] {
            set_ascii_only_override(Some(ascii));
            let theme = Theme::Dark(kiana_tui::theme::TerminalColorMode::Palette256);
            let wide = render(theme, &format!("{source}\n\n后续文字"), 80);
            let plain: Vec<_> = wide
                .iter()
                .map(|row| strip_terminal_sequences(row))
                .collect();
            let header = plain
                .iter()
                .position(|row| row.contains("文件") && row.contains("改动"))
                .unwrap();
            let body = plain
                .iter()
                .position(|row| row.contains("main.rs") && row.contains("修改"))
                .unwrap();
            assert!(wide.len() >= 5);
            assert!(wide[header].contains("\x1b[1m"));
            assert!(!plain.iter().any(|row| row.trim() == "| --- | --- | --- |"));
            assert!(plain.iter().any(|row| row.contains("后续文字")));
            let bar = if ascii { '|' } else { '│' };
            let positions = |line: &str| {
                line.char_indices()
                    .filter_map(|(i, c)| (c == bar).then(|| visible_width(&line[..i])))
                    .collect::<Vec<_>>()
            };
            assert_eq!(positions(&plain[header]).len(), 4);
            assert_eq!(positions(&plain[header]), positions(&plain[body]));
            assert!(wide.iter().all(|row| visible_width(row) <= 80));

            let narrow = render(Theme::Plain, source, 40);
            assert!(narrow.iter().any(|row| row.contains("文件: main.rs")));
            assert!(narrow.iter().any(|row| row.contains("说明: 中文内容")));
            assert!(narrow.iter().all(|row| visible_width(row) <= 40));
            let fenced = render(Theme::Plain, &format!("```\n{source}\n```"), 80);
            assert!(fenced.join("\n").contains("| --- | --- | --- |"));
        }
        set_ascii_only_override(None);
    }

    #[test]
    fn diff_style_preserves_every_character_and_only_adds_reverse_video() {
        let word = "\x1b[7m密码\x1b[27m";
        let styled = format!("\x1b[31m-请输入{word}继续\x1b[39m");
        assert_eq!(
            word_overlay("-请输入密码继续", &styled).unwrap(),
            format!("-请输入{word}继续")
        );
        assert!(word_overlay("-请输入密码继续\n+别隐藏本行", &styled).is_none());
        assert!(word_overlay("-请输入密码继续", &format!("{styled}...")).is_none());
        assert!(word_overlay("文件", "文\x1b").is_none());
    }

    #[test]
    fn diff_style_accepts_underline_marks_for_no_color_terminals() {
        let word = "\x1b[4m密码\x1b[24m";
        let styled = format!("\x1b[31m-请输入{word}继续\x1b[39m");
        assert_eq!(
            word_overlay("-请输入密码继续", &styled).unwrap(),
            format!("-请输入{word}继续")
        );
    }

    #[test]
    fn diff_code_shows_line_numbers_hides_headers_and_explains_newline_change() {
        use kiana_tui::text::strip_terminal_sequences;

        let diff = "--- notes.md\n+++ notes.md\n@@ -1,3 +1,3 @@\n one\n-two\n-three\n+TWO\n+three\n\\ No newline at end of file\n";
        let rows = code(Theme::Plain, diff, 60);
        let plain = strip_terminal_sequences(&rows.join("\n"));
        assert!(plain.contains("1 1   one"), "{plain}");
        assert!(plain.contains("2   - two"), "{plain}");
        assert!(plain.contains(" 2 + TWO"), "{plain}");
        assert!(plain.contains("3   - three"), "{plain}");
        assert!(plain.contains(" 3 + three"), "{plain}");
        assert!(plain.contains("文件末尾换行有变化"), "{plain}");
        assert!(!plain.contains("@@"), "{plain}");
        assert!(!plain.contains("--- notes.md"), "{plain}");
        assert!(!plain.contains("+++ notes.md"), "{plain}");
        assert!(!plain.contains("\\ No newline at end of file"), "{plain}");

        let added =
            "--- added.txt\n+++ added.txt\n@@ -0,0 +1,2 @@\n+\\ No newline at end of file\n+next\n";
        let rows = code(Theme::Plain, added, 60);
        let plain = strip_terminal_sequences(&rows.join("\n"));
        assert!(plain.contains("+ \\ No newline at end of file"), "{plain}");
        assert!(plain.contains("+ next"), "{plain}");
    }

    #[test]
    fn non_diff_code_keeps_the_original_gutter_layout() {
        let rows = code(Theme::Plain, "plain\ntext", 40);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("plain"));
        assert!(rows[1].contains("text"));
        assert!(!rows.join("").contains('\x1b'));
    }

    #[test]
    fn block_markup_is_separate_from_untrusted_text() {
        let rows = render(
            Theme::Plain,
            "## 步骤\n- **查看** `src`\n```diff\n+好\x1b[2J\n```",
            22,
        );
        assert_eq!(&rows[..2], ["步骤", "• 查看 src"]);
        assert!(rows[3].contains("+好"));
        assert!(!rows.join("").contains('\x1b'));
        let rows = render(
            Theme::Dark(kiana_tui::theme::TerminalColorMode::Palette256),
            "- 已完成一个很长的 **标题**\n```\n+line\n```",
            12,
        );
        assert!(rows.iter().all(|s| visible_width(s) <= 12));
    }
}
