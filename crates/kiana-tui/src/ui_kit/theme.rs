use std::sync::Arc;

use crate::theme::{TerminalColorMode, Theme, ThemeColor, current_theme};

/// Resolves styling without initializing or changing the host's global theme.
/// An absent theme means callers render plain text.
pub(crate) fn render_theme() -> Option<Arc<Theme>> {
    current_theme().filter(|theme| allows_color(theme))
}

pub(crate) fn allows_color(theme: &Theme) -> bool {
    theme.terminal_color_mode() != TerminalColorMode::NoColor
        && !std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty())
}

pub(crate) fn theme_fg(color: ThemeColor, text: &str) -> String {
    render_theme().map_or_else(|| text.to_owned(), |theme| theme.fg(color, text))
}
