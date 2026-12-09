//! Mesh frames exchanged by SDK peers and their shared encrypted envelope.

use std::collections::BTreeSet;

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use super::{MAX_MESH_FRAME_BYTES, wire_integer::MAX_SAFE};

const MAX_CIPHERTEXT_BASE64_BYTES: usize = MAX_MESH_FRAME_BYTES - 1_024;

/// 远端任务可以独立申请的权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeshPermission {
    ReadWorkspace,
    WriteWorkspace,
    Execute,
    Network,
}

/// 来自远程控制方的权限申请。工作区路径使用目标设备的命名空间。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteTaskAccess {
    pub permissions: BTreeSet<MeshPermission>,
    pub workspace_paths: BTreeSet<String>,
    pub write_tools: BTreeSet<String>,
}

/// Algorithm identifier carried in an end-to-end encrypted mesh envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum E2eeAlgorithm {
    #[serde(rename = "x25519-chacha20poly1305-v1")]
    X25519ChaCha20Poly1305V1,
}

/// 供转发端透传的加密信封。收件端解码 base64 字段，将序号作为关联数据，
/// 用协商密钥完成认证后才能接收明文。发送端必须保证同一密钥下 nonce 唯一。
/// 使用 [`Self::from_json`] 和 [`Self::to_json`] 在传输边界校验大小与字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct E2eeEnvelope {
    pub algorithm: E2eeAlgorithm,
    pub ephemeral_pub_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    pub aad_seq: u64,
}

impl E2eeEnvelope {
    /// Serializes the encrypted envelope to wire JSON.
    pub fn to_json(&self) -> Result<String, MeshProtocolError> {
        self.validate()?;
        let json = stringify(&serde_json::to_value(self)?);
        validate_frame_size(&json)?;
        Ok(json)
    }

    /// Decodes and validates the encrypted envelope from wire JSON.
    pub fn from_json(json: &str) -> Result<Self, MeshProtocolError> {
        validate_frame_size(json)?;
        let envelope: Self = serde_json::from_value(
            kiana_json::parse(json).map_err(<serde_json::Error as serde::de::Error>::custom)?,
        )?;
        envelope.validate()?;
        Ok(envelope)
    }

    /// Checks the envelope's integer and decoded field lengths.
    pub fn validate(&self) -> Result<(), MeshProtocolError> {
        use MeshProtocolError::InvalidEnvelopeEncoding;

        validate_wire_integer(self.aad_seq)?;
        if self.ephemeral_pub_b64.len() > 44
            || base64_decoded_len(&self.ephemeral_pub_b64) != Some(32)
        {
            return Err(InvalidEnvelopeEncoding("ephemeral_pub_b64"));
        }
        if self.nonce_b64.len() > 16 || base64_decoded_len(&self.nonce_b64) != Some(12) {
            return Err(InvalidEnvelopeEncoding("nonce_b64"));
        }
        if self.ciphertext_b64.len() > MAX_CIPHERTEXT_BASE64_BYTES
            || base64_decoded_len(&self.ciphertext_b64).is_none_or(|size| size < 16)
        {
            return Err(InvalidEnvelopeEncoding("ciphertext_b64"));
        }
        Ok(())
    }
}

fn base64_decoded_len(encoded: &str) -> Option<usize> {
    let unpadded = encoded.trim_end_matches('=');
    let remainder = unpadded.len() % 4;
    let padding = encoded.len() - unpadded.len();
    if unpadded.is_empty() || remainder == 1 || (padding != 0 && padding != (4 - remainder) % 4) {
        return None;
    }

    let last = unpadded.bytes().try_fold(0, |_, byte| {
        Some(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        })
    })?;
    // An incomplete quartet requires zero bits past the end of the decoded data.
    if last & [0, 0, 15, 3][remainder] != 0 {
        return None;
    }
    Some(unpadded.len() / 4 * 3 + remainder * 3 / 4)
}

