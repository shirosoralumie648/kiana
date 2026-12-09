//! WP-D0 薄内核共享窄类型：稳定身份、单调修订、内容摘要与证据引用。
//!
//! 本模块为 D0 五组领域契约（GoalContract、WorkLedgerV3、ObservationRegistry、
//! 四扩展 trait、VerificationOutcome）提供统一窄类型，禁止裸字符串与裸整数混用。

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::subagent::work::RunId;

/// 审批卡片或控制面可提交的四类终态决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    ApproveOnce,
    Deny,
    Expire,
    Cancel,
}

/// Work 全局唯一稳定身份（跨会话/重启不变）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkUid(pub String);

impl WorkUid {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("work_uid must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkUid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 会话/所有者对话身份。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationId(pub String);

impl ConversationId {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("conversation_id must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Work 账本单调修订号（每次原子提交严格递增 1）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct WorkRevision(pub u64);

impl WorkRevision {
    /// 初始修订号。
    pub const ZERO: Self = Self(0);

    /// 下一修订号（溢出保护）。
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// 计划图单调修订号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PlanRevision(pub u64);

impl PlanRevision {
    pub const ZERO: Self = Self(0);

    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// 意图合约单调修订号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct IntentRevision(pub u64);

impl IntentRevision {
    /// 初始修订号。
    pub const ZERO: Self = Self(0);

    /// 下一修订号（溢出保护）。
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// append-only journal 连续序号（从 1 开始连续递增，0 表示空 journal）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct JournalSeq(pub u64);

impl JournalSeq {
    /// 初始空水位。
    pub const ZERO: Self = Self(0);

    /// 下一水位（溢出保护）。
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// 条款与 `must_not` 约束共享的稳定 ID（退役后永不复用）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClauseId(pub String);

impl ClauseId {
    /// 构造并校验非空且无前后空白。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() || value.trim() != value {
            return Err("clause_id must be non-empty without surrounding whitespace".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ClauseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 宿主/用户确认引用（意图编辑必须携带非空确认凭据）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConfirmationRef(pub String);

impl ConfirmationRef {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("confirmation_ref must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 观测稳定身份。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ObservationId(pub String);

impl ObservationId {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("observation_id must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 内容寻址归档身份。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArchiveId(pub String);

impl ArchiveId {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("archive_id must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 候选产物修订标识（绑定验收结论与工作区状态）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CandidateRevision(pub String);

impl CandidateRevision {
    /// 构造并校验非空。
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("candidate_revision must not be empty".to_string());
        }
        Ok(Self(value))
    }

    /// 字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 64 位小写十六进制 SHA-256 摘要。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Digest(pub String);

impl Digest {
    /// 计算字节切片的 SHA-256 摘要。
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let hash = Sha256::digest(bytes);
        Self(hex::encode(hash))
    }

    /// 校验已有摘要字符串为 64 位小写十六进制。
    pub fn parse(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        let valid = value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid {
            return Err(format!(
                "digest must be 64 lowercase hex characters, got `{value}`"
            ));
        }
        Ok(Self(value))
    }

    /// 摘要字符串视图。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 内容寻址、归属明确的不可变证据引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRef {
    /// 证据稳定标识。
    pub id: String,
    /// 归属 Work。
    pub work: WorkUid,
    /// 原始字节 SHA-256 摘要。
    pub sha256: Digest,
    /// 原始字节长度。
    pub byte_len: u64,
    /// 可选媒体类型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

impl EvidenceRef {
    /// 校验字段完整性（非空 id、非空 work、有效 sha256）。
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("evidence id must not be empty".to_string());
        }
        if self.work.0.trim().is_empty() {
            return Err("evidence work must not be empty".to_string());
        }
        Digest::parse(self.sha256.0.clone())?;
        Ok(())
    }

    /// 核对给定原始字节是否与本引用的摘要和长度严格一致。
    pub fn verify_bytes(&self, bytes: &[u8]) -> Result<(), String> {
        self.validate()?;
        if bytes.len() as u64 != self.byte_len {
            return Err(format!(
                "evidence `{}` byte length mismatch: expected {}, got {}",
                self.id,
                self.byte_len,
                bytes.len()
            ));
        }
        let actual = Digest::from_bytes(bytes);
        if actual != self.sha256 {
            return Err(format!(
                "evidence `{}` digest mismatch: expected {}, got {}",
                self.id, self.sha256, actual
            ));
        }
        Ok(())
    }
}

/// 原子提交成功后返回的收据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitReceipt {
    /// 被提交的 Work。
    pub work_uid: WorkUid,
    /// 提交后的最新修订号。
    pub revision: WorkRevision,
    /// 提交对应的连续 journal 水位。
    pub journal_seq: JournalSeq,
    /// 活动 Run（若有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run: Option<RunId>,
    /// 本次提交事件规范 JSON 的 SHA-256 摘要。
    pub event_digest: Digest,
}

/// Work 写路径拒绝与存储错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    /// 期望修订号与当前权威修订不一致（CAS 冲突）。
    #[error("revision conflict: expected {expected:?}, actual {actual:?}")]
    RevisionConflict {
        expected: WorkRevision,
        actual: WorkRevision,
    },
    /// 请求对话不是该 Work 的 owner。
    #[error("work `{work}` is owned by `{owner}`, cannot be written by `{caller}`")]
    OwnerMismatch {
        work: WorkUid,
        owner: ConversationId,
        caller: ConversationId,
    },
    /// detached Work 禁止写入。
    #[error("work `{work}` is detached and read-only")]
    DetachedWork { work: WorkUid },
    /// 同一 Work 已存在活动顶层 Run。
    #[error("work `{work}` already has active run `{active_run}`")]
    ActiveRunConflict { work: WorkUid, active_run: String },
    /// 违反领域状态转移或权限边界。
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    /// 变更载荷本身无效。
    #[error("invalid change: {0}")]
    InvalidChange(String),
    /// 未知 schema 版本，拒绝写入。
    #[error("unsupported ledger schema version {0}")]
    UnsupportedSchema(u32),
    /// 底层持久化错误。
    #[error("storage error: {0}")]
    Storage(String),
}

/// 使用 `kiana-json` 对值进行规范序列化（禁止裸 `serde_json::to_string`）。
pub fn canonical_json_string(value: &serde_json::Value) -> String {
    let normalized = kiana_json::normalize_numbers(value.clone());
    kiana_json::stringify(&normalized)
}

/// 计算任意 `serde_json::Value` 规范序列化后的 SHA-256 摘要。
pub fn canonical_json_digest(value: &serde_json::Value) -> Digest {
    Digest::from_bytes(canonical_json_string(value).as_bytes())
}
