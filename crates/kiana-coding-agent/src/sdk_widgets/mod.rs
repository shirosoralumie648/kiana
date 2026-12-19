//! Public widget compatibility for Rust consumers. These modules only
//! implement reusable views. The terminal event loops live in Agent and Work.
pub mod components;
mod display_text;
pub mod model_catalog_refresh;

pub use components::index::*;
pub use kiana_selectors::{external_editor, model_search, render_core};
