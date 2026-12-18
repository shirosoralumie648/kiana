use std::ffi::{OsStr, OsString};
use std::sync::LazyLock;

use crate::{
    Color, TerminalColorMode as TuiColorMode, background_ansi, color_to_oklch, foreground_ansi,
    indexed_color,
};

/// Color depth used by theme formatting and terminal render filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColorMode {
    /// Emit text attributes without foreground or background colors.
    NoColor,
    /// Use the terminal's 16 base and bright ANSI colors.
    Ansi16,
    /// Use the indexed 256-color palette.
    Palette256,
    /// Use 24-bit RGB colors.
    Truecolor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForceColorDirective {
    Disabled,
    Depth(TerminalColorMode),
    AutoAtLeastAnsi16,
}

/// Canonical parser for `FORCE_COLOR`:
/// - Unset or empty => `None` (fall through to `NO_COLOR` / `TERM` / auto-detection).
/// - `"0"` or `"false"` (ASCII case-insensitive) => `Disabled` (`NoColor`).
/// - `"1"` => `Ansi16`, `"2"` => `Palette256`, `"3"` => `Truecolor`.
/// - Any other non-empty value => `AutoAtLeastAnsi16` (force color on, detect depth >= `Ansi16`).
pub(crate) fn parse_force_color(value: Option<&OsStr>) -> Option<ForceColorDirective> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    if value == OsStr::new("0") || value.eq_ignore_ascii_case(OsStr::new("false")) {
        return Some(ForceColorDirective::Disabled);
    }
    if value == OsStr::new("1") {
        return Some(ForceColorDirective::Depth(TerminalColorMode::Ansi16));
    }
    if value == OsStr::new("2") {
        return Some(ForceColorDirective::Depth(TerminalColorMode::Palette256));
    }
    if value == OsStr::new("3") {
        return Some(ForceColorDirective::Depth(TerminalColorMode::Truecolor));
    }
    Some(ForceColorDirective::AutoAtLeastAnsi16)
}

/// Canonical color policy resolver shared by [`crate::accessibility::AccessibilityCapabilities`].
pub(crate) fn resolve_color_policy_from_env(
    mut read: impl FnMut(&str) -> Option<OsString>,
) -> crate::accessibility::ColorPolicy {
    if let Some(directive) = parse_force_color(read("FORCE_COLOR").as_deref()) {
        return match directive {
            ForceColorDirective::Disabled => crate::accessibility::ColorPolicy::Disabled,
            ForceColorDirective::Depth(_) | ForceColorDirective::AutoAtLeastAnsi16 => {
                crate::accessibility::ColorPolicy::Enabled
            }
        };
    }
    if read("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return crate::accessibility::ColorPolicy::Disabled;
    }
    if read("TERM").is_some_and(|term| term.to_string_lossy().eq_ignore_ascii_case("dumb")) {
        return crate::accessibility::ColorPolicy::Disabled;
    }
    crate::accessibility::ColorPolicy::Auto
}

/// Detect terminal color depth (always at least `Ansi16`), applying multiplexer (`TMUX`/`screen`)
/// and `Apple_Terminal` caps consistently.
pub(crate) fn detect_depth_from_env(
    mut read: impl FnMut(&str) -> Option<OsString>,
) -> TerminalColorMode {
    let term = read("TERM")
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    detect_depth_with_term(&term, &mut read)
}

fn detect_terminal_cap(
    term: &str,
    read: &mut impl FnMut(&str) -> Option<OsString>,
) -> Option<TerminalColorMode> {
    // A multiplexer can advertise fewer colors than the outer terminal.
    if read("TMUX").is_some_and(|value| !value.is_empty())
        || term.starts_with("tmux")
        || term.starts_with("screen")
    {
        return Some(if term.contains("256color") || term.ends_with("-direct") {
            TerminalColorMode::Palette256
        } else {
            TerminalColorMode::Ansi16
        });
    }
    // Terminal.app supports 256 colors, even when direct colors are advertised
    // by inherited environment variables.
    let term_program = read("TERM_PROGRAM").unwrap_or_default();
    if term_program.eq_ignore_ascii_case(OsStr::new("Apple_Terminal")) {
        return Some(TerminalColorMode::Palette256);
    }
    if term.ends_with("-16color") {
        return Some(TerminalColorMode::Ansi16);
    }
    None
}

fn detect_depth_with_term(
    term: &str,
    read: &mut impl FnMut(&str) -> Option<OsString>,
) -> TerminalColorMode {
    if let Some(capped) = detect_terminal_cap(term, read) {
        return capped;
    }

    let color_term = read("COLORTERM").unwrap_or_default();
    let direct = color_term.eq_ignore_ascii_case(OsStr::new("truecolor"))
        || color_term.eq_ignore_ascii_case(OsStr::new("24bit"))
        || term.ends_with("-direct");

    if term == "dumb"
        || (!direct
            && (term.starts_with("vt")
                || matches!(
                    term,
                    "ansi" | "console" | "cygwin" | "linux" | "pcansi" | "rxvt" | "xterm"
                )))
    {
        TerminalColorMode::Ansi16
    } else if !direct && (term.ends_with("-256color") || term.contains("256color")) {
        TerminalColorMode::Palette256
    } else {
        TerminalColorMode::Truecolor
    }
}

