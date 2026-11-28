//! 系统钥匙串凭据存储。每个 agent 目录对应一个保存完整凭据对象的条目。

mod backend;
mod cache;
#[cfg(any(target_os = "linux", test))]
mod linux_secret_tool;
#[cfg(any(target_os = "macos", test))]
mod macos_security;

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore,
};
use kiana_ai::utils::abort::AbortScope;
use kiana_core::config::CONFIG_DIR_NAME;
use kiana_core::paths::{PathInputOptions, normalize_path, resolve_path};
use sha2::{Digest, Sha256};

pub use backend::{KeyringBackend, KeyringError};
#[cfg(any(target_os = "linux", test))]
pub use linux_secret_tool::LinuxSecretTool;
#[cfg(any(target_os = "macos", test))]
pub use macos_security::MacOsSecurity;

use self::backend::COMMAND_TIMEOUT;
use self::cache::{Cache, Snapshot};
use super::lock::{self, AsyncLockGuard, LockOptions};
use super::storage::{
    StorageDocument, abort_error_from_signal, ensure_auth_parent_dir, entries_to_value,
    lock_auth_error, throw_if_aborted_opt,
};

const SERVICE: &str = "Kiana-credentials";
const FALLBACK_ACCOUNT: &str = "kiana-user";

/// 一条钥匙串记录的服务名与账号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyringKey {
    service: String,
    account: String,
}

impl KeyringKey {
    fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }

    /// 从凭据路径所在的 agent 目录派生键。
    pub fn for_auth_path(auth_path: &Path) -> Self {
        let agent_dir = auth_path.parent().unwrap_or_else(|| Path::new("."));
        let default_dir = dirs::home_dir()
            .unwrap_or_default()
            .join(CONFIG_DIR_NAME)
            .join("agent");
        Self::for_agent_dir(agent_dir, &default_dir, account_name())
    }

    fn for_agent_dir(agent_dir: &Path, default_dir: &Path, account: String) -> Self {
        let agent_dir = canonical_agent_dir(agent_dir);
        let service = if agent_dir == canonical_agent_dir(default_dir) {
            SERVICE.to_owned()
        } else {
            let digest = Sha256::digest(agent_dir.as_os_str().as_encoded_bytes());
            let [a, b, c, d] = [digest[0], digest[1], digest[2], digest[3]];
            format!("{SERVICE}-{a:02x}{b:02x}{c:02x}{d:02x}")
        };
        Self::new(service, account)
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn account(&self) -> &str {
        &self.account
    }
}

fn canonical_agent_dir(path: &Path) -> PathBuf {
    if let Ok(path) = fs::canonicalize(path) {
        return path;
    }

    // 新 agent 目录可能尚未创建。解析已存在的祖先，使其建立前后的键一致。
    let cwd = std::env::current_dir().unwrap_or_default();
    let path = PathBuf::from(resolve_path(
        &path.to_string_lossy(),
        &cwd.to_string_lossy(),
        &PathInputOptions::default(),
    ));
    for ancestor in path.ancestors() {
        if let Ok(canonical) = fs::canonicalize(ancestor)
            && let Ok(suffix) = path.strip_prefix(ancestor)
        {
            return canonical.join(suffix);
        }
    }
    path
}

fn account_name() -> String {
    select_account(std::env::var("USER").ok(), os_account_name)
}

fn select_account(user: Option<String>, fallback: impl FnOnce() -> Option<String>) -> String {
    fn valid(user: &str) -> bool {
        !user.is_empty()
            && !user.chars().any(|ch| {
                ch.is_whitespace() || ch.is_control() || matches!(ch, '(' | ')' | '"' | '\'' | '\\')
            })
    }
    user.filter(|user| valid(user))
        .or_else(|| fallback().filter(|user| valid(user)))
        .unwrap_or_else(|| FALLBACK_ACCOUNT.to_owned())
}

