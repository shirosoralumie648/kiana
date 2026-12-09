//! Compatibility exports for native clipboard and platform input.

pub use kiana_core::native::*;

pub mod module_path;

pub use module_path::get_native_module_candidates;
