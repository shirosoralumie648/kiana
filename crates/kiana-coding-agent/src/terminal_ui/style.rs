//! ANSI painting for both Kiana entry points. Foreground and background
//! resets are independent so highlights compose inside a selected row.
use super::clean;
use kiana_tui::text::{truncate_to_width, visible_width, wrap_text_with_ansi};
use kiana_tui::theme::{self, TerminalColorMode as Depth};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Theme {
    #[default]
    Plain,
    Dark(Depth),
    Light(Depth),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ink {
    Text,
    Strong,
    Mint,
    Peach,
    Blue,
    Red,
    Hint,
    Rule,
    Inverse,
}
pub(crate) use Ink::*;
#[derive(Clone, Copy)]
pub(crate) enum Paper {
    Base,
    Panel,
    Sheet,
    Selected,
    Accent,
}
pub(crate) use Paper::*;

/// RGB value, 256-color index and ANSI foreground code.
type Swatch = (u32, u8, u8);

impl Theme {
    pub(crate) fn detect() -> Self {
        Self::from_setting(theme::current_theme_name().as_deref())
    }

    pub(crate) fn from_setting(setting: Option<&str>) -> Self {
        let depth = Depth::from_environment();
        if depth == Depth::NoColor {
            return Self::Plain;
        }
        let bg = std::env::var("COLORFGBG")
            .ok()
            .and_then(|v| v.rsplit(';').next()?.parse::<u8>().ok());
        let light = match setting {
            Some(name) if name != "system" => theme::is_light_theme(Some(name)).unwrap_or(false),
            _ => matches!(bg, Some(7 | 15 | 188..=195 | 224..=231 | 248..=255)),
        };
        if light {
            Self::Light(depth)
        } else {
            Self::Dark(depth)
        }
    }

    fn color(self, background: bool, dark: Swatch, light: Swatch) -> String {
        let (depth, (rgb, index, basic)) = match self {
            Self::Plain => return String::new(),
            Self::Dark(depth) => (depth, dark),
            Self::Light(depth) => (depth, light),
        };
        let op = if background { 48 } else { 38 };
        match depth {
            Depth::NoColor => String::new(),
            Depth::Ansi16 => format!("\x1b[{}m", basic + if background { 10 } else { 0 }),
            Depth::Palette256 => format!("\x1b[{op};5;{index}m"),
            Depth::Truecolor => format!(
                "\x1b[{op};2;{};{};{}m",
                rgb >> 16,
                (rgb >> 8) & 255,
                rgb & 255
            ),
        }
    }

    pub(crate) fn ink(self, tone: Ink, text: &str) -> String {
        if self == Self::Plain || text.is_empty() {
            return text.to_owned();
        }
        let (dark, light) = match tone {
            Text => ((0xd6e1ec, 253, 37), (0x293743, 236, 30)),
            Strong => ((0xf1f6fa, 255, 97), (0x13202b, 233, 30)),
            Mint => ((0x56d9cd, 80, 96), (0x006d66, 29, 36)),
            Peach => ((0xffb584, 216, 93), (0x954212, 130, 31)),
            Blue => ((0x94baff, 111, 94), (0x21589c, 25, 34)),
            Red => ((0xff929c, 210, 91), (0xb32537, 124, 31)),
            Hint => ((0x99adbf, 247, 37), (0x526478, 242, 30)),
            Rule => ((0x344553, 239, 90), (0xc4d1dd, 251, 90)),
            Inverse => ((0x0f161c, 233, 30), (0xffffff, 231, 97)),
        };
        let weight = if matches!(tone, Strong | Mint | Inverse) {
            "\x1b[1m"
        } else {
            ""
        };
        format!(
            "{weight}{}{text}\x1b[22;39m",
            self.color(false, dark, light)
        )
    }

    /// 行内改动标记：有色终端用反显，无色终端用下划线，不只靠颜色。
    pub(crate) fn changed(self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        if self == Self::Plain {
            format!("\x1b[4m{text}\x1b[24m")
        } else {
            format!("\x1b[7m{text}\x1b[27m")
        }
    }

    fn bg(self, paper: Paper) -> String {
        let (dark, light) = match paper {
            Base => ((0x10141a, 233, 30), (0xffffff, 231, 97)),
            Panel => ((0x151c23, 234, 30), (0xf4f7fa, 255, 97)),
            Sheet => ((0x1a242c, 235, 30), (0xecf1f5, 254, 97)),
            Selected => ((0x273944, 237, 30), (0xdbe9ef, 253, 97)),
            Accent => ((0x56d9cd, 80, 96), (0x006d66, 29, 36)),
        };
        self.color(true, dark, light)
    }
    pub(crate) fn paper(self, paper: Paper, label: &str) -> String {
        if self == Self::Plain {
            return label.to_owned();
        }
        let bg = self.bg(paper);
        format!(
            "{bg}{}\x1b[49m",
            label
                .replace("\x1b[49m", &bg)
                .replace("\x1b[0m", &format!("\x1b[0m{bg}"))
        )
    }
    pub(crate) fn columns(self, left: &str, n: usize, right: &str, m: usize) -> String {
        let divider = self.ink(Rule, "│");
        let body = self.paper(Panel, &format!("  {} ", fill(right, m)));
        format!("{} {divider}{body}", fill(left, n))
    }
    pub(crate) fn chip(self, text: &str) -> String {
        self.paper(Accent, &self.ink(Inverse, &format!(" {text} ")))
    }
    pub(crate) fn key(self, key: &str, hint: &str) -> String {
        format!("{} {}", self.ink(Mint, key), self.ink(Hint, hint))
    }
    pub(crate) fn mark(self) -> String {
        format!("{}{}", self.ink(Mint, "✦"), self.ink(Peach, "·"))
    }
    pub(crate) fn brand(self, product: &str) -> String {
        format!(
            "{} {} {}",
            self.mark(),
            self.ink(Strong, "Kiana"),
            self.ink(Mint, product)
        )
    }
    pub(crate) fn rule(self, width: usize) -> String {
        self.ink(Rule, &"─".repeat(width))
    }

    /// Clear every stale row. Reserve the last cell to avoid scroll-on-wrap.
    pub(crate) fn frame(
        self,
        lines: &[String],
        cols: usize,
        rows: usize,
        cursor: Option<(usize, usize)>,
    ) -> String {
        use std::fmt::Write;
        let mut out = String::from("\x1b[?2026h\x1b[?25l\x1b[H");
        let width = cols.saturating_sub(1);
        let bg = self.bg(Base);
        let reset = if self == Self::Plain { "" } else { "\x1b[0m" };
        for i in 0..rows {
            let raw = lines.get(i).map(String::as_str).unwrap_or_default();
            let row = truncate_to_width(raw, width, "…", false);
            let row = if self == Self::Plain {
                row.replace("\x1b[0m", "")
            } else {
                row.replace("\x1b[0m", &format!("\x1b[0m{bg}"))
                    .replace("\x1b[49m", &bg)
            };
            let _ = write!(out, "\x1b[{};1H{bg}\x1b[2K{row}{reset}", i + 1);
        }
        if let Some((x, y)) = cursor
            && y < rows
            && x < cols
        {
            let _ = write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, x + 1);
        }
        out.push_str("\x1b[?2026l");
        out
    }
}

