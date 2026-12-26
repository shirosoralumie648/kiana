//! 同一渠道的多账号身份、摘要与错误（#578）。
//!
//! 这一层不保存原始凭据，只保存可展示的账号元数据；凭据仍由
//! [`crate::auth::types::CredentialStore`] 管理。账号身份由渠道、别名和登记时的稳定信息生成，
//! 刷新令牌不会改变身份。

use std::fmt;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::types::{AuthError, AuthType, Credential};

/// 账号状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    /// 可以继续使用。
    #[default]
    Active,
    /// 凭据已失效；受影响的步骤必须暂停。
    Invalid,
}

/// 实际采用的授权来源。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthSource {
    /// 无法确定来源。
    #[default]
    Unknown,
    /// 已保存凭据。
    StoredCredential {
        /// 凭据类型。
        credential_type: AuthType,
    },
    /// 环境变量。
    Environment {
        /// 变量名。
        variable: String,
    },
    /// 转发服务。
    ForwardingService {
        /// 服务名。
        name: String,
    },
}

impl AuthSource {
    /// 已保存凭据来源。
    pub fn stored(credential_type: AuthType) -> Self {
        Self::StoredCredential { credential_type }
    }
}

impl fmt::Display for AuthSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("未知"),
            Self::StoredCredential { credential_type } => {
                write!(f, "已保存凭据（{credential_type}）")
            }
            Self::Environment { variable } => write!(f, "环境变量 {variable}"),
            Self::ForwardingService { name } => write!(f, "转发服务 {name}"),
        }
    }
}

/// 上游请求走哪条路由。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpstreamRoute {
    /// 直连模型服务。
    #[default]
    Direct,
    /// 经过转发服务，最终账号通常不可见。
    ForwardingService {
        /// 转发服务名。
        name: String,
    },
    /// 路由未知。
    Unknown,
}

/// 无法核实计费归属的原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BillingUnknownReason {
    /// 经过转发服务，看不到最终账号。
    ForwardingService {
        /// 转发服务名。
        name: String,
    },
    /// 上游没有返回账号信息。
    NotReported,
    /// 直连但本地没有可核实的账号证据。
    NoAccountEvidence,
}

/// 上游计费归属。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BillingAttribution {
    /// 可以确认账号。
    Known {
        /// 账号 id。
        account_id: String,
        /// 账号别名。
        alias: String,
    },
    /// 无法核实，必须明确显示“未知”。
    Unknown {
        /// 原因。
        reason: BillingUnknownReason,
    },
}

impl BillingAttribution {
    /// 根据账号记录推导计费归属。
    pub fn for_account(account: &AccountRecord) -> Self {
        match &account.upstream_route {
            UpstreamRoute::Direct => {
                if account.email.is_some() || account.stable_evidence.is_some() {
                    Self::Known {
                        account_id: account.account_id.clone(),
                        alias: account.alias.clone(),
                    }
                } else {
                    Self::Unknown {
                        reason: BillingUnknownReason::NoAccountEvidence,
                    }
                }
            }
            UpstreamRoute::ForwardingService { name } => Self::Unknown {
                reason: BillingUnknownReason::ForwardingService { name: name.clone() },
            },
            UpstreamRoute::Unknown => Self::Unknown {
                reason: BillingUnknownReason::NotReported,
            },
        }
    }

    /// 是否已核实。
    pub fn is_known(&self) -> bool {
        matches!(self, Self::Known { .. })
    }
}

impl fmt::Display for BillingAttribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Known { account_id, alias } => write!(f, "账号 {alias}（{account_id}）"),
            Self::Unknown { reason } => match reason {
                BillingUnknownReason::ForwardingService { name } => {
                    write!(f, "未知（转发服务 {name} 不返回最终账号）")
                }
                BillingUnknownReason::NotReported => f.write_str("未知（上游未报告）"),
                BillingUnknownReason::NoAccountEvidence => {
                    f.write_str("未知（没有可核实的账号信息）")
                }
            },
        }
    }
}

