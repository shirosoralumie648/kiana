//! 账号绑定运行时：注册、绑定、切换、在途请求快照与持久化导出（#578）。

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use indexmap::IndexMap;

use crate::auth::account_binding::{
    AccountBookDocument, AccountSwitchConsent, BindingPolicy, RequestAccountSnapshot, ScopeBinding,
    ScopeBindingView,
};
use crate::auth::account_registry::AccountRegistry;
use crate::auth::accounts::{
    AccountError, AccountRecord, AccountRegistration, AccountState, AccountSummary,
};
use crate::auth::types::{
    AuthOperationOptions, Credential, CredentialModifyFn, CredentialModifyFuture, CredentialStore,
};

/// 账号凭据在底层存储中的键前缀。
const ACCOUNT_KEY_PREFIX: &str = "account::";

/// 取互斥锁；中毒时取回内部值继续。
pub(crate) fn lock_runtime<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 账号凭据在底层存储中的复合键。
pub fn account_credential_key(provider_id: &str, account_id: &str) -> String {
    format!("{ACCOUNT_KEY_PREFIX}{provider_id}::{account_id}")
}

/// 判断某个键是否是账号复合键。
pub fn is_account_credential_key(key: &str) -> bool {
    key.starts_with(ACCOUNT_KEY_PREFIX)
}

fn write_credential_callback(credential: Credential) -> CredentialModifyFn {
    Box::new(
        move |_current: Option<Credential>| -> CredentialModifyFuture {
            Box::pin(async move { Ok(Some(credential)) })
        },
    )
}

/// 多账号绑定运行时。
pub struct AccountBindingRuntime {
    store: Arc<dyn CredentialStore>,
    registry: AccountRegistry,
    scopes: IndexMap<String, IndexMap<String, ScopeBinding>>,
    in_flight: IndexMap<String, RequestAccountSnapshot>,
    next_request_seq: u64,
}

impl fmt::Debug for AccountBindingRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountBindingRuntime")
            .field("accounts", &self.registry.accounts().count())
            .field("defaults", &self.registry.defaults().len())
            .field("scope_count", &self.scopes.len())
            .field("in_flight", &self.in_flight.len())
            .finish()
    }
}

impl AccountBindingRuntime {
    /// 用底层凭据存储新建空运行时。
    pub fn new(store: Arc<dyn CredentialStore>) -> Self {
        Self {
            store,
            registry: AccountRegistry::new(),
            scopes: IndexMap::new(),
            in_flight: IndexMap::new(),
            next_request_seq: 0,
        }
    }

    /// 从持久化文档恢复运行时；不包含原始密钥。
    pub fn from_document(
        store: Arc<dyn CredentialStore>,
        document: AccountBookDocument,
    ) -> Result<Self, AccountError> {
        let mut runtime = Self::new(store);
        runtime.load_document(document)?;
        Ok(runtime)
    }

    /// 底层凭据存储。
    pub fn store(&self) -> &Arc<dyn CredentialStore> {
        &self.store
    }

    /// 账号注册表。
    pub fn registry(&self) -> &AccountRegistry {
        &self.registry
    }

    /// 注册新账号并把凭据写入底层存储。
    pub async fn register_account(
        &mut self,
        registration: AccountRegistration,
    ) -> Result<AccountSummary, AccountError> {
        let provider_id = registration.provider_id.clone();
        let credential = registration.credential.clone();
        let record = self.registry.insert_account(registration)?;
        let key = account_credential_key(&provider_id, &record.account_id);
        let store = Arc::clone(&self.store);
        let result = store
            .modify(
                &key,
                write_credential_callback(credential),
                AuthOperationOptions::default(),
            )
            .await;
        match result {
            Ok(_) => Ok(self.registry.summary(&record)),
            Err(error) => {
                self.registry.remove_account(&record.account_id);
                Err(AccountError::Store(error.to_string()))
            }
        }
    }

