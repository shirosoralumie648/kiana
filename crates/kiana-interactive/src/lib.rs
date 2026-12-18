//! Standalone CLI pickers, extension components and SDK rendering helpers.
//!
//! `kiana-coding-agent` uses this library for setup, configuration, session
//! selection, external editing, and the reusable widgets exposed by its SDK.

pub mod components;
mod display_text;
pub mod external_editor;
pub mod install_telemetry;
pub mod model_catalog_refresh;
pub mod model_search;
pub mod program_status_reporter;
pub mod render_core;

pub use components::index::*;
