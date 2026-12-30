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
    /// 读取工作区文件。
    ReadWorkspace,
    /// 写入工作区文件。
    WriteWorkspace,
    /// 在本机执行命令。
    Execute,
    /// 访问网络。
    Network,
}

/// 来自远程控制方的权限申请。工作区路径使用目标设备的命名空间。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteTaskAccess {
    /// 这次远程任务申请的权限集合。
    pub permissions: BTreeSet<MeshPermission>,
    /// 允许访问的工作区路径，使用目标设备的命名空间。
    pub workspace_paths: BTreeSet<String>,
    /// 允许写操作的工具名列表。
    pub write_tools: BTreeSet<String>,
}

/// Algorithm identifier carried in an end-to-end encrypted mesh envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum E2eeAlgorithm {
    /// X25519 密钥协商 + ChaCha20-Poly1305 的 v1 加密方案。
    #[serde(rename = "x25519-chacha20poly1305-v1")]
    X25519ChaCha20Poly1305V1,
}

/// 供转发端透传的加密信封。收件端解码 base64 字段，将序号作为关联数据，
/// 用协商密钥完成认证后才能接收明文。发送端必须保证同一密钥下 nonce 唯一。
/// 使用 [`Self::from_json`] 和 [`Self::to_json`] 在传输边界校验大小与字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct E2eeEnvelope {
    /// 加密信封使用的算法标识。
    pub algorithm: E2eeAlgorithm,
    /// 发送方临时 X25519 公钥的 base64（32 字节）。
    pub ephemeral_pub_b64: String,
    /// 本次加密的 nonce base64（12 字节），同一密钥下不得重复。
    pub nonce_b64: String,
    /// 密文（含认证标签）的 base64。
    pub ciphertext_b64: String,
    /// 作为关联数据参与认证的序号；接收端必须验证其单调递增。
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
    /// 设备握手：声明设备身份、协议版本与 E2EE 能力。
    DeviceHello {
        /// 发送方设备 ID，用于识别连接身份。
        device_id: String,
        /// 发送方使用的 Mesh 协议版本号。
        protocol_version: u16,
        /// 发送方是否支持端到端加密。
        supports_e2ee: bool,
    },
    /// 定期心跳，供对端确认连接仍然存活。
    Heartbeat {
        /// 发送心跳的设备 ID。
        device_id: String,
        /// 发送时刻的毫秒时间戳。
        sent_at_ms: u64,
    },
    /// 向目标设备派发任务，附带提示词与申请的访问级别。
    TaskDispatch {
        /// 本次派发的任务 ID。
        task_id: String,
        /// 要接收任务的设备 ID。
        target_device_id: String,
        /// 派给远端设备的任务提示词。
        prompt: String,
        /// 请求的远端访问级别。
        requested_access: RemoteTaskAccess,
    },
    /// 要求审批设备就某个动作做一次性审批挑战。
    ApprovalChallenge {
        /// 这条审批挑战对应的任务 ID。
        task_id: String,
        /// 被要求做审批的设备 ID。
        approval_device_id: String,
        /// 待审批动作的摘要，审批决定必须回显同一值。
        action_digest: String,
        /// 一次性挑战值，防止重放。
        nonce: String,
        /// 挑战签发的毫秒时间戳。
        issued_at_ms: u64,
        /// 挑战失效的毫秒时间戳。
        expires_at_ms: u64,
    },
    /// 收件端使用已绑定且未撤销的设备公钥验证 `decision_signing_payload` 生成的 UTF-8 字节，
    /// 再消费身份契约中的一次性挑战。验签前须核对帧里的任务和挑战字段与待处理记录一致。
    ApprovalDecision {
        /// 这条审批决定对应的任务 ID。
        task_id: String,
        /// 做出审批决定的设备 ID。
        approval_device_id: String,
        /// 被审批动作的摘要，须与挑战里的值一致。
        action_digest: String,
        /// 被回应的一次性挑战值。
        nonce: String,
        /// 审批是否通过。
        approved: bool,
        /// 审批设备用 Ed25519 私钥对决定载荷的签名（十六进制）。
        signature_ed25519_hex: String,
    },
    /// 任务流式输出的一块数据。
    StreamChunk {
        /// 这个流式块所属的任务 ID。
        task_id: String,
        /// 块在流中的序号，用于检测乱序。
        seq: u64,
        /// 流式输出的这一块原始 JSON 内容。
        chunk: Value,
    },
    /// 任务已经终结的状态通知。
    TaskTerminal {
        /// 已终结的任务 ID。
        task_id: String,
        /// 任务的最终状态。
        status: MeshTaskStatus,
        /// 可选的补充说明；没有时省略。
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// 携带端到端加密信封的载荷帧。
    EncryptedPayload {
        /// 端到端加密信封。
        envelope: E2eeEnvelope,
    },
}

/// Outcome reported for a task exchanged with a mesh peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeshTaskStatus {
    /// 任务成功完成。
    Succeeded,
    /// 任务执行失败。
    Failed,
    /// 任务被取消。
    Cancelled,
    /// 任务被拒绝，未获授权。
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
    /// 整帧 UTF-8 字节数超过 `MAX_MESH_FRAME_BYTES`，在解析前就被拒绝。
    #[error("mesh frame has {size} UTF-8 bytes, above the {MAX_MESH_FRAME_BYTES} byte limit")]
    FrameTooLarge {
        /// 这条帧的 UTF-8 字节数，超过 `MAX_MESH_FRAME_BYTES` 时拒绝。
        size: usize,
    },
    /// 加密信封某个字段的 base64 或解码长度非法；参数是字段名。
    #[error("invalid base64 encoding or decoded length for encrypted envelope field {0}")]
    InvalidEnvelopeEncoding(&'static str),
    /// 整数超出 JavaScript 能精确表示的线协议范围。
    #[error("integer {0} exceeds the exact JavaScript wire range")]
    UnsafeWireInteger(u64),
    /// 加密帧序号没有大于此前已接受的值，按重放拒绝。
    #[error("encrypted frame sequence {received} did not advance past {last_accepted}")]
    Replay {
        /// 这次收到的加密帧序号。
        received: u64,
        /// 此前已接受的最大序号，received 必须大于它。
        last_accepted: u64,
    },
    /// 帧的 JSON 语法或结构不合法。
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
