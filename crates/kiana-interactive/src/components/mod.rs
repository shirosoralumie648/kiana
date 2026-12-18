//! Reusable SDK widgets and standalone setup and selection dialogs.

use kiana_tui::theme::{THEME, ThemeColor};
use kiana_tui::{sanitizer::sanitize_single_line, text::truncate_to_width};

fn fit_line(text: &str, width: usize) -> String {
    truncate_to_width(&sanitize_single_line(text), width, "…", false)
}

fn paint_fg(color: ThemeColor, text: &str) -> String {
    THEME.fg(color, text).unwrap_or_else(|_| text.to_owned())
}

pub use kiana_tui::ui_kit::{
    auth_url, bordered_loader, countdown_timer, diff, dynamic_border, keybinding_hints, kiana_logo,
    themed_text, visual_truncate,
};

// --- 子模块 ---
pub mod approval_mode_indicator;
pub mod assistant_message;
pub mod bash_execution;
pub mod branch_summary_message;
pub mod compaction_summary_message;
pub mod config_selector;
pub mod custom_editor;
pub mod custom_entry;
pub mod custom_message;
pub mod extension_editor;
pub mod extension_input;
pub mod extension_selector;
pub mod first_time_setup;
pub mod footer;
pub mod hooks_dialog;
pub mod index;
pub mod local_timer;
pub mod login_dialog;
pub mod markdown_transform;
pub mod mcp_dialog;
pub mod mermaid;
pub mod model_selector;
pub mod oauth_selector;
pub mod permissions_dialog;
pub mod radius_login_selector;
pub mod rewind_selector;
pub mod scoped_models_selector;
pub mod session_selector;
pub mod session_selector_search;
pub mod settings_submenu;
pub mod show_images_selector;
pub mod skill_invocation_message;
pub mod status_indicator;
pub mod tasks_dialog;
pub mod theme_selector;
pub mod thinking_selector;
pub mod todo_panel;
pub mod tool_execution;
pub mod trust_selector;
pub mod user_message;
pub mod user_message_selector;

pub(crate) mod status_line_setup;
