//! WP-D4 单机信任、审批绑定与本地 egress 授权的共享窄类型。

use serde::{Deserialize, Serialize};

use crate::subagent::work::RunId;
use crate::work_d0::{Digest, IntentRevision, WorkUid};
use crate::work_d1::AttemptKey;

/// 来源信任标签，传播时永远取最弱有效标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLabel {
    /// 顺序按“越靠前越弱”排列，便于 `min` 直接求最弱标签。
    Unknown = 0,
    Untrusted = 1,
    TrustedProject = 2,
    LocalUser = 3,
    Host = 4,
}

impl TrustLabel {
    /// 与另一来源合并，始终返回更弱的信任标签。
    pub const fn weakest(self, other: Self) -> Self {
        if (self as u8) <= (other as u8) {
            self
        } else {
            other
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::LocalUser => "local_user",
            Self::TrustedProject => "trusted_project",
            Self::Untrusted => "untrusted",
            Self::Unknown => "unknown",
        }
    }
}

/// 审批传输能力；缺少显式交互能力时一律保持 `Headless`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalTransport {
    #[default]
    Headless,
    Interactive,
}

macro_rules! digest_newtype {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Digest);

        impl $name {
            pub fn from_bytes(bytes: &[u8]) -> Self {
                Self(Digest::from_bytes(bytes))
            }
        }
    };
}

digest_newtype!(ActionDigest, "规范化动作与参数的摘要。");
digest_newtype!(ScopeDigest, "动作允许作用域的摘要。");
digest_newtype!(ProfileDigest, "执行器 profile 的行为摘要。");
digest_newtype!(AuthorityDigestV4, "权限与沙箱边界摘要。");

/// 权限规则集合的单调修订号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PolicyRevision(pub u64);

/// 单条审批记录的决定竞争序号（同一序号只允许一次终态迁移）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct DecisionSeq(pub u64);

impl DecisionSeq {
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }
}

/// 审批记录的稳定标识（UI/RPC 可见，不含令牌机密）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ApprovalId(pub String);

impl ApprovalId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("approval ID must not be empty".into());
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 绝对过期时间戳（Unix 毫秒）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Deadline(pub u64);

/// 绑定单次授权所需的九项上下文，任一项漂移均使旧令牌失效。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalBindingV3 {
    pub work: WorkUid,
    pub run: RunId,
    pub attempt: AttemptKey,
    pub action: ActionDigest,
    pub scope: ScopeDigest,
    pub profile: ProfileDigest,
    pub policy: PolicyRevision,
    pub authority: AuthorityDigestV4,
    pub intent: IntentRevision,
}

/// 宿主内部一次性审批令牌（不得泄露到 UI/RPC/审计原文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalToken {
    pub id: ApprovalId,
    pub binding: ApprovalBindingV3,
    pub decision_seq: DecisionSeq,
    pub expires_at: Deadline,
}

/// 审批卡片或控制面可提交的四类终态决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    ApproveOnce,
    Deny,
    Expire,
    Cancel,
}

/// 授权准入拒绝原因（脱敏后的稳定分类）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum DenyReason {
    PolicyDenied { message: String },
    DetachedReadOnly,
    OutOfScope { message: String },
    UntrustedSource { label: TrustLabel },
    HeadlessNoApprover,
    EgressDenied { destination: String },
    TokenExpired,
    TokenAlreadyConsumed,
    BindingDrift { field: String },
    RunInactive,
}

/// 通过全部校验并完成消费 CAS 后颁发的一次性执行许可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionPermit {
    pub permit_id: String,
    pub effect_key: String,
    pub binding: ApprovalBindingV3,
}

/// 授权入口的三态结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Deny(DenyReason),
    Ask(ApprovalId),
    Allowed(ExecutionPermit),
}
