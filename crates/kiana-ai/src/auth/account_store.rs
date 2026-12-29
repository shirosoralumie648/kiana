//! 账号绑定凭据存储包装器：按作用域解析账号复合键并阻止静默回退（#578）。

use std::fmt;
use std::sync::{Arc, Mutex};

use crate::auth::account_runtime::account_credential_key;
use crate::auth::account_runtime::{
    AccountBindingRuntime, is_account_credential_key, lock_runtime,
};
use crate::auth::accounts::{AccountError, AccountRecord};
use crate::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore,
};

/// 把账号运行时包装成按作用域工作的 [`CredentialStore`]。
///
/// 已配置账号时只读取当前绑定账号的复合键，绝不回退到渠道旧键或环境变量；
/// 未配置任何账号时保持原样转交底层存储。
pub struct AccountBoundCredentialStore {
    inner: Arc<dyn CredentialStore>,
    runtime: Arc<Mutex<AccountBindingRuntime>>,
    scope_id: String,
    pinned: Option<AccountRecord>,
}

impl fmt::Debug for AccountBoundCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountBoundCredentialStore")
            .field("scope_id", &self.scope_id)
            .finish()
    }
}

impl AccountBoundCredentialStore {
    /// 用共享运行时和作用域 id 构造。
    pub fn new(runtime: Arc<Mutex<AccountBindingRuntime>>, scope_id: impl Into<String>) -> Self {
        let inner = Arc::clone(lock_runtime(&runtime).store());
        Self {
            inner,
            runtime,
            scope_id: scope_id.into(),
            pinned: None,
        }
    }

    /// Freeze the resolved account before any request authentication operation.
    pub fn for_request(
        runtime: Arc<Mutex<AccountBindingRuntime>>,
        scope_id: &str,
        provider_id: &str,
    ) -> Result<Self, AccountError> {
        let (inner, account) = {
            let guard = lock_runtime(&runtime);
            (
                Arc::clone(guard.store()),
                guard.resolve_account_for_scope(scope_id, provider_id)?,
            )
        };
        Ok(Self {
            inner,
            runtime,
            scope_id: scope_id.to_owned(),
            pinned: Some(account),
        })
    }

    /// Metadata for the frozen account. A dynamic scope wrapper has no request identity.
    pub fn pinned_account(&self) -> Option<&AccountRecord> {
        self.pinned.as_ref()
    }

    /// 共享运行时。
    pub fn runtime(&self) -> &Arc<Mutex<AccountBindingRuntime>> {
        &self.runtime
    }

    fn read_key(&self, provider_id: &str) -> Result<String, AuthError> {
        if let Some(account) = &self.pinned {
            if provider_id != account.provider_id {
                return Err(AuthError::with_name(
                    "AccountPaused",
                    "请求已暂停：渠道与固定账号不匹配",
                ));
            }
            return Ok(account_credential_key(provider_id, &account.account_id));
        }
        lock_runtime(&self.runtime)
            .resolve_read_key(&self.scope_id, provider_id)
            .map_err(AccountError::into_auth_error)
    }
}

#[async_trait::async_trait]
impl CredentialStore for AccountBoundCredentialStore {
    async fn read(
        &self,
        provider_id: &str,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let key = self.read_key(provider_id)?;
        let credential = self.inner.read(&key, options).await?;
        if !is_account_credential_key(&key) {
            return Ok(credential);
        }
        let usable = match &credential {
            Some(Credential::ApiKey(key)) => key
                .key
                .as_ref()
                .is_some_and(|value| !value.trim().is_empty()),
            Some(Credential::OAuth(_)) => true,
            None => false,
        };
        let guard = lock_runtime(&self.runtime);
        if !usable {
            let account = match &self.pinned {
                Some(account) => account.clone(),
                None => guard
                    .resolve_account_for_scope(&self.scope_id, provider_id)
                    .map_err(AccountError::into_auth_error)?,
            };
            return Err(AccountError::Paused {
                account_id: account.account_id,
                alias: account.alias,
                reason: "凭据不存在或为空，步骤已暂停".into(),
            }
            .into_auth_error());
        }
        if let Some(credential) = &credential {
            guard.registry().add_credential_secrets(credential);
        }
        Ok(credential)
    }

    async fn list(&self, options: AuthOperationOptions) -> Result<Vec<CredentialInfo>, AuthError> {
        let mut infos = self.inner.list(options).await?;
        infos.retain(|info| !is_account_credential_key(&info.provider_id));
        Ok(infos)
    }

    async fn modify(
        &self,
        provider_id: &str,
        f: CredentialModifyFn,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let key = self.read_key(provider_id)?;
        if !is_account_credential_key(&key) {
            return self.inner.modify(provider_id, f, options).await;
        }
        let account_id = key.rsplit("::").next().unwrap_or_default().to_string();
        let provider = provider_id.to_string();
        let runtime = Arc::clone(&self.runtime);
        let wrapped: CredentialModifyFn = Box::new(move |current| {
            let future = f(current);
            Box::pin(async move {
                let updated = future.await?;
                if let Some(credential) = updated.as_ref() {
                    let mut guard = lock_runtime(&runtime);
                    guard.note_refreshed_credential(&provider, &account_id, credential);
                }
                Ok(updated)
            })
        });
        self.inner.modify(&key, wrapped, options).await
    }

    async fn delete(
        &self,
        provider_id: &str,
        options: AuthOperationOptions,
    ) -> Result<(), AuthError> {
        let key = self.read_key(provider_id)?;
        if !is_account_credential_key(&key) {
            return self.inner.delete(provider_id, options).await;
        }
        self.inner.delete(&key, options).await
    }
}
