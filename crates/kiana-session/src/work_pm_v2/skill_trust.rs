//! 技能证据信任上下文，与 Work 准入共用同一类型。

use serde::{Deserialize, Serialize};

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

/// 由宿主从来源元数据建立的信任上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustContext {
    label: TrustLabel,
}

impl Default for TrustContext {
    fn default() -> Self {
        Self::from_host(TrustLabel::Unknown)
    }
}

impl TrustContext {
    /// 附加宿主已经判定的来源标签。
    pub const fn from_host(label: TrustLabel) -> Self {
        Self { label }
    }

    pub const fn label(&self) -> TrustLabel {
        self.label
    }

    /// 合并来源标签。没有已知来源时默认 Unknown。
    pub fn derive_label(sources: &[TrustLabel]) -> TrustLabel {
        sources.iter().copied().min().unwrap_or(TrustLabel::Unknown)
    }

    /// 派生上下文时保留上游标签作为信任上限。
    pub fn derive(&self, sources: &[TrustLabel]) -> Self {
        let label = sources
            .iter()
            .copied()
            .fold(self.label(), TrustLabel::weakest);
        Self::from_host(label)
    }

    /// 文本声明只能接受校验，不能替换宿主附加的标签。
    pub fn reject_forged_label_upgrade(
        &self,
        claimed: TrustLabel,
    ) -> Result<TrustLabel, DenyReason> {
        let label = self.label();
        if claimed > label {
            return Err(DenyReason::UntrustedSource { label });
        }
        Ok(label)
    }
}
