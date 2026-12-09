//! Encodes and decodes mesh relay frames carried by WebSocket text messages.

use kiana_protocol::mesh_sync::relay::{self, MeshRelayWireError};

use super::MeshClientError;

pub use relay::{
    MeshCapability, MeshE2eeAlgorithm, MeshE2eeEnvelope, MeshOperation, MeshSessionSummary,
    MeshTaskDispatch, MeshTaskStatus, MeshWireFrame,
};

impl From<MeshRelayWireError> for MeshClientError {
    fn from(error: MeshRelayWireError) -> Self {
        match error {
            MeshRelayWireError::FrameTooLarge => Self::FrameTooLarge,
            MeshRelayWireError::UnsafeWireInteger(value) => Self::UnsafeWireInteger(value),
            MeshRelayWireError::Json(error) => Self::Json(error),
        }
    }
}

/// Encodes an outgoing relay message as protocol JSON.
pub fn encode_mesh_frame(frame: &MeshWireFrame) -> Result<String, MeshClientError> {
    Ok(relay::encode_mesh_frame(frame)?)
}

/// Decodes and validates incoming relay JSON.
pub fn decode_mesh_frame(text: &str) -> Result<MeshWireFrame, MeshClientError> {
    Ok(relay::decode_mesh_frame(text)?)
}
