//! Namespaced re-exports for the agent API.
//!
//! Configuration helpers for reading or clearing the stream fallback live in
//! [`crate::stream_fn`].
//!
//! ```compile_fail
//! use kiana_agent_core::index::get_default_stream_fn;
//! ```

pub use crate::agent::*;
pub use crate::agent_loop::*;
pub use crate::identity::default_agent_identity;
#[cfg(not(target_arch = "wasm32"))]
pub use crate::proxy::*;
pub use crate::stream_fn::set_default_stream_fn;
pub use crate::types::*;
