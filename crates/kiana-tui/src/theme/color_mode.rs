use std::ffi::OsStr;
use std::sync::LazyLock;

use crate::{
    Color, TerminalColorMode as TuiColorMode, background_ansi, color_to_oklch, foreground_ansi,
    indexed_color,
};

/// Color depth used by theme formatting.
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

impl TerminalColorMode {
    pub(crate) fn detect(capabilities: TuiColorMode) -> Self {
        Self::from_environment(
            capabilities,
            std::env::var_os("NO_COLOR").as_deref(),
            std::env::var("TERM").ok().as_deref(),
        )
    }

    fn from_environment(
        capabilities: TuiColorMode,
        no_color: Option<&OsStr>,
        term: Option<&str>,
    ) -> Self {
        if no_color.is_some_and(|value| !value.is_empty()) || term == Some("dumb") {
            return Self::NoColor;
        }
        match capabilities {
            TuiColorMode::Truecolor => Self::Truecolor,
            TuiColorMode::Palette256 => match term {
                Some(term) if !term.is_empty() && !term.contains("256color") => Self::Ansi16,
                _ => Self::Palette256,
            },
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
