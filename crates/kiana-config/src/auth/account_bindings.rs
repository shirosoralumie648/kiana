//! 账号绑定文档的持久化存储（#578）。
//!
//! 只保存账号元数据、默认账号与作用域绑定，不保存任何原始密钥。文件与 `auth.json`
//! 复用同一套文件锁与 0600 权限语义，更新时在锁内完成读改写。

use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_ai::auth::account_binding::{
    AccountBookDocument, AccountSwitchConsent, BindingPolicy, ScopeBindingView,
};
use kiana_ai::auth::account_registry::AccountRegistry;
use kiana_ai::auth::account_runtime::{AccountBindingRuntime, account_credential_key};
use kiana_ai::auth::account_store::AccountBoundCredentialStore;
use kiana_ai::auth::accounts::{
    AccountError, AccountRegistration, AccountState, AccountSummary, AuthSource,
    BillingAttribution, BillingUnknownReason, UpstreamRoute,
};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::auth::types::{ApiKeyCredential, AuthError, AuthType, Credential, CredentialStore};
use kiana_core::config::get_agent_dir;

use super::storage::{FileAuthStorageBackend, LockResult};

/// 账号绑定文件名。
pub const ACCOUNT_BINDINGS_FILE_NAME: &str = "account-bindings.json";

/// The account channel supported by the Agent command-line entry point.
pub const BOUND_ACCOUNT_PROVIDER: &str = "openrouter";

/// 默认账号绑定文件路径：`<agentDir>/account-bindings.json`。
pub fn default_account_bindings_path() -> String {
    get_agent_dir()
        .join(ACCOUNT_BINDINGS_FILE_NAME)
        .to_string_lossy()
        .into_owned()
}

/// 账号绑定持久化存储。
#[derive(Debug, Clone)]
pub struct AccountBindingsStore {
    backend: FileAuthStorageBackend,
}

impl AccountBindingsStore {
    /// 指定路径构造存储（第一次读写时创建父目录与文件）。
    pub fn new(path: impl AsRef<str>) -> Self {
        Self {
            backend: FileAuthStorageBackend::for_credentials(path.as_ref()),
        }
    }

    /// 使用默认路径构造存储。
    pub fn default_path() -> Self {
        Self::new(default_account_bindings_path())
    }

    /// Resolve metadata next to the Agent's authentication store.
    pub fn for_agent_dir(agent_dir: &Path) -> Self {
        Self::new(agent_dir.join(ACCOUNT_BINDINGS_FILE_NAME).to_string_lossy())
    }

    /// Find a stored scope without creating files for unbound installations.
    pub fn has_scope(&self, session_id: &str) -> Result<bool, AuthError> {
        if !Path::new(self.path())
            .try_exists()
            .map_err(|error| AuthError::new(error.to_string()))?
        {
            return Ok(false);
        }
        Ok(self
            .load()?
            .scopes
            .iter()
            .any(|scope| scope.scope_id == session_id))
    }

    /// Switch a running session's next requests by updating metadata only.
    pub fn switch_openrouter_scope(
        &self,
        session_id: &str,
        alias: &str,
    ) -> Result<ScopeBindingView, AuthError> {
        SessionAccountBinding::new(
            self.clone(),
            session_id,
            Arc::new(InMemoryCredentialStore::new()),
        )
        .select_scope(alias, true)
    }

