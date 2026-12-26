//! 账号注册表：元数据、默认账号与脱敏器（#578）。

use indexmap::IndexMap;

use crate::auth::account_redact::SecretRedactor;
use crate::auth::accounts::{
    AccountError, AccountRecord, AccountRegistration, AccountState, AccountSummary, AuthSource,
    BillingAttribution, derive_account_id, email_from_credential, stable_evidence_for_credential,
};
use crate::auth::types::Credential;

/// 账号注册表：元数据、默认账号与脱敏器。
#[derive(Debug, Clone, Default)]
pub struct AccountRegistry {
    accounts: IndexMap<String, AccountRecord>,
    defaults: IndexMap<String, String>,
    redactor: SecretRedactor,
}

impl AccountRegistry {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 脱敏器。
    pub fn redactor(&self) -> &SecretRedactor {
        &self.redactor
    }

    /// 登记一条凭据的密钥值用于脱敏。
    pub fn add_credential_secrets(&self, credential: &Credential) {
        self.redactor.add_credential(credential);
    }

    /// 脱敏文本。
    pub fn redact_text(&self, text: &str) -> String {
        self.redactor.redact_text(text)
    }

    /// 脱敏检查点。
    pub fn redact_checkpoint(&self, value: &serde_json::Value) -> serde_json::Value {
        self.redactor.redact_checkpoint(value)
    }

    /// 按账号 id 查找。
    pub fn account(&self, account_id: &str) -> Option<&AccountRecord> {
        self.accounts.get(account_id)
    }

    /// 全部账号。
    pub fn accounts(&self) -> impl Iterator<Item = &AccountRecord> {
        self.accounts.values()
    }

    /// 某渠道的全部账号。
    pub fn accounts_for_provider(&self, provider_id: &str) -> Vec<&AccountRecord> {
        self.accounts
            .values()
            .filter(|account| account.provider_id == provider_id)
            .collect()
    }

    /// 移除账号元数据（注册回滚用）。
    pub fn remove_account(&mut self, account_id: &str) -> Option<AccountRecord> {
        let removed = self.accounts.shift_remove(account_id);
        if let Some(record) = &removed {
            if self.defaults.get(&record.provider_id).map(String::as_str) == Some(account_id) {
                self.defaults.shift_remove(&record.provider_id);
            }
        }
        removed
    }

    /// 某渠道的默认账号 id。
    pub fn default_account_id(&self, provider_id: &str) -> Option<&str> {
        self.defaults.get(provider_id).map(String::as_str)
    }

    /// 全部默认账号。
    pub fn defaults(&self) -> &IndexMap<String, String> {
        &self.defaults
    }

