//! 系统钥匙串凭据存储。每个 agent 目录对应一个保存完整凭据对象的条目。

mod auto;
mod backend;
mod cache;
mod ephemeral;
#[cfg(any(target_os = "linux", test))]
mod linux_secret_tool;
#[cfg(any(target_os = "macos", test))]
mod macos_security;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use async_trait::async_trait;
use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore,
};
use kiana_ai::utils::abort::AbortScope;
use kiana_core::config::CONFIG_DIR_NAME;
use kiana_core::paths::{PathInputOptions, normalize_path, resolve_path};
use sha2::{Digest, Sha256};

pub use auto::AutoAuthStorage;
pub use backend::{KeyringBackend, KeyringError};
pub use ephemeral::EphemeralAuthStorage;
#[cfg(any(target_os = "linux", test))]
pub use linux_secret_tool::LinuxSecretTool;
#[cfg(any(target_os = "macos", test))]
pub use macos_security::MacOsSecurity;

use crate::atomic_file::{AtomicWriteMode, write_atomic};
use crate::settings::CredentialsStoreMode;

use self::backend::COMMAND_TIMEOUT;
use self::cache::{Cache, Snapshot};
use super::lock::{self, AsyncLockGuard, LockOptions};
use super::storage::{
    AuthStorage, ReadOnlyAuthStorage, StorageDocument, abort_error_from_signal,
    ensure_auth_parent_dir, entries_to_value, io_auth_error, lock_auth_error, throw_if_aborted_opt,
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
    read_only: bool,
    track_file_restore: bool,
}

impl KeyringAuthStorage {
    pub fn new(auth_path: &str, backend: Arc<dyn KeyringBackend>) -> Self {
        let auth_path = normalize_path(auth_path, &PathInputOptions::default());
        Self {
            key: KeyringKey::for_auth_path(Path::new(&auth_path)),
            auth_path,
            backend,
            cache: Cache::default(),
            read_only: false,
            track_file_restore: false,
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
        let payload = Self::get_payload(backend, key).await?;
        payload
            .as_deref()
            .map(Self::parse_payload)
            .transpose()
            .map(|document| document.map(Arc::new))
    }

    async fn get_payload(
        backend: &dyn KeyringBackend,
        key: &KeyringKey,
    ) -> Result<Option<String>, KeyringError> {
        tokio::time::timeout(COMMAND_TIMEOUT, backend.get(key))
            .await
            .map_err(|_| KeyringError::Timeout)?
    }

    fn parse_payload(payload: &str) -> Result<StorageDocument, KeyringError> {
        // 顶层必须是实际的 JSON 对象。空字符串也属于损坏的钥匙串条目。
        let Ok(document) = StorageDocument::parse(Some(payload)) else {
            return Err(KeyringError::BackendError(
                "Invalid keyring JSON payload".into(),
            ));
        };
        if payload.is_empty() || document.as_object().is_none() {
            return Err(KeyringError::BackendError(
                "Keyring payload must be a JSON object".into(),
            ));
        }
        Ok(document)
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

    async fn await_read<T>(
        &self,
        read: impl Future<Output = Result<T, KeyringError>>,
        signal: Option<&AbortScope>,
    ) -> Result<T, AuthError> {
        with_read_signal(read, signal)
            .await?
            .map_err(|error| self.auth_error(error, true))
    }

    async fn write_payload(&self, payload: Option<&str>) -> Result<(), KeyringError> {
        let write = async {
            match payload {
                Some(payload) => self.backend.set(&self.key, payload).await,
                None => self.backend.delete(&self.key).await,
            }
        };
        tokio::time::timeout(COMMAND_TIMEOUT, write)
            .await
            .unwrap_or(Err(KeyringError::Timeout))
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
        let payload = document_payload(&data);
        self.cache.expire();
        if let Err(error) = self.write_payload(payload.as_deref()).await {
            self.cache.expire();
            return Err(self.auth_error(error, false));
        }
        if let Some(error) = lock.compromised_error() {
            self.cache.expire();
            return Err(lock_auth_error(error, signal));
        }
        let marker_result = if self.track_file_restore {
            update_file_restore_marker(&self.auth_path, payload.is_some())
        } else {
            Ok(())
        };
        self.cache.replace(payload.map(|_| Arc::new(data)));
        marker_result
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
            Some(data) => data.read_credential_with_commands(
                provider,
                options.signal.as_ref(),
                !self.read_only,
            ),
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
        check_writable(self.read_only)?;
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
        check_writable(self.read_only)?;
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

async fn with_read_signal<T>(
    read: impl Future<Output = T>,
    signal: Option<&AbortScope>,
) -> Result<T, AuthError> {
    throw_if_aborted_opt(signal)?;
    if let Some(signal) = signal {
        let token = signal.token();
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(abort_error_from_signal(Some(signal))),
            result = read => Ok(result),
        }
    } else {
        Ok(read.await)
    }
}

fn document_payload(data: &StorageDocument) -> Option<String> {
    let entries = data.as_object().expect("keyring document is an object");
    (!entries.is_empty()).then(|| kiana_json::js_object::stringify(&entries_to_value(entries)))
}

fn check_writable(read_only: bool) -> Result<(), AuthError> {
    if read_only {
        return Err(AuthError::new(
            "Read-only credential storage cannot modify credentials",
        ));
    }
    Ok(())
}

// A non-secret marker distinguishes a return to file mode from the ordinary file default.
fn file_restore_marker(auth_path: &str) -> PathBuf {
    PathBuf::from(format!("{auth_path}.keyring"))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), AuthError> {
    // Resolve the agent directory alias before creating a private file with the atomic writer.
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory =
        fs::canonicalize(parent).map_err(|error| io_auth_error("open", parent, error))?;
    let target = directory.join(path.file_name().expect("credential filename"));
    write_atomic(&target, bytes, AtomicWriteMode::Private)
        .map_err(|error| io_auth_error("write", path, error))
}

fn update_file_restore_marker(
    auth_path: &str,
    keyring_has_credentials: bool,
) -> Result<(), AuthError> {
    let marker = file_restore_marker(auth_path);
    if keyring_has_credentials {
        if !marker.is_file() {
            write_private_file(&marker, b"")?;
        }
    } else {
        match fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_auth_error("unlink", &marker, error)),
        }
    }
    Ok(())
}

async fn restore_file_mode(
    keyring: &KeyringAuthStorage,
    signal: Option<&AbortScope>,
) -> Result<Option<&'static str>, AuthError> {
    let marker = file_restore_marker(keyring.path());
    let lock = keyring.lock_for_write(signal).await?;
    if !marker.is_file() {
        return Ok(None);
    }
    let path = Path::new(keyring.path());
    let file_exists = match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(io_auth_error("open", path, error)),
    };
    let payload = match keyring
        .await_read(
            KeyringAuthStorage::get_payload(keyring.backend.as_ref(), keyring.key()),
            signal,
        )
        .await
    {
        Ok(payload) => payload,
        // Keep a usable file available and retry the lookup on a subsequent startup.
        Err(error) if file_exists && is_backend_unavailable(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    throw_if_aborted_opt(signal)?;
    if let Some(error) = lock.compromised_error() {
        return Err(lock_auth_error(error, signal));
    }
    let warning = match payload {
        None => None,
        Some(_) if file_exists => Some("credentials diverged: kept plaintext file"),
        Some(payload) => {
            KeyringAuthStorage::parse_payload(&payload)
                .map_err(|error| keyring.auth_error(error, true))?;
            write_private_file(path, payload.as_bytes())?;
            Some("restored credentials from keyring")
        }
    };
    update_file_restore_marker(keyring.path(), false)?;
    Ok(warning)
}

fn is_backend_unavailable(error: &AuthError) -> bool {
    matches!(
        error.error_code.as_deref(),
        Some("keyring_unavailable" | "keyring_locked" | "keyring_timeout")
    )
}

struct UnsupportedKeyring;

#[async_trait]
impl KeyringBackend for UnsupportedKeyring {
    fn name(&self) -> &str {
        "system keyring"
    }

    async fn get(&self, _: &KeyringKey) -> Result<Option<String>, KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }

    async fn set(&self, _: &KeyringKey, _: &str) -> Result<(), KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }

    async fn delete(&self, _: &KeyringKey) -> Result<(), KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }
}