    /// Add an OpenRouter key or rotate the key of an existing alias.
    pub async fn save_openrouter_key(
        &self,
        credentials: Arc<dyn CredentialStore>,
        alias: &str,
        key: String,
    ) -> Result<AccountSummary, AuthError> {
        if key.trim().is_empty() {
            return Err(AuthError::new("OpenRouter API key is empty"));
        }
        let credential = Credential::ApiKey(ApiKeyCredential {
            key: Some(key),
            ..Default::default()
        });
        let mut registry = AccountRegistry::new();
        let record = registry
            .insert_account(
                AccountRegistration::stored(BOUND_ACCOUNT_PROVIDER, alias, credential.clone())
                    .with_upstream_route(UpstreamRoute::ForwardingService {
                        name: "OpenRouter".into(),
                    }),
            )
            .map_err(AuthError::from)?;
        let document = self.update(|document| {
            if !document.accounts.iter().any(|account| {
                account.provider_id == record.provider_id && account.alias == record.alias
            }) {
                document.accounts.push(record.clone());
            }
            Ok(())
        })?;
        let account = document
            .accounts
            .iter()
            .find(|account| {
                account.provider_id == record.provider_id && account.alias == record.alias
            })
            .filter(|account| account.auth_type == AuthType::ApiKey)
            .ok_or_else(|| {
                AuthError::new("This alias is reserved for a different credential type")
            })?;
        let composite_key = account_credential_key(BOUND_ACCOUNT_PROVIDER, &account.account_id);
        credentials
            .modify(
                &composite_key,
                Box::new(move |_| Box::pin(async move { Ok(Some(credential)) })),
                Default::default(),
            )
            .await?;
        let restored = self.update(|document| {
            let account = document
                .accounts
                .iter_mut()
                .find(|current| current.account_id == account.account_id)
                .ok_or_else(|| {
                    AuthError::new("OpenRouter account was removed during key update")
                })?;
            account.state = AccountState::Active;
            account.state_reason = None;
            Ok(())
        })?;
        let runtime =
            AccountBindingRuntime::from_document(credentials, restored).map_err(AuthError::from)?;
        runtime
            .account_summary(BOUND_ACCOUNT_PROVIDER, &account.account_id)
            .map_err(AuthError::from)
    }

    /// 规范化后的文件路径。
    pub fn path(&self) -> &str {
        self.backend.path()
    }

    /// 读取账号绑定文档；文件不存在、为空或为 `{}` 时返回空文档。
    pub fn load(&self) -> Result<AccountBookDocument, AuthError> {
        self.backend.with_lock(|current| {
            let document = parse_document(current)?;
            Ok(LockResult::new(document))
        })
    }

    /// 校验后整份写入账号绑定文档。
    pub fn save(&self, document: &AccountBookDocument) -> Result<(), AuthError> {
        document.validate().map_err(AuthError::from)?;
        let next = document.to_json_string();
        self.backend
            .with_lock(|_current| Ok(LockResult::with_next((), next.clone())))?;
        Ok(())
    }

    /// 在文件锁内读取、修改并校验后写回。
    pub fn update<F>(&self, f: F) -> Result<AccountBookDocument, AuthError>
    where
        F: FnOnce(&mut AccountBookDocument) -> Result<(), AuthError>,
    {
        self.backend.with_lock(|current| {
            let mut document = parse_document(current)?;
            f(&mut document)?;
            document.validate().map_err(AuthError::from)?;
            let next = document.to_json_string();
            Ok(LockResult::with_next(document, next))
        })
    }
}

/// Late-bound metadata for one session. An individual request freezes its own store.
#[derive(Clone)]
pub struct SessionAccountBinding {
    bindings: AccountBindingsStore,
    credentials: Arc<dyn CredentialStore>,
    session_id: String,
    observer: Option<AccountObserver>,
}

impl SessionAccountBinding {
    pub(crate) fn new(
        bindings: AccountBindingsStore,
        session_id: &str,
        credentials: Arc<dyn CredentialStore>,
    ) -> Self {
        Self {
            bindings,
            credentials,
            session_id: session_id.to_owned(),
            observer: None,
        }
    }

    /// The binding may only be attached to the session it describes.
    pub fn is_for_session(&self, session_id: &str) -> bool {
        self.session_id == session_id
    }