    /// 登记账号元数据；调用方负责把凭据写入存储。
    pub fn insert_account(
        &mut self,
        registration: AccountRegistration,
    ) -> Result<AccountRecord, AccountError> {
        let alias = validate_alias(&registration.alias)?;
        if self.accounts.values().any(|account| {
            account.provider_id == registration.provider_id && account.alias == alias
        }) {
            return Err(AccountError::DuplicateAlias {
                provider_id: registration.provider_id,
                alias,
            });
        }
        let stable_evidence = stable_evidence_for_credential(&registration.credential);
        let email = registration
            .email
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string())
            .or_else(|| email_from_credential(&registration.credential));
        let account_id = derive_account_id(
            &registration.provider_id,
            &alias,
            email.as_deref(),
            stable_evidence.as_deref(),
        );
        let auth_type = registration.credential.type_();
        let auth_source = registration
            .auth_source
            .unwrap_or_else(|| AuthSource::stored(auth_type));
        self.redactor.add_credential(&registration.credential);
        let record = AccountRecord {
            account_id: account_id.clone(),
            provider_id: registration.provider_id,
            alias,
            email,
            auth_type,
            auth_source,
            upstream_route: registration.upstream_route,
            stable_evidence,
            state: AccountState::Active,
            state_reason: None,
        };
        self.accounts.insert(account_id, record.clone());
        Ok(record)
    }

    /// 导入已持久化的账号记录（不接收密钥）。
    pub fn restore_account(&mut self, record: AccountRecord) -> Result<(), AccountError> {
        let alias = validate_alias(&record.alias)?;
        if record.account_id.is_empty() {
            return Err(AccountError::InvalidDocument("账号 id 为空".into()));
        }
        if self.accounts.contains_key(&record.account_id) {
            return Err(AccountError::InvalidDocument(format!(
                "账号 id 重复：{}",
                record.account_id
            )));
        }
        if self
            .accounts
            .values()
            .any(|existing| existing.provider_id == record.provider_id && existing.alias == alias)
        {
            return Err(AccountError::DuplicateAlias {
                provider_id: record.provider_id,
                alias,
            });
        }
        let mut restored = record;
        restored.alias = alias;
        if restored.state == AccountState::Active {
            restored.state_reason = None;
        }
        self.accounts.insert(restored.account_id.clone(), restored);
        Ok(())
    }

    /// 设置渠道默认账号；不会修改任何已有绑定或在途请求。
    pub fn set_default(&mut self, provider_id: &str, account_id: &str) -> Result<(), AccountError> {
        self.accounts
            .get(account_id)
            .filter(|account| account.provider_id == provider_id)
            .ok_or_else(|| AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            })?;
        self.defaults
            .insert(provider_id.to_string(), account_id.to_string());
        Ok(())
    }

    /// 标记账号凭据失效。
    pub fn invalidate(
        &mut self,
        provider_id: &str,
        account_id: &str,
        reason: &str,
    ) -> Result<(), AccountError> {
        let reason = self.redactor.redact_text(reason);
        let account = self
            .accounts
            .get_mut(account_id)
            .filter(|account| account.provider_id == provider_id)
            .ok_or_else(|| AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            })?;
        account.state = AccountState::Invalid;
        account.state_reason = Some(reason);
        Ok(())
    }

    /// 记录刷新后的凭据元数据；账号 id、别名和邮箱保持不变。
    pub fn refresh_account(
        &mut self,
        provider_id: &str,
        account_id: &str,
        credential: &Credential,
    ) -> Result<AccountRecord, AccountError> {
        self.redactor.add_credential(credential);
        let auth_type = credential.type_();
        let account = self
            .accounts
            .get_mut(account_id)
            .filter(|account| account.provider_id == provider_id)
            .ok_or_else(|| AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            })?;
        account.auth_type = auth_type;
        account.auth_source = match &account.auth_source {
            AuthSource::StoredCredential { .. } | AuthSource::Unknown => {
                AuthSource::stored(auth_type)
            }
            other => other.clone(),
        };
        if account.stable_evidence.is_none() {
            account.stable_evidence = stable_evidence_for_credential(credential);
        }
        if account.email.is_none() {
            account.email = email_from_credential(credential);
        }
        account.state = AccountState::Active;
        account.state_reason = None;
        Ok(account.clone())
    }

    /// 构造摘要。
    pub fn summary(&self, account: &AccountRecord) -> AccountSummary {
        AccountSummary {
            account_id: account.account_id.clone(),
            provider_id: account.provider_id.clone(),
            alias: account.alias.clone(),
            email: account.email.clone(),
            auth_type: account.auth_type,
            auth_source: account.auth_source.clone(),
            billing_attribution: BillingAttribution::for_account(account),
            state: account.state,
            state_reason: account.state_reason.clone(),
        }
    }
}

fn validate_alias(alias: &str) -> Result<String, AccountError> {
    let trimmed = alias.trim();
    if trimmed.is_empty() {
        return Err(AccountError::EmptyAlias);
    }
    if trimmed.chars().count() > 64 {
        return Err(AccountError::AliasTooLong(64));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AccountError::AliasHasControlChars);
    }
    Ok(trimmed.to_string())
}