/// One symbol and color per permission mode so monochrome terminals can
/// still tell the modes apart and every surface uses the same pairing.
pub(crate) fn permission_badge(mode: Option<kiana_policy::PermissionMode>) -> (&'static str, Ink) {
    use kiana_policy::PermissionMode::*;
    match mode {
        Some(Workspace) => ("+", Blue),
        Some(AcceptEdits) => ("~", Peach),
        Some(ReadOnly) => ("-", Hint),
        Some(Default) => ("?", Mint),
        Some(BypassPermissions) => ("!", Red),
        None => ("x", Red),
    }
}

pub(crate) fn clip(text: &str, width: usize) -> String {
    // The generic truncator adds SGR resets around an ellipsis even on
    // bare text. Raw labels must not reset the enclosing selection.
    truncate_to_width(&clean(text).replace('\n', " "), width, "…", false).replace("\x1b[0m", "")
}
pub(crate) fn fill(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    truncate_to_width(text, width, "…", true)
}
pub(crate) fn right_start(left: &str, right: &str, width: usize) -> Option<usize> {
    width
        .checked_sub(visible_width(right))
        .filter(|&x| x >= visible_width(left) + 2)
}
pub(crate) fn pair(left: &str, right: &str, width: usize) -> String {
    if let Some(x) = right_start(left, right, width) {
        format!("{}{right}", fill(left, x))
    } else {
        truncate_to_width(left, width, "…", false)
    }
}
pub(crate) fn center(s: &str, width: usize) -> String {
    let offset = width.saturating_sub(visible_width(s)) / 2;
    format!(
        "{}{}",
        " ".repeat(offset),
        truncate_to_width(s, width, "…", false)
    )
}
pub(crate) fn wrap(text: &str, w: usize) -> Vec<String> {
    clean(text)
        .split('\n')
        .flat_map(|s| {
            if s.is_empty() {
                vec![String::new()]
            } else {
                wrap_text_with_ansi(s, w.max(2))
            }
        })
        .collect()
}
pub(crate) fn viewport<T>(lines: &[T], start: usize, height: usize) -> &[T] {
    let first = start.min(lines.len().saturating_sub(height));
    &lines[first..(first + height).min(lines.len())]
}
pub(crate) fn tail<T>(lines: &[T], offset: usize, height: usize) -> &[T] {
    let start = lines.len().saturating_sub(height).saturating_sub(offset);
    viewport(lines, start, height)
}
pub(crate) fn window(index: usize, total: usize, capacity: usize) -> usize {
    index
        .saturating_sub(capacity / 2)
        .min(total.saturating_sub(capacity))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monochrome_clipping_never_emits_sgr_or_untrusted_sequences() {
        let label = clip("\x1b]0;\u{7}一个很长的标签", 6);
        assert!(!label.contains('\x1b'));
        let view = Theme::Plain.frame(&[fill("很长的文本", 5)], 4, 2, None);
        assert!(!view.contains("\x1b[0m"));
        assert!(visible_width(&label) <= 6);
    }
    #[test]
    fn permission_badges_are_distinct_and_keep_symbol_without_color() {
        use kiana_policy::PermissionMode::*;
        let modes = [Workspace, AcceptEdits, ReadOnly, Default, BypassPermissions];
        let mut symbols = std::collections::BTreeSet::new();
        let mut tones = std::collections::BTreeSet::new();
        for mode in modes {
            let (symbol, ink) = permission_badge(Some(mode));
            assert!(visible_width(symbol) == 1);
            assert!(symbols.insert(symbol));
            tones.insert(match ink {
                Blue => "blue",
                Peach => "peach",
                Hint => "hint",
                Mint => "mint",
                Red => "red",
                _ => "other",
            });
            let painted = Theme::Plain.ink(ink, symbol);
            assert_eq!(painted, symbol);
            assert!(!painted.contains('\x1b'));
        }
        assert_eq!(symbols.len(), 5);
        assert_eq!(tones.len(), 5);
        assert_eq!(permission_badge(None), ("x", Red));
    }

    #[test]
    fn cell_windows_are_clamped() {
        let items = [0, 1, 2, 3];
        assert_eq!(viewport(&items, usize::MAX, 3), [1, 2, 3]);
        assert_eq!(tail(&items, usize::MAX, 1), [0]);
        assert_eq!(window(0, 0, 0), 0);
        assert_eq!(visible_width(&fill("甲乙", 3)), 3);
    }

    #[test]
    fn frame_puts_the_hardware_cursor_on_the_requested_cell() {
        let frame = Theme::Plain.frame(&["问".to_string(), "答".to_string()], 80, 2, Some((4, 1)));
        assert!(frame.contains("\x1b[2;5H\x1b[?25h"));
        assert!(frame.ends_with("\x1b[?25h\x1b[?2026l"));
    }

    #[test]
    fn frame_hides_the_cursor_outside_the_screen() {
        for cursor in [None, Some((80, 0)), Some((0, 2)), Some((80, 2))] {
            let frame = Theme::Plain.frame(&["问".to_string(), "答".to_string()], 80, 2, cursor);
            assert!(!frame.contains("\x1b[?25h"), "{cursor:?}");
        }
    }

    #[test]
    fn frame_cursor_column_counts_chinese_display_cells() {
        let cursor = visible_width("测试");
        assert_eq!(cursor, 4);
        let frame = Theme::Plain.frame(&["测试".to_string()], 80, 1, Some((cursor, 0)));
        assert!(frame.contains("\x1b[1;5H\x1b[?25h"));
    }
}
