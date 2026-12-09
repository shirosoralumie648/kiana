//! Credential migration and fallback using the same kernel file lock as file mode.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore,
};
use kiana_ai::utils::abort::AbortScope;

use super::{
    KeyringAuthStorage, KeyringBackend, KeyringError, check_lock, check_writable, document_payload,
    is_backend_unavailable, update_file_restore_marker, with_read_signal, write_private_file,
};
use crate::auth::lock::AsyncLockGuard;
use crate::auth::storage::{
    FileAuthStorageBackend, StorageDocument, io_auth_error, lock_state, throw_if_aborted_opt,
};
use crate::logging::write_cli_stderr_line;
use crate::settings::CredentialsStoreMode;

const DIVERGENCE_WARNING: &str = "credentials diverged: merged plaintext and keyring";
const UNAVAILABLE_WARNING: &str = "keyring unavailable: ";

struct Status {
    effective_store: CredentialsStoreMode,
    warnings: Vec<String>,
}

struct Snapshot {
    data: StorageDocument,
    plaintext_exists: bool,
    keyring: Destination,
}

enum Destination {
    Keyring(Option<String>),
    File(KeyringError),
}

/// Store credentials in the keyring when available, migrating legacy plaintext on writes.
pub struct AutoAuthStorage {
    file: FileAuthStorageBackend,
    keyring: KeyringAuthStorage,
    status: Mutex<Status>,
    pub(super) read_only: bool,
}

impl AutoAuthStorage {
    pub fn new(auth_path: &str, backend: Arc<dyn KeyringBackend>) -> Self {
        let keyring = KeyringAuthStorage::new(auth_path, backend);
        Self {
            file: FileAuthStorageBackend::for_credentials(keyring.path()),
            keyring,
            status: Mutex::new(Status {
                effective_store: CredentialsStoreMode::Keyring,
                warnings: Vec::new(),
            }),
            read_only: false,
        }
    }

    pub fn warnings(&self) -> Vec<String> {
        lock_state(&self.status).warnings.clone()
    }

    pub fn effective_store(&self) -> CredentialsStoreMode {
        lock_state(&self.status).effective_store
    }

    fn update_status(&self, mode: CredentialsStoreMode, warning: Option<(&str, String)>) {
        let mut status = lock_state(&self.status);
        status.effective_store = mode;
        if let Some((prefix, warning)) = warning
            && !status.warnings.iter().any(|old| old.starts_with(prefix))
        {
            write_cli_stderr_line(&format!("Warning: {warning}"));
            status.warnings.push(warning);
        }
    }

    fn unavailable(&self, error: &KeyringError) {
        self.update_status(
            CredentialsStoreMode::File,
            Some((
                UNAVAILABLE_WARNING,
                format!(
                    "{UNAVAILABLE_WARNING}{}: {error}",
                    self.keyring.backend.name()
                ),
            )),
        );
    }

    async fn get_payload(
        &self,
        signal: Option<&AbortScope>,
    ) -> Result<Result<Option<String>, KeyringError>, AuthError> {
        with_read_signal(
            KeyringAuthStorage::get_payload(self.keyring.backend.as_ref(), self.keyring.key()),
            signal,
        )
        .await
    }

    async fn snapshot(
        &self,
        signal: Option<&AbortScope>,
        allow_transient_fallback: bool,
    ) -> Result<Snapshot, AuthError> {
        throw_if_aborted_opt(signal)?;
        // Snapshot the file before querying the backend, so a concurrent migration that removes
        // the file after verification cannot make an older empty keyring lookup hide its data.
        let plaintext = self.file.read_current()?;
        let (keyring, warning) = match self.get_payload(signal).await? {
            Ok(payload) => {
                let warning = (plaintext.is_some() && payload.is_some())
                    .then(|| (DIVERGENCE_WARNING, DIVERGENCE_WARNING.to_owned()));
                (Destination::Keyring(payload), warning)
            }
            Err(error) => {
                let allows_fallback = matches!(error, KeyringError::Unavailable(_))
                    || (allow_transient_fallback
                        && matches!(error, KeyringError::Locked | KeyringError::Timeout));
                if !allows_fallback {
                    return Err(self.keyring.auth_error(error, allow_transient_fallback));
                }
                self.unavailable(&error);
                (Destination::File(error), None)
            }
        };
        let file = StorageDocument::parse(plaintext.as_deref())?;
        let data = match &keyring {
            Destination::Keyring(Some(payload)) => {
                let stored = KeyringAuthStorage::parse_payload(payload)
                    .map_err(|error| self.keyring.auth_error(error, true))?;
                if plaintext.is_some() {
                    let mut entries = stored
                        .entries()?
                        .into_iter()
                        .collect::<indexmap::IndexMap<_, _>>();
                    entries.extend(file.entries()?);
                    StorageDocument::from_data(entries)
                } else {
                    stored
                }
            }
            _ => file,
        };
        if matches!(keyring, Destination::Keyring(_)) {
            self.update_status(CredentialsStoreMode::Keyring, warning);
        }
        Ok(Snapshot {
            data,
            plaintext_exists: plaintext.is_some(),
            keyring,
        })
    }

