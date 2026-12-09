pub(crate) mod bottom_pane;
pub(crate) mod command_palette;
pub(crate) mod decision_card;
pub(crate) mod exec_cell;
pub(crate) mod history;
pub(crate) mod inspector_drawer;
mod model_manager;
pub(crate) mod permissions;
pub(crate) mod pulse_bar;
pub(crate) mod resources;
pub(crate) mod settings;
pub(crate) mod tasks;

use kiana_tui::theme::{THEME, ThemeBg, ThemeColor};
use kiana_tui::{sanitizer::sanitize_single_line, text::truncate_to_width};

pub(crate) fn fit_line(text: &str, width: usize) -> String {
    truncate_to_width(&sanitize_single_line(text), width, "…", false)
}

pub(crate) fn paint_fg(color: ThemeColor, text: &str) -> String {
    THEME.fg(color, text).unwrap_or_else(|_| text.to_owned())
}

pub(crate) fn paint_bg(color: ThemeBg, text: &str) -> String {
    THEME.bg(color, text).unwrap_or_else(|_| text.to_owned())
}
