//! 【云端 / 远控纯契约】设备身份、临时登录和远控写入的二次确认契约，与本地子进程 [`crate::KianaClient`] 零耦合。
//!
//! 登录宿主用设备记录识别已绑定的公钥。临时会话宿主在打开本地存储前应用策略，
//! 在退出或过期时释放内存中的会话状态。远控宿主为具体写操作创建一次挑战，
//! 验证移动设备的签名与当前绑定状态后，才用挑战消费该设备的答复。
//! 密钥管理、签名验证、时钟与会话清理由这些调用方提供。

use std::fmt;

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::MAX_SAFE_JSON_INTEGER;

/// 身份字段超出 Rust 和 JavaScript 可共同精确表示的整数范围。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("identity integer {0} exceeds the exact JavaScript wire range")]
pub struct IdentityWireError(u64);

fn validate_wire_integer(value: u64) -> Result<(), IdentityWireError> {
    if value > MAX_SAFE_JSON_INTEGER {
        return Err(IdentityWireError(value));
    }
    Ok(())
}

/// 区分绑定设备登录与仅在内存保留会话的临时登录。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginMode {
    /// 绑定设备密钥的持久登录。
    PersistentDevice,
    /// 只在内存中保留会话和凭据的临时登录。
    EphemeralGuest,
}

impl LoginMode {
    /// 导出稳定的 JSON 登录模式字符串。
    pub fn to_json(self) -> String {
        stringify(&json!(self))
    }
}

/// 账户已绑定的 Ed25519 公钥记录。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceKeyRecord {
    /// 设备记录的唯一标识。
    pub device_id: String,
    /// 已绑定的 Ed25519 公钥，32 字节的十六进制编码（64 个字符）。
    pub public_key_ed25519_hex: String,
    /// 设备平台标识；空白时记录不生效。
    pub platform: String,
    /// 登记时间（毫秒时间戳）；大于 `now_ms` 时 `is_active_at` 为 false。
    pub enrolled_at_ms: u64,
    /// 是否已撤销；撤销后 `is_active_at` 为 false。
    pub revoked: bool,
}

impl DeviceKeyRecord {
    /// 检查记录已生效、未撤销且公钥编码为 32 字节十六进制。调用方仍须验签。
    pub fn is_active_at(&self, now_ms: u64) -> bool {
        !self.revoked
            && self.enrolled_at_ms <= now_ms
            && !self.device_id.trim().is_empty()
            && !self.platform.trim().is_empty()
            && self.public_key_ed25519_hex.len() == 64
            && self
                .public_key_ed25519_hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
    }

    /// 导出设备公钥记录的规范 JSON。
    pub fn to_json(&self) -> Result<String, IdentityWireError> {
        validate_wire_integer(self.enrolled_at_ms)?;
        Ok(stringify(&json!(self)))
    }
}

/// 临时登录必须遵守的三个限制和最长存活时间。
///
/// 构造和反序列化都要求禁止写盘、令牌仅驻内存、远控写入须二次确认。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "EphemeralSessionPolicyFields")]
pub struct EphemeralSessionPolicy {
    zero_disk_writes: bool,
    ram_only_tokens: bool,
    require_step_up_for_remote_write: bool,
    ttl_secs: u64,
}

#[derive(Deserialize)]
struct EphemeralSessionPolicyFields {
    zero_disk_writes: bool,
    ram_only_tokens: bool,
    require_step_up_for_remote_write: bool,
    ttl_secs: u64,
}

impl TryFrom<EphemeralSessionPolicyFields> for EphemeralSessionPolicy {
    type Error = &'static str;

    fn try_from(fields: EphemeralSessionPolicyFields) -> Result<Self, Self::Error> {
        if fields.ttl_secs > MAX_SAFE_JSON_INTEGER {
            return Err("ephemeral session TTL exceeds the exact JavaScript wire range");
        }
        if fields.zero_disk_writes
            && fields.ram_only_tokens
            && fields.require_step_up_for_remote_write
        {
            Ok(Self::new(fields.ttl_secs))
        } else {
            Err(
                "ephemeral sessions require zero disk writes, RAM-only tokens and remote write step-up",
            )
        }
    }
}

impl Default for EphemeralSessionPolicy {
    fn default() -> Self {
        Self::new(3_600)
    }
}

impl EphemeralSessionPolicy {
    /// 创建固定安全限制的策略。`ttl_secs == 0` 时会话立即过期。
    pub const fn new(ttl_secs: u64) -> Self {
        Self {
            zero_disk_writes: true,
            ram_only_tokens: true,
            require_step_up_for_remote_write: true,
            ttl_secs,
        }
    }

