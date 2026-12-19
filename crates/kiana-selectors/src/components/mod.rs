//! Standalone prompts for CLI startup and session selection.

use kiana_tui::theme::{THEME, ThemeColor};
use kiana_tui::{sanitizer::sanitize_single_line, text::truncate_to_width};

#[doc(hidden)]
pub fn fit_line(text: &str, width: usize) -> String {
    truncate_to_width(&sanitize_single_line(text), width, "…", false)
}

#[doc(hidden)]
pub fn paint_fg(color: ThemeColor, text: &str) -> String {
    THEME.fg(color, text).unwrap_or_else(|_| text.to_owned())
}

pub mod config_selector;
pub mod extension_input;
pub mod extension_selector;
pub mod first_time_setup;
pub mod session_selector;
pub mod session_selector_search;
