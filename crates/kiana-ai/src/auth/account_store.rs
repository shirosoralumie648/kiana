//! 账号绑定凭据存储包装器：按作用域解析账号复合键并阻止静默回退（#578）。

use std::fmt;
use std::sync::{Arc, Mutex};

use crate::auth::account_runtime::{
    AccountBindingRuntime, is_account_credential_key, lock_runtime,
};
use crate::auth::accounts::AccountError;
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
        }
    }

    /// 共享运行时。
    pub fn runtime(&self) -> &Arc<Mutex<AccountBindingRuntime>> {
        &self.runtime
    }

    fn read_key(&self, provider_id: &str) -> Result<String, AuthError> {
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
        match credential {
            Some(credential) => {
                lock_runtime(&self.runtime)
                    .registry()
                    .add_credential_secrets(&credential);
                Ok(Some(credential))
            }
            None => {
                let error = {
                    let guard = lock_runtime(&self.runtime);
                    match guard.resolve_account_for_scope(&self.scope_id, provider_id) {
                        Ok(account) => AccountError::Paused {
                            account_id: account.account_id,
                            alias: account.alias,
                            reason: "凭据不存在，步骤已暂停".to_string(),
                        },
                        Err(error) => error,
                    }
                };
                Err(error.into_auth_error())
            }
        }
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
