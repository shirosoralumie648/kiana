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
    /// 整帧超过 relay 的字节上限，在解析前被拒绝。
    #[error("mesh frame exceeds the relay size limit")]
    FrameTooLarge,
    /// 整数超出 JavaScript 能精确表示的线协议范围。
    #[error("integer {0} exceeds the exact JavaScript wire range")]
    UnsafeWireInteger(u64),
    /// relay 帧的 JSON 语法或结构不合法。
    #[error("invalid mesh JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// End-of-session counters reported by a Mesh relay client.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeshSessionSummary {
    /// 成功完成认证的连接数。
    pub authenticated_connections: u64,
    /// 重连尝试的次数。
    pub reconnect_attempts: u32,
    /// 完成的任务数。
    pub tasks_completed: u64,
    /// 失败的任务数。
    pub tasks_failed: u64,
    /// 被取消的任务数。
    pub tasks_cancelled: u64,
}

/// Device capability advertised or required for a relay task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshCapability {
    /// 文件系统访问能力。
    Filesystem,
    /// 执行 shell 命令的能力。
    Shell,
    /// Git 操作能力。
    Git,
    /// 构建能力。
    Build,
}

/// Read or write access requested by a relay dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshOperation {
    /// 只读访问。
    Read,
    /// 写入访问。
    Write,
}

/// Work from the relay with a device binding, expiry, capability requirements, and payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MeshTaskDispatch {
    /// 这次派发的任务 ID。
    pub task_id: String,
    /// 被派发的目标设备 ID。
    pub device_id: String,
    /// 任务失效的 Unix 毫秒时间戳。
    pub expires_at: u64,
    /// 是否为临时任务（会话结束后不再保留）。
    pub ephemeral: bool,
    /// 任务需要的主要能力。
    pub capability: MeshCapability,
    /// 完成任务必须具备的全部能力。
    pub required_capabilities: Vec<MeshCapability>,
    /// 任务请求的读或写操作。
    pub operation: MeshOperation,
    /// 面向用户的简短任务摘要。
    pub summary: String,
    /// 任务载荷；没有时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Map<String, Value>>,
    /// 可选的端到端加密信封；没有时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope: Option<MeshE2eeEnvelope>,
}

/// Terminal outcome returned by the device for a relayed task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshTaskStatus {
    /// 任务成功完成。
    Completed,
    /// 任务执行失败。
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
    /// 设备向 relay 的握手声明。
    DeviceHello {
        /// 发送方设备 ID。
        device_id: String,
        /// 心跳间隔的毫秒数。
        heartbeat_interval_ms: u64,
        /// 这次连接的到期 Unix 毫秒时间戳。
        expires_at: u64,
    },
    /// 设备心跳。
    Heartbeat,
    /// relay 对心跳的确认。
    HeartbeatAck {
        /// 确认的心跳 Unix 毫秒时间戳。
        at: u64,
    },
    /// relay 派发给设备的任务。
    TaskDispatch(MeshTaskDispatch),
    /// relay 要求取消某条任务。
    TaskCancel {
        /// 要取消的任务 ID。
        task_id: String,
    },
    /// 设备回报的任务终局结果。
    #[serde(rename = "task_terminal")]
    TaskResult {
        /// 已终结的任务 ID。
        task_id: String,
        /// 任务的最终状态。
        status: MeshTaskStatus,
        /// 任务成功时的输出；没有时省略。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
        /// 任务失败时的错误说明；没有时省略。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
    },
    /// 设备回传的流式输出块。
    StreamChunk {
        /// 这个流式块所属的任务 ID。
        task_id: String,
        /// 这一块的文本内容。
        content: String,
    },
    /// 要求设备做一次性审批的挑战。
    #[serde(rename = "approval-challenge", rename_all = "snake_case")]
    StepUpChallenge {
        /// 这条审批挑战对应的任务 ID。
        task_id: String,
        /// 被要求做审批的设备 ID。
        approval_device_id: String,
        /// 待审批动作的摘要。
        action_digest: String,
        /// 一次性挑战值。
        nonce: String,
        /// 挑战签发的毫秒时间戳。
        issued_at_ms: u64,
        /// 挑战失效的毫秒时间戳。
        expires_at_ms: u64,
    },
    /// 审批设备对挑战的签名决定。
    #[serde(rename = "approval-decision", rename_all = "snake_case")]
    StepUpDecision {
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
    /// 携带加密信封的密文帧。
    #[serde(rename = "encrypted_payload")]
    E2eeCiphertext {
        /// 这个加密载荷所属的任务 ID。
        task_id: String,
        /// 端到端加密信封。
        envelope: MeshE2eeEnvelope,
    },
    /// relay 的控制错误通知。
    ControlError {
        /// 控制错误的错误码。
        code: String,
        /// 控制错误的说明文字。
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
