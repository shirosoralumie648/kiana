//! Process-local credentials with the same document semantics as file storage.

use async_trait::async_trait;
use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore,
};
use tokio::sync::Mutex;

use super::{check_writable, with_read_signal};
use crate::auth::storage::{StorageDocument, throw_if_aborted_opt};

#[derive(Default)]
pub struct EphemeralAuthStorage {
    data: Mutex<StorageDocument>,
    read_only: bool,
}

impl EphemeralAuthStorage {
    pub(super) fn new(read_only: bool) -> Self {
        Self {
            read_only,
            ..Self::default()
        }
    }
}

#[async_trait]
impl CredentialStore for EphemeralAuthStorage {
    async fn read(
        &self,
        provider: &str,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let signal = options.signal.as_ref();
        let data = with_read_signal(self.data.lock(), signal).await?.clone();
        data.read_credential_with_commands(provider, signal, !self.read_only, Default::default())
            .await
    }

    async fn list(&self, options: AuthOperationOptions) -> Result<Vec<CredentialInfo>, AuthError> {
        let signal = options.signal.as_ref();
        let data = with_read_signal(self.data.lock(), signal).await?;
        throw_if_aborted_opt(signal)?;
        data.list_credentials()
    }

    async fn modify(
        &self,
        provider: &str,
        f: CredentialModifyFn,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        check_writable(self.read_only)?;
        let signal = options.signal.as_ref();
        let mut data = with_read_signal(self.data.lock(), signal).await?;
        let current = data.stored_credential(provider)?;
        throw_if_aborted_opt(signal)?;
        let next = f(current.clone()).await?;
        throw_if_aborted_opt(signal)?;
        if let Some(next) = next {
            *data = data.set_credential(provider, &next)?;
            Ok(Some(next))
        } else {
            Ok(current)
        }
    }

    async fn delete(&self, provider: &str, options: AuthOperationOptions) -> Result<(), AuthError> {
        check_writable(self.read_only)?;
        let signal = options.signal.as_ref();
        let mut data = with_read_signal(self.data.lock(), signal).await?;
        throw_if_aborted_opt(signal)?;
        data.delete(provider)
    }
}