/// Mesh 连接帧。设备握手声明身份及 E2EE 能力，收件端根据连接验证身份并应用本地加密策略。
/// 使用 [`Self::from_json`] 和 [`Self::to_json`] 读写完整帧，以执行原始字节数和字段校验。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MeshFrame {
    DeviceHello {
        device_id: String,
        protocol_version: u16,
        supports_e2ee: bool,
    },
    Heartbeat {
        device_id: String,
        sent_at_ms: u64,
    },
    TaskDispatch {
        task_id: String,
        target_device_id: String,
        prompt: String,
        requested_access: RemoteTaskAccess,
    },
    ApprovalChallenge {
        task_id: String,
        approval_device_id: String,
        action_digest: String,
        nonce: String,
        issued_at_ms: u64,
        expires_at_ms: u64,
    },
    /// 收件端使用已绑定且未撤销的设备公钥验证 `decision_signing_payload` 生成的 UTF-8 字节，
    /// 再消费身份契约中的一次性挑战。验签前须核对帧里的任务和挑战字段与待处理记录一致。
    ApprovalDecision {
        task_id: String,
        approval_device_id: String,
        action_digest: String,
        nonce: String,
        approved: bool,
        signature_ed25519_hex: String,
    },
    StreamChunk {
        task_id: String,
        seq: u64,
        chunk: Value,
    },
    TaskTerminal {
        task_id: String,
        status: MeshTaskStatus,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    EncryptedPayload {
        envelope: E2eeEnvelope,
    },
}

/// Outcome reported for a task exchanged with a mesh peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeshTaskStatus {
    Succeeded,
    Failed,
    Cancelled,
    Denied,
}

impl MeshFrame {
    /// 使用与 JavaScript 一致的 JSON 编码导出一帧。
    pub fn to_json(&self) -> Result<String, MeshProtocolError> {
        self.validate()?;
        let json = stringify(&serde_json::to_value(self)?);
        validate_frame_size(&json)?;
        Ok(json)
    }

    /// 在解析 JSON 前检查原始 UTF-8 字节数，包括空白及转义。
    pub fn from_json(json: &str) -> Result<Self, MeshProtocolError> {
        validate_frame_size(json)?;
        let frame: Self = serde_json::from_value(
            kiana_json::parse(json).map_err(<serde_json::Error as serde::de::Error>::custom)?,
        )?;
        frame.validate()?;
        Ok(frame)
    }

    fn validate(&self) -> Result<(), MeshProtocolError> {
        match self {
            Self::Heartbeat { sent_at_ms, .. } => validate_wire_integer(*sent_at_ms),
            Self::ApprovalChallenge {
                issued_at_ms,
                expires_at_ms,
                ..
            } => {
                validate_wire_integer(*issued_at_ms)?;
                validate_wire_integer(*expires_at_ms)
            }
            Self::StreamChunk { seq, .. } => validate_wire_integer(*seq),
            Self::EncryptedPayload { envelope } => envelope.validate(),
            Self::DeviceHello { .. }
            | Self::TaskDispatch { .. }
            | Self::ApprovalDecision { .. }
            | Self::TaskTerminal { .. } => Ok(()),
        }
    }
}

/// Invalid peer wire data or unsupported mesh protocol values.
#[derive(Debug, Error)]
pub enum MeshProtocolError {
    #[error("mesh frame has {size} UTF-8 bytes, above the {MAX_MESH_FRAME_BYTES} byte limit")]
    FrameTooLarge { size: usize },
    #[error("invalid base64 encoding or decoded length for encrypted envelope field {0}")]
    InvalidEnvelopeEncoding(&'static str),
    #[error("integer {0} exceeds the exact JavaScript wire range")]
    UnsafeWireInteger(u64),
    #[error("encrypted frame sequence {received} did not advance past {last_accepted}")]
    Replay { received: u64, last_accepted: u64 },
    #[error("invalid mesh JSON: {0}")]
    Json(#[from] serde_json::Error),
}

fn validate_frame_size(json: &str) -> Result<(), MeshProtocolError> {
    if json.len() > MAX_MESH_FRAME_BYTES {
        return Err(MeshProtocolError::FrameTooLarge { size: json.len() });
    }
    Ok(())
}

fn validate_wire_integer(value: u64) -> Result<(), MeshProtocolError> {
    if value > MAX_SAFE {
        return Err(MeshProtocolError::UnsafeWireInteger(value));
    }
    Ok(())
}