    /// 刷新账号凭据；账号 id、别名和邮箱保持不变。
    pub async fn refresh_credential(
        &mut self,
        provider_id: &str,
        account_id: &str,
        credential: Credential,
    ) -> Result<AccountSummary, AccountError> {
        if self
            .registry
            .account(account_id)
            .filter(|account| account.provider_id == provider_id)
            .is_none()
        {
            return Err(AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            });
        }
        let key = account_credential_key(provider_id, account_id);
        let store = Arc::clone(&self.store);
        store
            .modify(
                &key,
                write_credential_callback(credential.clone()),
                AuthOperationOptions::default(),
            )
            .await
            .map_err(|error| AccountError::Store(error.to_string()))?;
        let record = self
            .registry
            .refresh_account(provider_id, account_id, &credential)?;
        Ok(self.registry.summary(&record))
    }

    /// 记录底层存储刷新后的凭据元数据；不写存储，不改变账号身份。
    pub fn note_refreshed_credential(
        &mut self,
        provider_id: &str,
        account_id: &str,
        credential: &Credential,
    ) {
        let _ = self
            .registry
            .refresh_account(provider_id, account_id, credential);
    }

    /// 标记账号凭据失效；受影响的后续请求会暂停。
    pub fn invalidate_account(
        &mut self,
        provider_id: &str,
        account_id: &str,
        reason: &str,
    ) -> Result<AccountSummary, AccountError> {
        self.registry.invalidate(provider_id, account_id, reason)?;
        let account = self
            .registry
            .account(account_id)
            .ok_or_else(|| AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            })?
            .clone();
        Ok(self.registry.summary(&account))
    }

    /// 修改渠道默认账号；不修改已有绑定和在途请求。
    pub fn set_default_account(
        &mut self,
        provider_id: &str,
        account_id: &str,
    ) -> Result<(), AccountError> {
        self.registry.set_default(provider_id, account_id)
    }

    /// 初次绑定作用域；已有绑定时只允许幂等或从跟随默认改为固定。
    pub fn bind_scope(
        &mut self,
        scope_id: &str,
        provider_id: &str,
        policy: BindingPolicy,
    ) -> Result<ScopeBindingView, AccountError> {
        self.validate_policy(provider_id, &policy)?;
        if let Some(existing) = self.binding(scope_id, provider_id) {
            if existing.policy == policy {
                return self.scope_summary(scope_id, provider_id);
            }
            match (&existing.policy, &policy) {
                (BindingPolicy::FollowDefault, BindingPolicy::Fixed { .. }) => {}
                (BindingPolicy::Fixed { account_id }, _) => {
                    let to = match &policy {
                        BindingPolicy::Fixed { account_id: next } => next.clone(),
                        BindingPolicy::FollowDefault => account_id.clone(),
                    };
                    return Err(AccountError::ExplicitConsentRequired {
                        from: Some(account_id.clone()),
                        to,
                    });
                }
                _ => {
                    return Err(AccountError::ExplicitConsentRequired {
                        from: None,
                        to: policy.to_string(),
                    });
                }
            }
        }
        let binding = ScopeBinding {
            scope_id: scope_id.to_string(),
            provider_id: provider_id.to_string(),
            policy,
            parent_scope: None,
            inherited: false,
        };
        self.insert_binding(binding);
        self.scope_summary(scope_id, provider_id)
    }

    /// 绑定作用域跟随渠道默认账号。
    pub fn bind_scope_follow_default(
        &mut self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<ScopeBindingView, AccountError> {
        if let Some(existing) = self.binding(scope_id, provider_id) {
            if existing.policy != BindingPolicy::FollowDefault {
                let from = match &existing.policy {
                    BindingPolicy::Fixed { account_id } => Some(account_id.clone()),
                    BindingPolicy::FollowDefault => None,
                };
                return Err(AccountError::ExplicitConsentRequired {
                    from,
                    to: "默认账号".to_string(),
                });
            }
        }
        let binding = ScopeBinding {
            scope_id: scope_id.to_string(),
            provider_id: provider_id.to_string(),
            policy: BindingPolicy::FollowDefault,
            parent_scope: None,
            inherited: false,
        };
        self.insert_binding(binding);
        self.scope_summary(scope_id, provider_id)
    }

    /// 显式同意后把作用域后续请求切到目标账号；不影响在途请求和子任务。
    pub fn switch_scope_account(
        &mut self,
        scope_id: &str,
        provider_id: &str,
        target_account_id: &str,
        consent: AccountSwitchConsent,
    ) -> Result<ScopeBindingView, AccountError> {
        let target = self.require_account(provider_id, target_account_id)?;
        let existing = self
            .binding(scope_id, provider_id)
            .ok_or_else(|| AccountError::UnknownScope(scope_id.to_string()))?
            .clone();
        if existing.policy
            == (BindingPolicy::Fixed {
                account_id: target_account_id.to_string(),
            })
        {
            return self.scope_summary(scope_id, provider_id);
        }
        let from = match &existing.policy {
            BindingPolicy::Fixed { account_id } => Some(account_id.clone()),
            BindingPolicy::FollowDefault => self
                .registry
                .default_account_id(provider_id)
                .map(str::to_string),
        };
        let approved = matches!(
            &consent,
            AccountSwitchConsent::ExplicitUserApproved { target_alias }
                if target_alias.trim() == target.alias
        );
        if !approved {
            return Err(AccountError::ExplicitConsentRequired {
                from,
                to: target_account_id.to_string(),
            });
        }
        let binding = ScopeBinding {
            scope_id: scope_id.to_string(),
            provider_id: provider_id.to_string(),
            policy: BindingPolicy::Fixed {
                account_id: target_account_id.to_string(),
            },
            parent_scope: existing.parent_scope,
            inherited: existing.inherited,
        };
        self.insert_binding(binding);
        self.scope_summary(scope_id, provider_id)
    }

    /// 为子作用域建立固定继承绑定：继承父作用域当前的生效账号。
    pub fn bind_child_scope(
        &mut self,
        parent_scope: &str,
        child_scope: &str,
        provider_id: &str,
    ) -> Result<ScopeBindingView, AccountError> {
        if self.binding(child_scope, provider_id).is_some() {
            return Err(AccountError::ScopeAlreadyBound(child_scope.to_string()));
        }
        let account_id = self.effective_account_id(parent_scope, provider_id)?;
        self.require_account(provider_id, &account_id)?;
        let binding = ScopeBinding {
            scope_id: child_scope.to_string(),
            provider_id: provider_id.to_string(),
            policy: BindingPolicy::Fixed { account_id },
            parent_scope: Some(parent_scope.to_string()),
            inherited: true,
        };
        self.insert_binding(binding);
        self.scope_summary(child_scope, provider_id)
    }

    /// 作用域在某渠道上当前生效的账号 id（不检查失效状态）。
    pub fn effective_account_id(
        &self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<String, AccountError> {
        if let Some(binding) = self.binding(scope_id, provider_id) {
            if let BindingPolicy::Fixed { account_id } = &binding.policy {
                self.require_account(provider_id, account_id)?;
                return Ok(account_id.clone());
            }
        }
        self.registry
            .default_account_id(provider_id)
            .map(str::to_string)
            .ok_or_else(|| AccountError::DefaultAccountMissing(provider_id.to_string()))
    }

    /// 解析作用域请求使用的账号；失效时返回暂停错误，绝不回退到别的账号。
    pub fn resolve_account_for_scope(
        &self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<AccountRecord, AccountError> {
        let account_id = self.effective_account_id(scope_id, provider_id)?;
        let account = self.require_account(provider_id, &account_id)?;
        if account.state == AccountState::Invalid {
            return Err(AccountError::Paused {
                account_id: account.account_id.clone(),
                alias: account.alias.clone(),
                reason: account
                    .state_reason
                    .clone()
                    .unwrap_or_else(|| "凭据已失效".to_string()),
            });
        }
        Ok(account.clone())
    }

    /// 解析底层存储读取键；没有任何账号配置时返回原渠道键以保持旧行为。
    pub fn resolve_read_key(
        &self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<String, AccountError> {
        let has_accounts = !self.registry.accounts_for_provider(provider_id).is_empty()
            || self.registry.default_account_id(provider_id).is_some();
        if !has_accounts && self.binding(scope_id, provider_id).is_none() {
            return Ok(provider_id.to_string());
        }
        let account = self.resolve_account_for_scope(scope_id, provider_id)?;
        Ok(account_credential_key(provider_id, &account.account_id))
    }

    /// 作用域绑定与当前账号的展示视图。
    pub fn scope_summary(
        &self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<ScopeBindingView, AccountError> {
        let binding = self.binding(scope_id, provider_id);
        let policy = binding
            .map(|binding| binding.policy.clone())
            .unwrap_or(BindingPolicy::FollowDefault);
        let account_id = self.effective_account_id(scope_id, provider_id)?;
        let account = self.require_account(provider_id, &account_id)?;
        Ok(ScopeBindingView {
            scope_id: scope_id.to_string(),
            provider_id: provider_id.to_string(),
            policy,
            inherited: binding.map(|binding| binding.inherited).unwrap_or(false),
            inherited_from: binding.and_then(|binding| binding.parent_scope.clone()),
            account: self.registry.summary(&account),
        })
    }

    /// 账号摘要。
    pub fn account_summary(
        &self,
        provider_id: &str,
        account_id: &str,
    ) -> Result<AccountSummary, AccountError> {
        let account = self.require_account(provider_id, account_id)?;
        Ok(self.registry.summary(&account))
    }

    /// 读取账号凭据（仅内部使用，不进入日志）。
    pub async fn credential_for_account(
        &self,
        provider_id: &str,
        account_id: &str,
    ) -> Result<Credential, AccountError> {
        self.require_account(provider_id, account_id)?;
        let key = account_credential_key(provider_id, account_id);
        let credential = self
            .store
            .read(&key, AuthOperationOptions::default())
            .await
            .map_err(|error| AccountError::Store(error.to_string()))?
            .ok_or_else(|| AccountError::CredentialMissing {
                account_id: account_id.to_string(),
            })?;
        self.registry.add_credential_secrets(&credential);
        Ok(credential)
    }

    /// 开始一次在途请求并固定其账号归属。
    pub async fn begin_request(
        &mut self,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<RequestAccountSnapshot, AccountError> {
        let account = self.resolve_account_for_scope(scope_id, provider_id)?;
        let key = account_credential_key(provider_id, &account.account_id);
        let store = Arc::clone(&self.store);
        let credential = store
            .read(&key, AuthOperationOptions::default())
            .await
            .map_err(|error| AccountError::Store(error.to_string()))?;
        let Some(credential) = credential else {
            return Err(AccountError::Paused {
                account_id: account.account_id.clone(),
                alias: account.alias.clone(),
                reason: "凭据不存在，步骤已暂停".to_string(),
            });
        };
        self.registry.add_credential_secrets(&credential);
        let binding = self.binding(scope_id, provider_id);
        let policy = binding
            .map(|binding| binding.policy.clone())
            .unwrap_or(BindingPolicy::FollowDefault);
        let inherited_from = binding.and_then(|binding| binding.parent_scope.clone());
        let summary = self.registry.summary(&account);
        self.next_request_seq += 1;
        let snapshot = RequestAccountSnapshot {
            request_id: format!("req_{}", self.next_request_seq),
            scope_id: scope_id.to_string(),
            provider_id: provider_id.to_string(),
            account_id: summary.account_id,
            alias: summary.alias,
            email: summary.email,
            auth_type: summary.auth_type,
            auth_source: summary.auth_source,
            billing_attribution: summary.billing_attribution,
            policy,
            inherited_from,
            state: summary.state,
        };
        self.in_flight
            .insert(snapshot.request_id.clone(), snapshot.clone());
        Ok(snapshot)
    }

    /// 查看某个在途请求的归属快照。
    pub fn request_snapshot(&self, request_id: &str) -> Option<&RequestAccountSnapshot> {
        self.in_flight.get(request_id)
    }

    /// 结束在途请求并返回其归属快照。
    pub fn finish_request(&mut self, request_id: &str) -> Option<RequestAccountSnapshot> {
        self.in_flight.shift_remove(request_id)
    }

    /// 当前在途请求数量。
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    /// 导出持久化文档（不含原始密钥）。
    pub fn export_document(&self) -> AccountBookDocument {
        let mut scopes = Vec::new();
        for provider_map in self.scopes.values() {
            scopes.extend(provider_map.values().cloned());
        }
        AccountBookDocument {
            version: crate::auth::account_binding::ACCOUNT_BOOK_VERSION,
            accounts: self.registry.accounts().cloned().collect(),
            defaults: self.registry.defaults().clone(),
            scopes,
        }
    }

    /// 用持久化文档替换当前状态；在途请求清零。
    pub fn load_document(&mut self, document: AccountBookDocument) -> Result<(), AccountError> {
        document.validate()?;
        let mut registry = AccountRegistry::new();
        for account in document.accounts {
            registry.restore_account(account)?;
        }
        for (provider_id, account_id) in &document.defaults {
            registry.set_default(provider_id, account_id)?;
        }
        let mut scopes: IndexMap<String, IndexMap<String, ScopeBinding>> = IndexMap::new();
        for binding in document.scopes {
            scopes
                .entry(binding.scope_id.clone())
                .or_default()
                .insert(binding.provider_id.clone(), binding);
        }
        self.registry = registry;
        self.scopes = scopes;
        self.in_flight.clear();
        self.next_request_seq = 0;
        Ok(())
    }

    /// 脱敏文本。
    pub fn redact_text(&self, text: &str) -> String {
        self.registry.redact_text(text)
    }

    /// 脱敏检查点。
    pub fn redact_checkpoint(&self, value: &serde_json::Value) -> serde_json::Value {
        self.registry.redact_checkpoint(value)
    }

    fn binding(&self, scope_id: &str, provider_id: &str) -> Option<&ScopeBinding> {
        self.scopes.get(scope_id)?.get(provider_id)
    }

    fn insert_binding(&mut self, binding: ScopeBinding) {
        self.scopes
            .entry(binding.scope_id.clone())
            .or_default()
            .insert(binding.provider_id.clone(), binding);
    }

    fn require_account(
        &self,
        provider_id: &str,
        account_id: &str,
    ) -> Result<AccountRecord, AccountError> {
        self.registry
            .account(account_id)
            .filter(|account| account.provider_id == provider_id)
            .cloned()
            .ok_or_else(|| AccountError::UnknownAccount {
                provider_id: provider_id.to_string(),
                account_id: account_id.to_string(),
            })
    }

    fn validate_policy(
        &self,
        provider_id: &str,
        policy: &BindingPolicy,
    ) -> Result<(), AccountError> {
        if let BindingPolicy::Fixed { account_id } = policy {
            self.require_account(provider_id, account_id)?;
        }
        Ok(())
    }
}