#[cfg(unix)]
fn os_account_name() -> Option<String> {
    use std::ffi::CStr;
    use std::mem::MaybeUninit;
    use std::ptr;

    let mut user = MaybeUninit::<libc::passwd>::uninit();
    let mut found = ptr::null_mut();
    let mut buffer = [0_u8; 16 * 1024];
    // getpwuid_r 只在成功时初始化 user，pw_name 指向本次调用提供的 buffer。
    unsafe {
        let status = libc::getpwuid_r(
            libc::geteuid(),
            user.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        if status != 0 || found.is_null() {
            return None;
        }
        let name = user.assume_init().pw_name;
        if name.is_null() {
            return None;
        }
        CStr::from_ptr(name).to_str().ok().map(str::to_owned)
    }
}

#[cfg(not(unix))]
fn os_account_name() -> Option<String> {
    None
}

/// 当前平台的系统后端。Linux 和 macOS 以外的平台返回 `None`。
pub fn system_keyring_backend() -> Option<Arc<dyn KeyringBackend>> {
    #[cfg(target_os = "linux")]
    {
        Some(Arc::new(LinuxSecretTool))
    }
    #[cfg(target_os = "macos")]
    {
        Some(Arc::new(MacOsSecurity))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// 使用系统钥匙串的凭据存储。auth 路径用于派生记录键和共用文件模式的写锁。
pub struct KeyringAuthStorage {
    auth_path: String,
    key: KeyringKey,
    backend: Arc<dyn KeyringBackend>,
    cache: Cache,
}

impl KeyringAuthStorage {
    pub fn new(auth_path: &str, backend: Arc<dyn KeyringBackend>) -> Self {
        let auth_path = normalize_path(auth_path, &PathInputOptions::default());
        Self {
            key: KeyringKey::for_auth_path(Path::new(&auth_path)),
            auth_path,
            backend,
            cache: Cache::default(),
        }
    }

    pub fn path(&self) -> &str {
        &self.auth_path
    }

    pub fn key(&self) -> &KeyringKey {
        &self.key
    }

    pub(super) fn reload(&self) {
        self.cache.expire();
    }

    fn auth_error(&self, error: KeyringError, reading: bool) -> AuthError {
        let hint = self.backend.unavailable_hint();
        let backend = self.backend.name();
        let code = error.code();
        let message = match &error {
            KeyringError::Unavailable(_) | KeyringError::Locked | KeyringError::Timeout => {
                format!("{backend}: {error}. {hint}")
            }
            _ => format!("{backend}: {error}"),
        };
        if reading && error == KeyringError::Timeout {
            // AC05 统一把读超时视为后端不可用，同时保留具体原因。
            AuthError::new(message)
                .with_error_code("keyring_unavailable")
                .with_cause(AuthError::new(error.to_string()).with_error_code(code))
        } else {
            AuthError::new(message).with_error_code(code)
        }
    }

    async fn load(
        backend: &dyn KeyringBackend,
        key: &KeyringKey,
    ) -> Result<Snapshot, KeyringError> {
        let payload = tokio::time::timeout(COMMAND_TIMEOUT, backend.get(key))
            .await
            .map_err(|_| KeyringError::Timeout)??;
        let Some(payload) = payload else {
            return Ok(None);
        };
        // 顶层必须是实际的 JSON 对象。空字符串也属于损坏的钥匙串条目。
        let Ok(document) = StorageDocument::parse(Some(&payload)) else {
            return Err(KeyringError::BackendError(
                "Invalid keyring JSON payload".into(),
            ));
        };
        if payload.is_empty() || document.as_object().is_none() {
            return Err(KeyringError::BackendError(
                "Keyring payload must be a JSON object".into(),
            ));
        }
        Ok(Some(Arc::new(document)))
    }

    async fn read_snapshot(&self, signal: Option<&AbortScope>) -> Result<Snapshot, AuthError> {
        throw_if_aborted_opt(signal)?;
        let key = self.key.clone();
        let backend = Arc::clone(&self.backend);
        let read = self
            .cache
            .read(async move { Self::load(backend.as_ref(), &key).await });
        self.await_read(read, signal).await
    }

    async fn await_read(
        &self,
        read: impl Future<Output = Result<Snapshot, KeyringError>>,
        signal: Option<&AbortScope>,
    ) -> Result<Snapshot, AuthError> {
        let result = if let Some(signal) = signal {
            let token = signal.token();
            tokio::select! {
                biased;
                _ = token.cancelled() => return Err(abort_error_from_signal(Some(signal))),
                result = read => result,
            }
        } else {
            read.await
        };
        result.map_err(|error| self.auth_error(error, true))
    }

    async fn lock_for_write(
        &self,
        signal: Option<&AbortScope>,
    ) -> Result<AsyncLockGuard, AuthError> {
        throw_if_aborted_opt(signal)?;
        ensure_auth_parent_dir(&self.auth_path)?;
        let token = signal.map(AbortScope::token);
        lock::lock_async(
            Path::new(&self.auth_path),
            &LockOptions::async_default(),
            token.as_ref(),
        )
        .await
        .map_err(|error| lock_auth_error(error, signal))
    }

    async fn load_for_write(&self, signal: Option<&AbortScope>) -> Result<Snapshot, AuthError> {
        // 写入者持锁直接读取后端整表，避免用未过期但已经落后的快照覆盖其他写入者。
        self.await_read(Self::load(self.backend.as_ref(), &self.key), signal)
            .await
    }

    async fn persist(
        &self,
        data: StorageDocument,
        lock: &AsyncLockGuard,
        signal: Option<&AbortScope>,
    ) -> Result<(), AuthError> {
        throw_if_aborted_opt(signal)?;
        if let Some(error) = lock.compromised_error() {
            return Err(lock_auth_error(error, signal));
        }
        let entries = data.as_object().expect("keyring document is an object");
        let payload = (!entries.is_empty())
            .then(|| kiana_json::js_object::stringify(&entries_to_value(entries)));

        self.cache.expire();
        let write = async {
            match payload.as_deref() {
                Some(payload) => self.backend.set(&self.key, payload).await,
                None => self.backend.delete(&self.key).await,
            }
        };
        let result = tokio::time::timeout(COMMAND_TIMEOUT, write)
            .await
            .unwrap_or(Err(KeyringError::Timeout));
        if let Err(error) = result {
            self.cache.expire();
            return Err(self.auth_error(error, false));
        }
        if let Some(error) = lock.compromised_error() {
            self.cache.expire();
            return Err(lock_auth_error(error, signal));
        }
        self.cache.replace(payload.map(|_| Arc::new(data)));
        Ok(())
    }
}

#[async_trait]
impl CredentialStore for KeyringAuthStorage {
    async fn read(
        &self,
        provider: &str,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let snapshot = self.read_snapshot(options.signal.as_ref()).await?;
        match snapshot {
            Some(data) => data.read_credential(provider, options.signal.as_ref()),
            None => {
                throw_if_aborted_opt(options.signal.as_ref())?;
                Ok(None)
            }
        }
    }

    async fn list(&self, options: AuthOperationOptions) -> Result<Vec<CredentialInfo>, AuthError> {
        let snapshot = self.read_snapshot(options.signal.as_ref()).await?;
        throw_if_aborted_opt(options.signal.as_ref())?;
        snapshot.map_or_else(|| Ok(Vec::new()), |data| data.list_credentials())
    }

    async fn modify(
        &self,
        provider: &str,
        f: CredentialModifyFn,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let signal = options.signal.as_ref();
        let lock = self.lock_for_write(signal).await?;
        let snapshot = self.load_for_write(signal).await?;
        let empty = StorageDocument::default();
        let data = snapshot.as_deref().unwrap_or(&empty);
        let current = data.stored_credential(provider)?;
        throw_if_aborted_opt(signal)?;
        if let Some(error) = lock.compromised_error() {
            return Err(lock_auth_error(error, signal));
        }
        let next = f(current.clone()).await?;
        throw_if_aborted_opt(signal)?;
        match next {
            Some(next) => {
                self.persist(data.set_credential(provider, &next)?, &lock, signal)
                    .await?;
                Ok(Some(next))
            }
            None => {
                if let Some(error) = lock.compromised_error() {
                    return Err(lock_auth_error(error, signal));
                }
                self.cache.replace(snapshot);
                Ok(current)
            }
        }
    }

    async fn delete(&self, provider: &str, options: AuthOperationOptions) -> Result<(), AuthError> {
        let signal = options.signal.as_ref();
        let lock = self.lock_for_write(signal).await?;
        if let Some(snapshot) = self.load_for_write(signal).await? {
            let mut data = Arc::unwrap_or_clone(snapshot);
            data.delete(provider)?;
            self.persist(data, &lock, signal).await
        } else {
            throw_if_aborted_opt(signal)?;
            if let Some(error) = lock.compromised_error() {
                return Err(lock_auth_error(error, signal));
            }
            self.cache.replace(None);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_uses_safe_user_then_os_then_constant() {
        assert_eq!(select_account(Some("alice".into()), || panic!()), "alice");
        for user in ["", "bad user", "bad(user)", "bad\nuser", "bad\"user"] {
            assert_eq!(
                select_account(Some(user.into()), || Some("local".into())),
                "local"
            );
        }
        assert_eq!(select_account(None, || None), FALLBACK_ACCOUNT);
    }

    #[cfg(unix)]
    #[test]
    fn service_hash_is_stable_for_missing_agent_dir_and_symlink_aliases() {
        let root = tempfile::tempdir().unwrap();
        let default = root.path().join("default");
        fs::create_dir(&default).unwrap();
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(root.path(), &alias).unwrap();
        let key = |dir: &Path| KeyringKey::for_agent_dir(dir, &default, "tester".into());
        assert_eq!(key(&default).service(), SERVICE);
        assert_eq!(key(&alias.join("default")).service(), SERVICE);

        let custom = root.path().join("custom");
        let before = key(&alias.join("custom"));
        fs::create_dir(&custom).unwrap();
        let canonical = fs::canonicalize(&custom).unwrap();
        let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
        let hash = u32::from_be_bytes(digest[..4].try_into().unwrap());
        assert_eq!(before.service(), format!("{SERVICE}-{hash:08x}"));
        assert_eq!(before, key(&custom));
        assert_ne!(before, key(&root.path().join("other")));
    }
}