    /// Returns whether the ephemeral policy prohibits all disk writes.
    pub const fn zero_disk_writes(&self) -> bool {
        self.zero_disk_writes
    }

    /// Returns whether authentication tokens must stay in memory.
    pub const fn ram_only_tokens(&self) -> bool {
        self.ram_only_tokens
    }

    /// Returns whether remote writes require additional approval.
    pub const fn require_step_up_for_remote_write(&self) -> bool {
        self.require_step_up_for_remote_write
    }

    /// Returns the guest session lifetime in seconds.
    pub const fn ttl_secs(&self) -> u64 {
        self.ttl_secs
    }

    /// 宿主在打开会话文件、缓存、日志或任何其他持久化入口前检查此权限。
    pub const fn permits_disk_write(&self) -> bool {
        !self.zero_disk_writes
    }

    /// 到达 TTL 即过期。时钟先于会话开始时按过期处理。
    ///
    /// 两个毫秒时间应来自同一可信的单调时钟。
    pub const fn is_expired(&self, started_at_ms: u64, now_ms: u64) -> bool {
        match now_ms.checked_sub(started_at_ms) {
            Some(elapsed_ms) => elapsed_ms / 1_000 >= self.ttl_secs,
            None => true,
        }
    }

    /// 退出或过期即触发清理。宿主据此停止会话并释放令牌和其他临时状态。
    pub const fn requires_cleanup(&self, started_at_ms: u64, now_ms: u64, exited: bool) -> bool {
        exited || self.is_expired(started_at_ms, now_ms)
    }

    /// 导出临时登录策略的规范 JSON。
    pub fn to_json(&self) -> Result<String, IdentityWireError> {
        validate_wire_integer(self.ttl_secs)?;
        Ok(stringify(&json!(self)))
    }
}

/// 创建或消费二次确认挑战时的错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum StepUpApprovalError {
    /// 挑战字段为空、有效窗口非法或时间超出 JavaScript 精确整数范围。
    #[error("step-up challenge has missing fields or an invalid validity window")]
    InvalidChallenge,
    /// 挑战已被一份答复消费。
    #[error("step-up challenge has already been consumed")]
    AlreadyConsumed,
    /// 当前时间不在 `[issued_at_ms, expires_at_ms)` 窗口内。
    #[error("step-up challenge is outside its validity window")]
    Expired,
    /// 答复的设备 ID、动作摘要或 nonce 与签发的挑战不符。
    #[error("step-up approval does not match the issued challenge")]
    Mismatch,
    /// 连续不匹配次数达到 `MAX_STEP_UP_ATTEMPTS`，挑战作废。
    #[error("step-up challenge has exhausted its failed attempts")]
    AttemptsExhausted,
}

/// 一次挑战允许的最大不匹配答复次数。
pub const MAX_STEP_UP_ATTEMPTS: u8 = 5;

#[derive(Debug)]
enum ChallengeState {
    Pending { failed_attempts: u8 },
    Consumed,
    Expired,
    AttemptsExhausted,
}

/// 绑定到一个确认设备和一项远控操作的一次性挑战。
///
/// 宿主为每次签发生成新鲜且不可预测的 nonce，并将本状态保存在签发端。
/// JSON 只携带待签名的挑战字段，消费状态由同一个实例持有。
pub struct StepUpApprovalChallenge {
    approval_device_id: String,
    action_digest: String,
    nonce: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
    state: ChallengeState,
}

