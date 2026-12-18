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

// Reuse the diff engine's word boundaries, retaining Kiana's own line
// colors. Reject any overlay which hides, rewrites or inserts visible text.
fn word_overlay(mut plain: &str, mut styled: &str) -> Option<String> {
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
        if matches!(code, "\x1b[7m" | "\x1b[27m") {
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

pub(crate) fn code(theme: Theme, text: &str, width: usize) -> Vec<String> {
    let text = clean(text);
    // Preserve all visible characters in a permission preview. The generic
    // renderer can fold binary sections, so only accept a lossless overlay.
    let text = if theme != Theme::Plain && text.contains("@@ -") && text.len() <= 512 * 1024 {
        use kiana_tui::ui_kit::diff::{ConfigurableDiffOptions, render_diff_with_options};
        let options = ConfigurableDiffOptions {
            word_level: true,
            context_lines: text.lines().count(),
            show_line_numbers: false,
            ..Default::default()
        };
        let overlay = render_diff_with_options(&text, &options);
        word_overlay(&text, &overlay).unwrap_or(text)
    } else {
        text
    };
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
    for line in clean(text).split('\n') {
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