impl TerminalColorMode {
    /// Canonical terminal color depth detection from the current process environment.
    ///
    /// Precedence:
    /// 1. `FORCE_COLOR`: `"0"` / `"false"` (case-insensitive) => [`Self::NoColor`];
    ///    `"1"` => [`Self::Ansi16`], `"2"` => [`Self::Palette256`], `"3"` => [`Self::Truecolor`],
    ///    other non-empty value => detected depth (at least [`Self::Ansi16`]), overriding `NO_COLOR`.
    /// 2. `NO_COLOR`: any non-empty value (per no-color.org) => [`Self::NoColor`].
    /// 3. `TERM=dumb` (case-insensitive) => [`Self::NoColor`].
    /// 4. Terminal capability detection with `TMUX` / `screen` / `Apple_Terminal` caps.
    pub fn from_environment() -> Self {
        Self::from_env_reader(|name| std::env::var_os(name))
    }

    /// Returns `true` when this color mode permits emitting foreground/background colors.
    pub const fn allows_color(self) -> bool {
        !matches!(self, Self::NoColor)
    }

    pub(crate) fn from_env_reader(mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
        if let Some(directive) = parse_force_color(read("FORCE_COLOR").as_deref()) {
            return match directive {
                ForceColorDirective::Disabled => Self::NoColor,
                ForceColorDirective::Depth(mode) => mode,
                ForceColorDirective::AutoAtLeastAnsi16 => detect_depth_from_env(read),
            };
        }
        if read("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return Self::NoColor;
        }
        let term = read("TERM")
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if term == "dumb" {
            return Self::NoColor;
        }
        detect_depth_with_term(&term, &mut read)
    }

    pub(crate) fn detect(capabilities: TuiColorMode) -> Self {
        Self::detect_from_env(capabilities, |name| std::env::var_os(name))
    }

    fn detect_from_env(
        capabilities: TuiColorMode,
        mut read: impl FnMut(&str) -> Option<OsString>,
    ) -> Self {
        if let Some(directive) = parse_force_color(read("FORCE_COLOR").as_deref()) {
            return match directive {
                ForceColorDirective::Disabled => Self::NoColor,
                ForceColorDirective::Depth(mode) => mode,
                ForceColorDirective::AutoAtLeastAnsi16 => detect_depth_from_env(read),
            };
        }
        if read("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return Self::NoColor;
        }
        let term = read("TERM")
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if term == "dumb" {
            return Self::NoColor;
        }
        if let Some(capped) = detect_terminal_cap(&term, &mut read) {
            return match (capabilities, capped) {
                (TuiColorMode::Palette256, Self::Truecolor) => Self::Palette256,
                (_, mode) => mode,
            };
        }
        match capabilities {
            TuiColorMode::Truecolor => Self::Truecolor,
            TuiColorMode::Palette256 => {
                if !term.is_empty() && !term.contains("256color") && !term.ends_with("-direct") {
                    Self::Ansi16
                } else {
                    Self::Palette256
                }
            }
        }
    }

    pub(crate) fn ansi(self, color: Color, background: bool) -> String {
        match self {
            Self::NoColor => String::new(),
            Self::Ansi16 => {
                let index = nearest_ansi16(color);
                let foreground = if index < 8 {
                    30 + index
                } else {
                    90 + index - 8
                };
                let code = if background {
                    foreground + 10
                } else {
                    foreground
                };
                format!("\x1b[{code}m")
            }
            Self::Palette256 => tui_ansi(color, TuiColorMode::Palette256, background),
            Self::Truecolor => tui_ansi(color, TuiColorMode::Truecolor, background),
        }
    }

    pub(crate) fn default_ansi(self, background: bool) -> &'static str {
        match (self, background) {
            (Self::NoColor, _) => "",
            (_, true) => "\x1b[49m",
            (_, false) => "\x1b[39m",
        }
    }
}

fn tui_ansi(color: Color, mode: TuiColorMode, background: bool) -> String {
    if background {
        background_ansi(color, mode)
    } else {
        foreground_ansi(color, mode)
    }
}

fn oklab(color: Color) -> [f64; 3] {
    let oklch = color_to_oklch(color);
    let (sine, cosine) = oklch.h.to_radians().sin_cos();
    [oklch.l, oklch.c * cosine, oklch.c * sine]
}

fn nearest_ansi16(color: Color) -> u8 {
    if let Color::Indexed {
        index: index @ 0..=15,
    } = color
    {
        return index;
    }
    static PALETTE: LazyLock<[[f64; 3]; 16]> =
        LazyLock::new(|| std::array::from_fn(|index| oklab(indexed_color(index as u8))));
    let color = oklab(color);
    let distance = |entry: &[f64; 3]| {
        entry
            .iter()
            .zip(color)
            .map(|(left, right)| (left - right).powi(2))
            .sum::<f64>()
    };
    let (index, _) = PALETTE
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| distance(left).total_cmp(&distance(right)))
        .expect("ANSI palette has 16 colors");
    index as u8
}

#[cfg(test)]
#[path = "color_mode/tests.rs"]
mod tests;
