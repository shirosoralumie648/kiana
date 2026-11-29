use std::io::IsTerminal;

use kiana_tui::{
    sanitizer::{SanitizeOptions, sanitize, sanitize_single_line},
    terminal::format_terminal_notification,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::i18n::{Locale, MessageKey as Key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TerminalLevel {
    L0,
    L1,
    L2,
    L3,
    L4,
    L5,
    L6,
}

impl TerminalLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::L4 => "L4",
            Self::L5 => "L5",
            Self::L6 => "L6",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorDepth {
    None,
    Ansi8,
    Ansi256,
    TrueColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    Text,
    Minimal,
    SingleColumn,
    TwoColumn,
    ThreeColumn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
}

impl TerminalSize {
    pub const fn new(columns: u16, rows: u16) -> Self {
        Self { columns, rows }
    }
}

/// The caller supplies capabilities confirmed by terminal negotiation.
#[derive(Debug, Clone, Copy, Default)]
pub struct TerminalProbe<'a> {
    pub term: &'a str,
    pub colorterm: &'a str,
    pub tty: bool,
    pub alternate_screen: bool,
    pub tmux: bool,
    pub tmux_passthrough: bool,
    pub ssh: bool,
    pub osc9: bool,
    pub no_color: bool,
    pub linear_mode: bool,
}

pub struct TerminalCapabilityMatrix {
    probe: EffectiveProbe,
    size: TerminalSize,
    level: TerminalLevel,
    prompted: bool,
}

struct EffectiveProbe {
    colors: ColorDepth,
    alternate_screen: bool,
    tmux: bool,
    tmux_passthrough: bool,
    ssh: bool,
    osc9: bool,
    linear_mode: bool,
}

impl TerminalCapabilityMatrix {
    pub fn detect(probe: TerminalProbe<'_>, size: TerminalSize) -> Self {
        let term = probe.term.to_ascii_lowercase();
        let recognized = probe.tty
            && [
                "ansi",
                "linux",
                "vt100",
                "vt220",
                "xterm",
                "screen",
                "tmux",
                "rxvt",
                "alacritty",
                "wezterm",
                "kitty",
                "foot",
                "st-",
            ]
            .iter()
            .any(|prefix| {
                term == *prefix
                    || term
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| suffix.starts_with('-') || prefix.ends_with('-'))
            });
        let colors = if !recognized || probe.no_color || probe.linear_mode {
            ColorDepth::None
        } else if ["truecolor", "24bit"]
            .iter()
            .any(|value| probe.colorterm.eq_ignore_ascii_case(value))
            || term.ends_with("-direct")
        {
            ColorDepth::TrueColor
        } else if term.ends_with("256color") {
            ColorDepth::Ansi256
        } else {
            ColorDepth::Ansi8
        };
        let tmux = probe.tmux || term.starts_with("tmux");
        let effective = EffectiveProbe {
            colors,
            alternate_screen: recognized && probe.alternate_screen && !probe.linear_mode,
            tmux,
            tmux_passthrough: tmux && probe.tmux_passthrough,
            ssh: probe.ssh,
            osc9: recognized && probe.osc9 && !probe.linear_mode,
            linear_mode: !recognized || probe.linear_mode,
        };
        let level = match (
            effective.alternate_screen,
            effective.tmux,
            effective.tmux_passthrough,
            colors,
        ) {
            (true, true, true, _) => TerminalLevel::L5,
            (true, false, _, ColorDepth::TrueColor) if !probe.ssh => TerminalLevel::L6,
            (true, _, _, _) => TerminalLevel::L4,
            (_, _, _, ColorDepth::TrueColor) => TerminalLevel::L3,
            (_, _, _, ColorDepth::Ansi256) => TerminalLevel::L2,
            (_, _, _, ColorDepth::Ansi8) => TerminalLevel::L1,
            _ => TerminalLevel::L0,
        };
        Self {
            probe: effective,
            size,
            level,
            prompted: false,
        }
    }

    pub fn from_environment(
        size: TerminalSize,
        alternate_screen: bool,
        tmux_passthrough: bool,
        osc9: bool,
        linear_mode: bool,
    ) -> Self {
        let term = std::env::var("TERM").unwrap_or_default();
        let colorterm = std::env::var("COLORTERM").unwrap_or_default();
        Self::detect(
            TerminalProbe {
                term: &term,
                colorterm: &colorterm,
                tty: std::io::stdout().is_terminal(),
                alternate_screen,
                tmux: std::env::var_os("TMUX").is_some_and(|value| !value.is_empty()),
                tmux_passthrough,
                ssh: std::env::var_os("SSH_CONNECTION").is_some_and(|value| !value.is_empty()),
                osc9,
                no_color: std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
                linear_mode,
            },
            size,
        )
    }

    pub fn level(&self) -> TerminalLevel {
        self.level
    }

    pub fn colors(&self) -> ColorDepth {
        if self.layout() == LayoutMode::Text {
            ColorDepth::None
        } else {
            self.probe.colors
        }
    }

    pub fn is_remote(&self) -> bool {
        self.probe.ssh
    }

    pub fn resize(&mut self, size: TerminalSize) {
        self.size = size;
    }

    pub fn layout(&self) -> LayoutMode {
        match (self.size.columns, self.size.rows) {
            _ if self.probe.linear_mode => LayoutMode::Text,
            (0..=39, _) | (_, 0..=14) => LayoutMode::Text,
            (40..=59, _) | (_, 15..=19) => LayoutMode::Minimal,
            (60..=79, _) | (_, 20..=23) => LayoutMode::SingleColumn,
            (120.., 40..) => LayoutMode::ThreeColumn,
            _ => LayoutMode::TwoColumn,
        }
    }

    pub fn alternate_screen(&self) -> bool {
        self.probe.alternate_screen
            && !matches!(self.layout(), LayoutMode::Text | LayoutMode::Minimal)
    }

    pub fn badge(&self, locale: Locale) -> String {
        locale.format(
            Key::TerminalLevel,
            &[
                self.level.as_str(),
                &self.size.columns.to_string(),
                &self.size.rows.to_string(),
            ],
        )
    }

    pub fn take_degradation_notice(&mut self, locale: Locale) -> Option<String> {
        if self.prompted
            || (self.level == TerminalLevel::L6 && self.layout() == LayoutMode::ThreeColumn)
        {
            return None;
        }
        self.prompted = true;
        Some(locale.text(Key::TerminalDegraded))
    }

    pub fn osc9(&self, title: &str, body: &str) -> Option<String> {
        if !self.probe.osc9 || (self.probe.tmux && !self.probe.tmux_passthrough) {
            return None;
        }
        let options = SanitizeOptions {
            preserve_tabs: false,
            preserve_newlines: false,
            max_line_bytes: 256,
            ..SanitizeOptions::default()
        };
        let sequence =
            format_terminal_notification(&sanitize(title, options), &sanitize(body, options));
        if self.probe.tmux {
            Some(format!(
                "\x1bPtmux;{}\x1b\\",
                sequence.replace('\x1b', "\x1b\x1b")
            ))
        } else {
            Some(sequence)
        }
    }

    /// Fit a view into the current terminal without mutating its dialog or selection.
    pub fn render_text(
        &self,
        locale: Locale,
        main: &[&str],
        sidebar: &[&str],
        details: &[&str],
        dialog: &[&str],
    ) -> String {
        let width = usize::from(self.size.columns);
        let height = usize::from(self.size.rows);
        if width == 0 || height == 0 {
            return String::new();
        }
        if width < 20 || height < 10 {
            return fit(&locale.text(Key::TerminalTooSmall), width, locale);
        }
        let plain = matches!(self.layout(), LayoutMode::Text | LayoutMode::Minimal);
        let mut lines = vec![
            self.badge(locale),
            locale.text(if plain || width < 80 {
                Key::ApprovalSlash
            } else {
                Key::ApprovalKey
            }),
            locale.text(Key::AcceptanceSlash),
        ];
        lines.extend(
            dialog
                .iter()
                .take(height)
                .map(|line| sanitize_single_line(line)),
        );
        let remaining = height.saturating_sub(lines.len());
        match self.layout() {
            LayoutMode::ThreeColumn => {
                let side = width / 4;
                lines.extend(columns(
                    &[
                        (sidebar, side),
                        (main, width - 2 * side - 6),
                        (details, side),
                    ],
                    remaining,
                    locale,
                ));
            }
            LayoutMode::TwoColumn => {
                let secondary = width / 3;
                lines.extend(columns(
                    &[(main, width - secondary - 3), (sidebar, secondary)],
                    remaining,
                    locale,
                ));
            }
            _ => lines.extend(
                main.iter()
                    .take(remaining.saturating_add(1))
                    .map(|line| sanitize_single_line(line)),
            ),
        }
        if lines.len() > height {
            lines.truncate(height - 1);
            lines.push(locale.text(Key::TerminalTruncated));
        }
        lines
            .into_iter()
            .map(|line| fit(&line, width, locale))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn columns(panels: &[(&[&str], usize)], remaining: usize, locale: Locale) -> Vec<String> {
    let max_lines = panels.iter().map(|(rows, _)| rows.len()).max().unwrap_or(0);
    (0..max_lines.min(remaining.saturating_add(1)))
        .map(|index| {
            panels
                .iter()
                .map(|(rows, width)| {
                    let row = rows.get(index).map_or(String::new(), |line| {
                        fit(&sanitize_single_line(line), *width, locale)
                    });
                    format!("{row}{}", " ".repeat(width.saturating_sub(row.width())))
                })
                .collect::<Vec<_>>()
                .join(" │ ")
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn fit(line: &str, width: usize, locale: Locale) -> String {
    if line.width() <= width {
        return line.into();
    }
    let marker = locale.text(Key::TerminalTruncated);
    let marker = if marker.width() > width {
        "…"
    } else {
        &marker
    };
    let mut used = 0;
    let mut output = String::new();
    for grapheme in line.graphemes(true) {
        used += grapheme.width();
        if used + marker.width() > width {
            break;
        }
        output.push_str(grapheme);
    }
    output.push_str(marker);
    output
}
