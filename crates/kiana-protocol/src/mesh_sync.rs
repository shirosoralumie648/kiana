//! Cloud sharing, Mesh connection frames and synchronization status contracts.

pub mod backup;
pub mod peer;
pub mod policy;
pub mod relay;
pub mod status;
pub mod wire_integer;

/// Upper bound for the complete UTF-8 JSON message on either Mesh transport.
pub const MAX_MESH_FRAME_BYTES: usize = 64 * 1024;
