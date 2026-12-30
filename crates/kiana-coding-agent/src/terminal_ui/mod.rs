//! Shared terminal primitives. Only the view produces escape sequences.
//! Sanitize dynamic text before inline styling and column layout.
pub(crate) mod approvals;
pub(crate) mod composer;
pub(crate) mod diff_preview;
mod editor;
pub(crate) mod events;
pub(crate) mod exit;
pub(crate) mod footer;
mod frame;
pub(crate) mod help;
pub(crate) mod idle_cpu;
pub(crate) mod locale;
pub(crate) mod menu;
pub(crate) mod model_catalog;
pub(crate) mod mouse;
pub(crate) mod prose;
pub(crate) mod rpc;
mod session_status;
pub(crate) mod shell;
pub(crate) mod shortcuts;
pub(crate) mod signals;
pub(crate) mod style;
pub(crate) mod ultra;
pub(crate) mod wait;

pub(crate) use editor::{Caret, Editor, clean};
pub(crate) use frame::Screen;

/// In the raw terminal Ctrl+J sends LF, whereas Enter sends CR. Keep the
/// distinction even when the generic key parser accepts either as Enter.
pub(crate) fn matches_key(input: &str, name: &str) -> bool {
    if input == "\n" {
        name == "ctrl+j"
    } else {
        kiana_tui::keys::matches_key(input, name)
    }
}
