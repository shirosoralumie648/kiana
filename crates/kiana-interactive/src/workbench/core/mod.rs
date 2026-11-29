//! WP15 foreground projections and workbench interaction for a single TUI thread.

pub mod commands;
pub mod inbox;
pub mod layout;
pub mod local_source;
pub mod return_view;
pub mod source;
pub mod store;

use kiana_session_core::work_protocol::WireState;
use kiana_tui::sanitizer::sanitize_single_line;

pub(crate) fn label<T: Copy>(
    state: &WireState<T>,
    known: impl FnOnce(T) -> &'static str,
) -> String {
    match state {
        WireState::Known(state) => known(*state).into(),
        WireState::UnsupportedState(raw) => format!("Unsupported ({})", sanitize_single_line(raw)),
    }
}