/// A selected credential store and its current backend diagnostics.
pub struct ConfiguredCredentialStore {
    store: Arc<dyn CredentialStore>,
    mode: CredentialsStoreMode,
    auto: Option<Arc<AutoAuthStorage>>,
    file_warning: Option<&'static str>,
}

impl ConfiguredCredentialStore {
    /// A backend may be supplied by the host. Otherwise the platform backend is used when needed.
    pub async fn new(
        auth_path: &str,
        mode: CredentialsStoreMode,
        read_only: bool,
        backend: Option<Arc<dyn KeyringBackend>>,
        signal: Option<&AbortScope>,
    ) -> Result<Self, AuthError> {
        let auth_path = normalize_path(auth_path, &PathInputOptions::default());
        let backend = || {
            backend
                .or_else(system_keyring_backend)
                .unwrap_or_else(|| Arc::new(UnsupportedKeyring))
        };
        let mut auto = None;
        let mut file_warning = None;
        let store: Arc<dyn CredentialStore> = match mode {
            CredentialsStoreMode::File if read_only => {
                Arc::new(ReadOnlyAuthStorage::new(&auth_path))
            }
            CredentialsStoreMode::File => {
                if file_restore_marker(&auth_path).is_file() {
                    let keyring = KeyringAuthStorage::new(&auth_path, backend());
                    file_warning = restore_file_mode(&keyring, signal).await?;
                    if let Some(warning) = file_warning {
                        eprintln!("Warning: {warning}");
                    }
                }
                Arc::new(AuthStorage::create_private_file(&auth_path))
            }
            CredentialsStoreMode::Keyring => {
                let mut keyring = KeyringAuthStorage::new(&auth_path, backend());
                keyring.read_only = read_only;
                keyring.track_file_restore = true;
                Arc::new(keyring)
            }
            CredentialsStoreMode::Auto => {
                let mut storage = AutoAuthStorage::new(&auth_path, backend());
                storage.read_only = read_only;
                let storage = Arc::new(storage);
                auto = Some(Arc::clone(&storage));
                storage
            }
            CredentialsStoreMode::Ephemeral => Arc::new(EphemeralAuthStorage::new(read_only)),
        };
        Ok(Self {
            store,
            mode,
            auto,
            file_warning,
        })
    }

    pub fn store(&self) -> Arc<dyn CredentialStore> {
        Arc::clone(&self.store)
    }

    pub fn effective_store(&self) -> CredentialsStoreMode {
        self.auto
            .as_ref()
            .map_or(self.mode, |auto| auto.effective_store())
    }

    pub fn warnings(&self) -> Vec<String> {
        self.auto.as_ref().map_or_else(
            || self.file_warning.into_iter().map(str::to_owned).collect(),
            |auto| auto.warnings(),
        )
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