/// 账号错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountError {
    /// 别名为空。
    EmptyAlias,
    /// 别名过长。
    AliasTooLong(usize),
    /// 别名含控制字符。
    AliasHasControlChars,
    /// 同一渠道下别名重复。
    DuplicateAlias {
        /// 渠道。
        provider_id: String,
        /// 别名。
        alias: String,
    },
    /// 找不到账号。
    UnknownAccount {
        /// 渠道。
        provider_id: String,
        /// 账号 id。
        account_id: String,
    },
    /// 找不到作用域绑定。
    UnknownScope(String),
    /// 作用域已经绑定。
    ScopeAlreadyBound(String),
    /// 该渠道没有默认账号。
    DefaultAccountMissing(String),
    /// 切换固定账号需要明确同意。
    ExplicitConsentRequired {
        /// 原账号。
        from: Option<String>,
        /// 目标账号。
        to: String,
    },
    /// 凭据缺失。
    CredentialMissing {
        /// 账号 id。
        account_id: String,
    },
    /// 受影响的步骤已暂停。
    Paused {
        /// 账号 id。
        account_id: String,
        /// 别名。
        alias: String,
        /// 暂停原因。
        reason: String,
    },
    /// 持久化文档版本不受支持。
    UnsupportedVersion(u64),
    /// 持久化文档内容无效。
    InvalidDocument(String),
    /// 底层凭据存储失败。
    Store(String),
}

impl AccountError {
    /// 是否是暂停类错误。
    pub fn is_paused(&self) -> bool {
        matches!(self, Self::Paused { .. })
    }

    /// 转成 `AuthError`，保留暂停错误名，避免调用方静默回退。
    pub fn into_auth_error(self) -> AuthError {
        let name = if self.is_paused() {
            "AccountPaused"
        } else {
            "AccountError"
        };
        AuthError::with_name(name, self.to_string())
    }
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyAlias => f.write_str("账号别名不能为空"),
            Self::AliasTooLong(max) => write!(f, "账号别名过长（最多 {max} 个字符）"),
            Self::AliasHasControlChars => f.write_str("账号别名不能包含控制字符"),
            Self::DuplicateAlias { provider_id, alias } => {
                write!(f, "渠道 {provider_id} 下已存在别名 {alias}")
            }
            Self::UnknownAccount {
                provider_id,
                account_id,
            } => write!(f, "渠道 {provider_id} 下找不到账号 {account_id}"),
            Self::UnknownScope(scope) => write!(f, "找不到作用域 {scope}"),
            Self::ScopeAlreadyBound(scope) => write!(f, "作用域 {scope} 已经绑定"),
            Self::DefaultAccountMissing(provider) => {
                write!(f, "渠道 {provider} 没有默认账号")
            }
            Self::ExplicitConsentRequired { from, to } => write!(
                f,
                "从固定账号 {} 切到 {to} 需要明确同意并指定目标别名",
                from.as_deref().unwrap_or("未绑定")
            ),
            Self::CredentialMissing { account_id } => {
                write!(f, "账号 {account_id} 的凭据不存在")
            }
            Self::Paused {
                account_id,
                alias,
                reason,
            } => write!(f, "账号 {alias}（{account_id}）已暂停：{reason}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "不支持的账号绑定文档版本 {version}")
            }
            Self::InvalidDocument(message) => write!(f, "账号绑定文档无效：{message}"),
            Self::Store(message) => write!(f, "凭据存储失败：{message}"),
        }
    }
}

impl std::error::Error for AccountError {}

impl From<AccountError> for AuthError {
    fn from(error: AccountError) -> Self {
        error.into_auth_error()
    }
}

pub(crate) fn extra_string(
    extra: &IndexMap<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    for key in keys {
        if let Some(text) = extra.get(*key).and_then(serde_json::Value::as_str) {
            if !text.trim().is_empty() {
                return Some(text.trim().to_string());
            }
        }
    }
    None
}

pub(crate) fn stable_evidence_for_credential(credential: &Credential) -> Option<String> {
    let extra = match credential {
        Credential::OAuth(oauth) => &oauth.extra,
        Credential::ApiKey(api_key) => &api_key.extra,
    };
    extra_string(
        extra,
        &[
            "accountId",
            "account_id",
            "subject",
            "sub",
            "email",
            "login",
            "user",
        ],
    )
}