    /// Report the request's actual account after authentication succeeds.
    pub fn with_observer(
        mut self,
        observer: impl Fn(&AccountSummary) + Send + Sync + 'static,
    ) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }

    /// Install or explicitly switch the selected alias under the document lock.
    pub fn select(&self, alias: &str) -> Result<ScopeBindingView, AuthError> {
        self.select_scope(alias, false)
    }

    fn select_scope(
        &self,
        alias: &str,
        existing_only: bool,
    ) -> Result<ScopeBindingView, AuthError> {
        let document = self.bindings.update(|document| {
            let mut runtime = self.runtime(document.clone())?;
            let target = runtime.registry().accounts_for_provider(BOUND_ACCOUNT_PROVIDER).into_iter()
                .find(|account| account.alias == alias.trim() && account.auth_type == AuthType::ApiKey)
                .ok_or_else(|| AuthError::new("Unknown saved OpenRouter account. Use kiana auth login --provider openrouter --account ALIAS --api-key-stdin."))?;
            let account_id = target.account_id.clone();
            if document.scopes.iter().any(|scope| scope.scope_id == self.session_id && scope.provider_id == BOUND_ACCOUNT_PROVIDER) {
                runtime.switch_scope_account(&self.session_id, BOUND_ACCOUNT_PROVIDER, &account_id, AccountSwitchConsent::ExplicitUserApproved { target_alias: target.alias.clone() })
            } else if existing_only {
                return Err(AuthError::new("This session has no fixed OpenRouter account to switch"));
            } else {
                runtime.bind_scope(&self.session_id, BOUND_ACCOUNT_PROVIDER, BindingPolicy::Fixed { account_id })
            }.map_err(AuthError::from)?;
            *document = runtime.export_document();
            Ok(())
        })?;
        self.runtime(document)?
            .scope_summary(&self.session_id, BOUND_ACCOUNT_PROVIDER)
            .map_err(AuthError::from)
    }

    /// Resolve a saved fixed binding without returning the credential.
    pub fn summary(&self) -> Result<ScopeBindingView, AuthError> {
        self.runtime(self.bindings.load()?)?
            .scope_summary(&self.session_id, BOUND_ACCOUNT_PROVIDER)
            .map_err(AuthError::from)
    }

    /// Reload metadata and freeze a reference before the provider reads or refreshes it.
    pub fn pin_request(&self) -> Result<BoundAccountRequest, AuthError> {
        let document = self.bindings.load()?;
        if !document.scopes.iter().any(|scope| {
            scope.scope_id == self.session_id
                && scope.provider_id == BOUND_ACCOUNT_PROVIDER
                && matches!(scope.policy, BindingPolicy::Fixed { .. })
        }) {
            return Err(AuthError::with_name(
                "AccountPaused",
                "请求已暂停：固定账号绑定不存在",
            ));
        }
        let runtime = Arc::new(Mutex::new(self.runtime(document)?));
        let credentials = AccountBoundCredentialStore::for_request(
            runtime,
            &self.session_id,
            BOUND_ACCOUNT_PROVIDER,
        )
        .map_err(AccountError::into_auth_error)?;
        let record = credentials
            .pinned_account()
            .expect("request account is frozen");
        if record.auth_type != AuthType::ApiKey {
            return Err(AuthError::with_name(
                "AccountPaused",
                "请求已暂停：OpenRouter 固定账号需要已保存的 API key",
            ));
        }
        let mut summary = AccountRegistry::new().summary(record);
        summary.auth_source = AuthSource::stored(AuthType::ApiKey);
        summary.billing_attribution = BillingAttribution::Unknown {
            reason: BillingUnknownReason::ForwardingService {
                name: "OpenRouter".into(),
            },
        };
        Ok(BoundAccountRequest {
            credentials: Arc::new(credentials),
            summary,
            observer: self.observer.clone(),
        })
    }

    fn runtime(&self, document: AccountBookDocument) -> Result<AccountBindingRuntime, AuthError> {
        AccountBindingRuntime::from_document(Arc::clone(&self.credentials), document)
            .map_err(AuthError::from)
    }
}

type AccountObserver = Arc<dyn Fn(&AccountSummary) + Send + Sync>;

/// Frozen account reference and its display metadata for a single request.
pub struct BoundAccountRequest {
    credentials: Arc<AccountBoundCredentialStore>,
    summary: AccountSummary,
    observer: Option<AccountObserver>,
}

impl BoundAccountRequest {
    pub(crate) fn credentials(&self) -> Arc<dyn CredentialStore> {
        self.credentials.clone()
    }

    pub(crate) fn report(&self) {
        if let Some(observer) = &self.observer {
            observer(&self.summary);
        }
    }
}

fn parse_document(current: Option<&str>) -> Result<AccountBookDocument, AuthError> {
    let Some(text) = current else {
        return Ok(AccountBookDocument::default());
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(AccountBookDocument::default());
    }
    AccountBookDocument::from_json_str(text).map_err(AuthError::from)
}