impl fmt::Debug for StepUpApprovalChallenge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StepUpApprovalChallenge")
            .field("approval_device_id", &self.approval_device_id)
            .field("action_digest", &self.action_digest)
            .field("issued_at_ms", &self.issued_at_ms)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl StepUpApprovalChallenge {
    /// 签发一项具体操作的挑战，有效窗口为 `[issued_at_ms, expires_at_ms)`。
    /// `action_digest` 由签发方绑定到完整写操作及其目标。时间须能在 JavaScript 中精确表示。
    pub fn new(
        approval_device_id: impl Into<String>,
        action_digest: impl Into<String>,
        nonce: impl Into<String>,
        issued_at_ms: u64,
        expires_at_ms: u64,
    ) -> Result<Self, StepUpApprovalError> {
        let approval_device_id = approval_device_id.into();
        let action_digest = action_digest.into();
        let nonce = nonce.into();
        if approval_device_id.trim().is_empty()
            || action_digest.trim().is_empty()
            || nonce.trim().is_empty()
            || issued_at_ms >= expires_at_ms
            || expires_at_ms > MAX_SAFE_JSON_INTEGER
        {
            return Err(StepUpApprovalError::InvalidChallenge);
        }
        Ok(Self {
            approval_device_id,
            action_digest,
            nonce,
            issued_at_ms,
            expires_at_ms,
            state: ChallengeState::Pending { failed_attempts: 0 },
        })
    }

    /// Returns the bound device that must approve or deny this action.
    pub fn approval_device_id(&self) -> &str {
        &self.approval_device_id
    }

    /// Returns the digest of the action being authorized.
    pub fn action_digest(&self) -> &str {
        &self.action_digest
    }

    /// Returns the unique value that binds a reply to this challenge.
    pub fn nonce(&self) -> &str {
        &self.nonce
    }

    /// Returns the challenge issuance time in milliseconds.
    pub const fn issued_at_ms(&self) -> u64 {
        self.issued_at_ms
    }

    /// Returns the first millisecond at which the challenge is expired.
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    /// 消费已验签的同意或拒绝答复。宿主须先确认签名覆盖决定及挑战字段，且设备绑定仍有效。
    /// 首份有效答复、到达截止时间或连续五次答复不匹配都会终结挑战。
    /// 执行写入还要求签名决定为同意，访客会话仍有效，并且当前本地策略允许该操作。
    pub fn consume(
        &mut self,
        verified_device_id: &str,
        action_digest: &str,
        nonce: &str,
        now_ms: u64,
    ) -> Result<(), StepUpApprovalError> {
        let failed_attempts = match &mut self.state {
            ChallengeState::Consumed => return Err(StepUpApprovalError::AlreadyConsumed),
            ChallengeState::Expired => return Err(StepUpApprovalError::Expired),
            ChallengeState::AttemptsExhausted => {
                return Err(StepUpApprovalError::AttemptsExhausted);
            }
            ChallengeState::Pending { failed_attempts } => failed_attempts,
        };
        if now_ms >= self.expires_at_ms {
            self.state = ChallengeState::Expired;
            return Err(StepUpApprovalError::Expired);
        }
        if now_ms < self.issued_at_ms {
            return Err(StepUpApprovalError::Expired);
        }
        let matches = constant_time_eq(&self.approval_device_id, verified_device_id)
            & constant_time_eq(&self.action_digest, action_digest)
            & constant_time_eq(&self.nonce, nonce);
        if !matches {
            *failed_attempts += 1;
            if *failed_attempts == MAX_STEP_UP_ATTEMPTS {
                self.state = ChallengeState::AttemptsExhausted;
                return Err(StepUpApprovalError::AttemptsExhausted);
            }
            return Err(StepUpApprovalError::Mismatch);
        }
        self.state = ChallengeState::Consumed;
        Ok(())
    }

    /// 导出供确认设备处理的挑战字段。
    pub fn to_json(&self) -> String {
        stringify(&json!({
            "approval_device_id": self.approval_device_id,
            "action_digest": self.action_digest,
            "nonce": self.nonce,
            "issued_at_ms": self.issued_at_ms,
            "expires_at_ms": self.expires_at_ms,
        }))
    }

    /// 导出移动设备签名和收件端验签共用的 JSON 文本。双方使用原始挑战与同一任务 ID。
    pub fn decision_signing_payload(&self, task_id: &str, approved: bool) -> String {
        stringify(&json!({
            "type": "approval-decision",
            "task_id": task_id,
            "approval_device_id": self.approval_device_id,
            "action_digest": self.action_digest,
            "nonce": self.nonce,
            "issued_at_ms": self.issued_at_ms,
            "expires_at_ms": self.expires_at_ms,
            "approved": approved,
        }))
    }
}

fn constant_time_eq(expected: &str, supplied: &str) -> bool {
    let supplied = supplied.as_bytes();
    let mut difference = expected.len() ^ supplied.len();
    // 挑战字段长度随挑战公开。循环不会根据任何字节的内容提前退出。
    for (index, expected_byte) in expected.bytes().enumerate() {
        let supplied_byte = supplied.get(index).copied().unwrap_or_default();
        let byte_difference = expected_byte ^ supplied_byte;
        // SAFETY: 读取已初始化且仍存活的局部值。挥发性读取保留每个字节的比较。
        difference |= usize::from(unsafe { std::ptr::read_volatile(&byte_difference) });
    }
    difference == 0
}