    async fn persist(
        &self,
        snapshot: Snapshot,
        allow_fallback: bool,
        lock: &AsyncLockGuard,
        signal: Option<&AbortScope>,
    ) -> Result<(), AuthError> {
        check_lock(lock, signal)?;
        let Snapshot {
            data,
            plaintext_exists,
            keyring,
        } = snapshot;
        let original = match keyring {
            Destination::Keyring(original) => original,
            Destination::File(_) if allow_fallback => {
                return self.file.write_current(&data.to_json_string());
            }
            Destination::File(error) => return Err(self.keyring.auth_error(error, false)),
        };
        // Keyring records hold objects. Legacy top-level arrays and scalars have the same
        // enumerable property semantics as file mode.
        let data = if data.as_object().is_some() {
            data
        } else {
            StorageDocument::from_data(data.entries()?.into_iter().collect())
        };
        let payload = document_payload(&data);
        if let Err(error) = self.keyring.write_payload(payload.as_deref()).await {
            let auth_error = self.keyring.auth_error(error.clone(), false);
            let rollback = self.rollback(original.as_deref(), lock).await;
            if allow_fallback && is_backend_unavailable(&auth_error) && rollback.is_ok() {
                check_lock(lock, signal)?;
                self.unavailable(&error);
                return self.file.write_current(&data.to_json_string());
            }
            let auth_error = if allow_fallback && is_backend_unavailable(&auth_error) {
                auth_error.with_error_code("keyring_unavailable")
            } else {
                auth_error
            };
            return Err(attach_rollback_error(auth_error, rollback));
        }

        let commit = async {
            let readback = self.get_payload(signal).await?;
            if !matches!(readback, Ok(ref bytes) if bytes == &payload) {
                let mut error = self.keyring.auth_error(KeyringError::VerifyFailed, false);
                if let Err(reason) = readback {
                    error = error.with_cause(self.keyring.auth_error(reason, true));
                }
                return Err(error);
            }
            check_lock(lock, signal)?;
            update_file_restore_marker(self.keyring.path(), payload.is_some())?;
            if plaintext_exists {
                let path = Path::new(self.file.path());
                match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_auth_error("unlink", path, error)),
                }
            }
            Ok(())
        }
        .await;

        match commit {
            Ok(()) => Ok(()),
            Err(error) => Err(attach_rollback_error(
                error,
                self.rollback(original.as_deref(), lock).await,
            )),
        }
    }

    async fn rollback(
        &self,
        original: Option<&str>,
        lock: &AsyncLockGuard,
    ) -> Result<(), AuthError> {
        check_lock(lock, None)?;
        self.keyring
            .write_payload(original)
            .await
            .map_err(|error| self.keyring.auth_error(error, false))
    }
}

fn attach_rollback_error(error: AuthError, rollback: Result<(), AuthError>) -> AuthError {
    match rollback {
        Ok(()) => error,
        Err(rollback_error) => error.with_cause(rollback_error),
    }
}

#[async_trait]
impl CredentialStore for AutoAuthStorage {
    async fn read(
        &self,
        provider: &str,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let signal = options.signal.as_ref();
        self.snapshot(signal, true)
            .await?
            .data
            .read_credential_with_commands(
                provider,
                signal,
                !self.read_only,
                self.keyring.command_policy,
            )
            .await
    }

    async fn list(&self, options: AuthOperationOptions) -> Result<Vec<CredentialInfo>, AuthError> {
        let signal = options.signal.as_ref();
        let snapshot = self.snapshot(signal, true).await?;
        throw_if_aborted_opt(signal)?;
        snapshot.data.list_credentials()
    }

    async fn modify(
        &self,
        provider: &str,
        f: CredentialModifyFn,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        check_writable(self.read_only)?;
        let signal = options.signal.as_ref();
        let lock = self.keyring.lock_for_write(signal).await?;
        let mut snapshot = self.snapshot(signal, true).await?;
        let current = snapshot.data.stored_credential(provider)?;
        check_lock(&lock, signal)?;
        let next = f(current.clone()).await?;
        check_lock(&lock, signal)?;
        let Some(next) = next else {
            return Ok(current);
        };
        snapshot.data = snapshot.data.set_credential(provider, &next)?;
        self.persist(snapshot, true, &lock, signal).await?;
        Ok(Some(next))
    }

    async fn delete(&self, provider: &str, options: AuthOperationOptions) -> Result<(), AuthError> {
        check_writable(self.read_only)?;
        let signal = options.signal.as_ref();
        let lock = self.keyring.lock_for_write(signal).await?;
        let mut snapshot = self.snapshot(signal, false).await?;
        snapshot.data.delete(provider)?;
        if matches!(
            snapshot.keyring,
            Destination::File(KeyringError::Unavailable(_))
        ) {
            check_lock(&lock, signal)?;
            if snapshot.plaintext_exists {
                write_private_file(
                    Path::new(self.file.path()),
                    snapshot.data.to_json_string().as_bytes(),
                )?;
            }
            return Ok(());
        }
        self.persist(snapshot, false, &lock, signal).await
    }
}
