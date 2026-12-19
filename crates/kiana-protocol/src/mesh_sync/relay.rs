//! Mesh frames exchanged between a device and the Worker relay.

pub mod work;

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{MAX_MESH_FRAME_BYTES, wire_integer::MAX_SAFE};

pub use super::peer::{E2eeAlgorithm as MeshE2eeAlgorithm, E2eeEnvelope as MeshE2eeEnvelope};

/// Invalid relay JSON, unsafe integer values, or a frame exceeding the relay byte limit.
#[derive(Debug, thiserror::Error)]
pub enum MeshRelayWireError {
    #[error("mesh frame exceeds the relay size limit")]
    FrameTooLarge,
    #[error("integer {0} exceeds the exact JavaScript wire range")]
    UnsafeWireInteger(u64),
    #[error("invalid mesh JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// End-of-session counters reported by a Mesh relay client.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeshSessionSummary {
    pub authenticated_connections: u64,
    pub reconnect_attempts: u32,
    pub tasks_completed: u64,
    pub tasks_failed: u64,
    pub tasks_cancelled: u64,
}

/// Device capability advertised or required for a relay task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshCapability {
    Filesystem,
    Shell,
    Git,
    Build,
}

/// Read or write access requested by a relay dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshOperation {
    Read,
    Write,
}

/// Work from the relay with a device binding, expiry, capability requirements, and payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MeshTaskDispatch {
    pub task_id: String,
    pub device_id: String,
    pub expires_at: u64,
    pub ephemeral: bool,
    pub capability: MeshCapability,
    pub required_capabilities: Vec<MeshCapability>,
    pub operation: MeshOperation,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<MeshE2eeEnvelope>,
}

/// Terminal outcome returned by the device for a relayed task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshTaskStatus {
    Completed,
    Failed,
    /// Acknowledges cancellation sent by the relay.
    Cancelled,
}

/// Device relay frames use the Worker's casing. Signed approval frames use the SDK's casing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MeshWireFrame {
    DeviceHello {
        device_id: String,
        heartbeat_interval_ms: u64,
        expires_at: u64,
    },
    Heartbeat,
    HeartbeatAck {
        at: u64,
    },
    TaskDispatch(MeshTaskDispatch),
    TaskCancel {
        task_id: String,
    },
    #[serde(rename = "task_terminal")]
    TaskResult {
        task_id: String,
        status: MeshTaskStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
    },
    StreamChunk {
        task_id: String,
        content: String,
    },
    #[serde(rename = "approval-challenge", rename_all = "snake_case")]
    StepUpChallenge {
        task_id: String,
        approval_device_id: String,
        action_digest: String,
        nonce: String,
        issued_at_ms: u64,
        expires_at_ms: u64,
    },
    #[serde(rename = "approval-decision", rename_all = "snake_case")]
    StepUpDecision {
        task_id: String,
        approval_device_id: String,
        action_digest: String,
        nonce: String,
        approved: bool,
        signature_ed25519_hex: String,
    },
    #[serde(rename = "encrypted_payload")]
    E2eeCiphertext {
        task_id: String,
        envelope: MeshE2eeEnvelope,
    },
    ControlError {
        code: String,
        message: String,
    },
}

/// Serializes a relay frame after enforcing its size and integer limits.
pub fn encode_mesh_frame(frame: &MeshWireFrame) -> Result<String, MeshRelayWireError> {
    validate_wire_integers(frame)?;
    let text = stringify(&serde_json::to_value(frame)?);
    check_frame_size(&text)?;
    Ok(text)
}

/// Decodes a relay text frame within the wire size and integer limits.
pub fn decode_mesh_frame(text: &str) -> Result<MeshWireFrame, MeshRelayWireError> {
    check_frame_size(text)?;
    let frame = serde_json::from_value(
        kiana_json::parse(text).map_err(<serde_json::Error as serde::de::Error>::custom)?,
    )?;
    validate_wire_integers(&frame)?;
    Ok(frame)
}

fn check_frame_size(text: &str) -> Result<(), MeshRelayWireError> {
    if text.len() > MAX_MESH_FRAME_BYTES {
        return Err(MeshRelayWireError::FrameTooLarge);
    }
    Ok(())
}

fn validate_wire_integers(frame: &MeshWireFrame) -> Result<(), MeshRelayWireError> {
    use MeshWireFrame::*;
    match frame {
        DeviceHello {
            heartbeat_interval_ms,
            expires_at,
            ..
        } => {
            safe_integer(*heartbeat_interval_ms)?;
            safe_integer(*expires_at)
        }
        HeartbeatAck { at } => safe_integer(*at),
        TaskDispatch(task) => task.validate_wire_integers(),
        StepUpChallenge {
            issued_at_ms,
            expires_at_ms,
            ..
        } => {
            safe_integer(*issued_at_ms)?;
            safe_integer(*expires_at_ms)
        }
        E2eeCiphertext { envelope, .. } => safe_integer(envelope.aad_seq),
        Heartbeat
        | TaskCancel { .. }
        | TaskResult { .. }
        | StreamChunk { .. }
        | StepUpDecision { .. }
        | ControlError { .. } => Ok(()),
    }
}

impl MeshTaskDispatch {
    /// Checks the dispatch integers before admission or encoding.
    pub fn validate_wire_integers(&self) -> Result<(), MeshRelayWireError> {
        safe_integer(self.expires_at)?;
        if let Some(envelope) = &self.envelope {
            safe_integer(envelope.aad_seq)?;
        }
        Ok(())
    }
}

fn safe_integer(value: u64) -> Result<(), MeshRelayWireError> {
    if value > MAX_SAFE {
        return Err(MeshRelayWireError::UnsafeWireInteger(value));
    }
    Ok(())
}
