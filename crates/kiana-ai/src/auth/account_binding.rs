//! 账号绑定策略、作用域绑定、在途请求快照与持久化文档（#578）。

use std::collections::HashSet;
use std::fmt;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::auth::accounts::{
    AccountError, AccountRecord, AccountState, AccountSummary, AuthSource, BillingAttribution,
};
use crate::auth::types::AuthType;

/// 当前账号绑定文档版本。
pub const ACCOUNT_BOOK_VERSION: u64 = 1;

fn default_version() -> u64 {
    ACCOUNT_BOOK_VERSION
}

/// 作用域绑定策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BindingPolicy {
    /// 跟随渠道默认账号。
    FollowDefault,
    /// 固定使用指定账号。
    Fixed {
        /// 账号 id。
        account_id: String,
    },
}

impl fmt::Display for BindingPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FollowDefault => f.write_str("跟随默认账号"),
            Self::Fixed { account_id } => write!(f, "固定账号 {account_id}"),
        }
    }
}

/// 一个作用域在一个渠道上的绑定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeBinding {
    /// 作用域 id（委托/会话/子任务）。
    pub scope_id: String,
    /// 渠道。
    pub provider_id: String,
    /// 绑定策略。
    pub policy: BindingPolicy,
    /// 继承来源父作用域。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_scope: Option<String>,
    /// 是否由父作用域继承而来。
    #[serde(default)]
    pub inherited: bool,
}

/// 切换固定账号时的同意方式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountSwitchConsent {
    /// 用户明确同意切到某个别名。
    ExplicitUserApproved {
        /// 目标账号别名。
        target_alias: String,
    },
    /// 没有明确同意，不能切换固定账号。
    Implicit,
}

/// 一次在途请求的不可变账号归属快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestAccountSnapshot {
    /// 请求 id。
    pub request_id: String,
    /// 发起请求的作用域。
    pub scope_id: String,
    /// 渠道。
    pub provider_id: String,
    /// 账号 id。
    pub account_id: String,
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
    /// 请求开始时的绑定策略。
    pub policy: BindingPolicy,
    /// 子任务继承来源。
    pub inherited_from: Option<String>,
    /// 账号状态。
    pub state: AccountState,
}

impl RequestAccountSnapshot {
    /// 单行展示文本。
    pub fn display_line(&self) -> String {
        let inherited = self
            .inherited_from
            .as_deref()
            .map(|parent| format!(" · 继承自 {parent}"))
            .unwrap_or_default();
        format!(
            "请求 {} · 作用域 {} · 渠道 {} · 别名 {}（{}） · 授权来源 {} · 计费归属 {}{}",
            self.request_id,
            self.scope_id,
            self.provider_id,
            self.alias,
            self.account_id,
            self.auth_source,
            self.billing_attribution,
            inherited
        )
    }
}

impl fmt::Display for RequestAccountSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_line())
    }
}

/// 作用域绑定与当前账号的展示视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeBindingView {
    /// 作用域 id。
    pub scope_id: String,
    /// 渠道。
    pub provider_id: String,
    /// 绑定策略。
    pub policy: BindingPolicy,
    /// 是否继承。
    pub inherited: bool,
    /// 继承来源。
    pub inherited_from: Option<String>,
    /// 当前账号摘要。
    pub account: AccountSummary,
}

impl ScopeBindingView {
    /// 单行展示文本。
    pub fn display_line(&self) -> String {
        let inherited = self
            .inherited_from
            .as_deref()
            .map(|parent| format!(" · 继承自父作用域 {parent}"))
            .unwrap_or_default();
        format!(
            "作用域 {} · 渠道 {} · 策略 {}{} · {}",
            self.scope_id,
            self.provider_id,
            self.policy,
            inherited,
            self.account.display_line()
        )
    }
}

impl fmt::Display for ScopeBindingView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_line())
    }
}

/// 持久化的账号绑定文档（带版本，不含原始密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountBookDocument {
    /// 文档版本。
    #[serde(default = "default_version")]
    pub version: u64,
    /// 账号元数据。
    #[serde(default)]
    pub accounts: Vec<AccountRecord>,
    /// 各渠道默认账号。
    #[serde(default)]
    pub defaults: IndexMap<String, String>,
    /// 作用域绑定。
    #[serde(default)]
    pub scopes: Vec<ScopeBinding>,
}

impl Default for AccountBookDocument {
    fn default() -> Self {
        Self {
            version: ACCOUNT_BOOK_VERSION,
            accounts: Vec::new(),
            defaults: IndexMap::new(),
            scopes: Vec::new(),
        }
    }
}

impl AccountBookDocument {
    /// 新建空文档。
    pub fn new() -> Self {
        Self::default()
    }

    /// 校验版本、重复项和引用完整性。
    pub fn validate(&self) -> Result<(), AccountError> {
        if self.version != ACCOUNT_BOOK_VERSION {
            return Err(AccountError::UnsupportedVersion(self.version));
        }
        let mut ids = HashSet::new();
        let mut aliases = HashSet::new();
        for account in &self.accounts {
            if account.account_id.is_empty() {
                return Err(AccountError::InvalidDocument("账号 id 为空".into()));
            }
            if !ids.insert(account.account_id.as_str()) {
                return Err(AccountError::InvalidDocument(format!(
                    "账号 id 重复：{}",
                    account.account_id
                )));
            }
            if !aliases.insert((account.provider_id.as_str(), account.alias.as_str())) {
                return Err(AccountError::DuplicateAlias {
                    provider_id: account.provider_id.clone(),
                    alias: account.alias.clone(),
                });
            }
        }
        for (provider_id, account_id) in &self.defaults {
            if !self.accounts.iter().any(|account| {
                &account.account_id == account_id && &account.provider_id == provider_id
            }) {
                return Err(AccountError::UnknownAccount {
                    provider_id: provider_id.clone(),
                    account_id: account_id.clone(),
                });
            }
        }
        let mut scope_keys = HashSet::new();
        for binding in &self.scopes {
            if !scope_keys.insert((binding.scope_id.as_str(), binding.provider_id.as_str())) {
                return Err(AccountError::InvalidDocument(format!(
                    "作用域 {} 在渠道 {} 上重复绑定",
                    binding.scope_id, binding.provider_id
                )));
            }
            if let BindingPolicy::Fixed { account_id } = &binding.policy {
                if !self.accounts.iter().any(|account| {
                    &account.account_id == account_id && account.provider_id == binding.provider_id
                }) {
                    return Err(AccountError::UnknownAccount {
                        provider_id: binding.provider_id.clone(),
                        account_id: account_id.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// 序列化为带缩进的 JSON（使用 `kiana-json` 保持 JS 兼容）。
    pub fn to_json_string(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        kiana_json::js_object::stringify_pretty(&value, 2)
    }

    /// 从 JSON 文本解析并校验。
    pub fn from_json_str(text: &str) -> Result<Self, AccountError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let value = kiana_json::js_parse::parse(text)
            .map_err(|error| AccountError::InvalidDocument(error.message))?;
        let document: Self = serde_json::from_value(value)
            .map_err(|error| AccountError::InvalidDocument(error.to_string()))?;
        document.validate()?;
        Ok(document)
    }
}
