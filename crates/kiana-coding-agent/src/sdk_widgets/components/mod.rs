//! Reusable rendering components exported by the Rust SDK.

pub use kiana_selectors::components::*;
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
pub mod custom_editor;
pub mod custom_entry;
pub mod custom_message;
pub mod extension_editor;
pub mod footer;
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
pub mod scoped_models_selector;
pub mod settings_submenu;
pub mod show_images_selector;
pub mod skill_invocation_message;
pub mod status_indicator;
pub mod tasks_dialog;
pub mod theme_selector;
pub mod thinking_selector;
pub mod tool_execution;
pub mod trust_selector;
pub mod user_message;
pub mod user_message_selector;

pub(crate) mod status_line_setup;