pub(crate) fn email_from_credential(credential: &Credential) -> Option<String> {
    let extra = match credential {
        Credential::OAuth(oauth) => &oauth.extra,
        Credential::ApiKey(api_key) => &api_key.extra,
    };
    extra_string(extra, &["email", "accountEmail", "account_email"])
}

/// 由渠道、别名、邮箱和稳定信息推导账号 id。
pub fn derive_account_id(
    provider_id: &str,
    alias: &str,
    email: Option<&str>,
    stable_evidence: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(provider_id.as_bytes());
    hasher.update([0]);
    hasher.update(alias.as_bytes());
    hasher.update([0]);
    hasher.update(email.unwrap_or("").as_bytes());
    hasher.update([0]);
    hasher.update(stable_evidence.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    format!("acct_{}", hex::encode(&digest[..8]))
}

/// 账号元数据（不含密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    /// 稳定账号 id。
    pub account_id: String,
    /// 渠道。
    pub provider_id: String,
    /// 可辨认别名。
    pub alias: String,
    /// 显示邮箱。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// 凭据类型。
    pub auth_type: AuthType,
    /// 授权来源。
    pub auth_source: AuthSource,
    /// 上游路由。
    #[serde(default)]
    pub upstream_route: UpstreamRoute,
    /// 登记时的稳定证据（不含密钥）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_evidence: Option<String>,
    /// 状态。
    #[serde(default)]
    pub state: AccountState,
    /// 失效原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
}

/// 账号摘要，可直接用于界面和日志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    /// 稳定账号 id。
    pub account_id: String,
    /// 渠道。
    pub provider_id: String,
    /// 别名。
    pub alias: String,
    /// 邮箱。
    pub email: Option<String>,
    /// 凭据类型。
    pub auth_type: AuthType,
    /// 授权来源。
    pub auth_source: AuthSource,
    /// 计费归属。
    pub billing_attribution: BillingAttribution,
    /// 状态。
    pub state: AccountState,
    /// 失效原因。
    pub state_reason: Option<String>,
}

impl AccountSummary {
    /// 单行展示文本。
    pub fn display_line(&self) -> String {
        let email = self
            .email
            .as_deref()
            .map(|value| format!(" · 邮箱 {value}"))
            .unwrap_or_default();
        let state = match self.state {
            AccountState::Active => "正常".to_string(),
            AccountState::Invalid => format!(
                "已失效（{}）",
                self.state_reason.as_deref().unwrap_or("原因未知")
            ),
        };
        format!(
            "别名 {}（{}） · 渠道 {}{} · 授权来源 {} · 计费归属 {} · 状态 {}",
            self.alias,
            self.account_id,
            self.provider_id,
            email,
            self.auth_source,
            self.billing_attribution,
            state
        )
    }
}

impl fmt::Display for AccountSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_line())
    }
}

/// 注册账号所需的输入。
#[derive(Debug, Clone)]
pub struct AccountRegistration {
    /// 渠道。
    pub provider_id: String,
    /// 别名。
    pub alias: String,
    /// 显示邮箱。
    pub email: Option<String>,
    /// 初始凭据。
    pub credential: Credential,
    /// 授权来源；缺省为已保存凭据。
    pub auth_source: Option<AuthSource>,
    /// 上游路由。
    pub upstream_route: UpstreamRoute,
}

impl AccountRegistration {
    /// 用已保存凭据登记账号。
    pub fn stored(
        provider_id: impl Into<String>,
        alias: impl Into<String>,
        credential: Credential,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            alias: alias.into(),
            email: None,
            credential,
            auth_source: None,
            upstream_route: UpstreamRoute::Direct,
        }
    }

    /// 设置显示邮箱。
    pub fn with_email(mut self, email: impl Into<String>) -> Self {
        self.email = Some(email.into());
        self
    }

    /// 设置授权来源。
    pub fn with_auth_source(mut self, source: AuthSource) -> Self {
        self.auth_source = Some(source);
        self
    }

    /// 设置上游路由。
    pub fn with_upstream_route(mut self, route: UpstreamRoute) -> Self {
        self.upstream_route = route;
        self
    }
}
