//! Windows Credential Manager generic credentials.

use std::ptr::{self, NonNull};

use async_trait::async_trait;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND, GetLastError, WIN32_ERROR,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredDeleteW, CredFree, CredReadW, CredWriteW,
};

use super::chunked::{self, EntryStore};
use super::{KeyringBackend, KeyringError, KeyringKey};

pub(super) struct WindowsCredentials;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn target(key: &KeyringKey) -> Vec<u16> {
    wide(&format!("{}/{}", key.service(), key.account()))
}

fn platform_error(operation: &str, code: WIN32_ERROR) -> KeyringError {
    let message = format!("{operation} failed (Windows error {code})");
    match code {
        ERROR_NO_SUCH_LOGON_SESSION => KeyringError::Unavailable(message),
        ERROR_ACCESS_DENIED => KeyringError::Locked,
        _ => KeyringError::BackendError(message),
    }
}

struct CredentialBuffer(NonNull<CREDENTIALW>);

impl Drop for CredentialBuffer {
    fn drop(&mut self) {
        // SAFETY: CredReadW allocated the returned buffer. It must be freed once with CredFree.
        unsafe { CredFree(self.0.as_ptr().cast()) };
    }
}

fn read_entry(key: &KeyringKey) -> Result<Option<String>, KeyringError> {
    let target = target(key);
    let mut raw = ptr::null_mut();
    // SAFETY: target is nul terminated and raw is valid for the single output pointer.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        // SAFETY: this obtains the thread-local error immediately after the failed API call.
        let code = unsafe { GetLastError() };
        return if code == ERROR_NOT_FOUND {
            Ok(None)
        } else {
            Err(platform_error("CredReadW", code))
        };
    }
    let buffer = CredentialBuffer(NonNull::new(raw).ok_or(KeyringError::VerifyFailed)?);
    // SAFETY: CredReadW succeeded, and buffer keeps the returned allocation live.
    let record = unsafe { buffer.0.as_ref() };
    let size = record.CredentialBlobSize;
    if size == 0 || size > CRED_MAX_CREDENTIAL_BLOB_SIZE || record.CredentialBlob.is_null() {
        return Err(KeyringError::VerifyFailed);
    }
    // SAFETY: Windows supplies a blob of CredentialBlobSize bytes within the live allocation.
    let blob = unsafe { std::slice::from_raw_parts(record.CredentialBlob, size as usize) };
    std::str::from_utf8(blob)
        .map(|value| Some(value.to_owned()))
        .map_err(|_| KeyringError::BackendError("Keyring payload is not UTF-8".into()))
}

fn write_entry(key: &KeyringKey, value: &str) -> Result<(), KeyringError> {
    let size = u32::try_from(value.len()).map_err(|_| KeyringError::VerifyFailed)?;
    if size == 0 || size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
        return Err(KeyringError::VerifyFailed);
    }
    let mut target = target(key);
    let mut username = wide(key.account());
    let record = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: size,
        CredentialBlob: value.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: username.as_mut_ptr(),
        ..CREDENTIALW::default()
    };
    // SAFETY: CredWriteW borrows the record and buffers as input for this call. The target and
    // username are nul terminated, and value is live for CredentialBlobSize bytes.
    if unsafe { CredWriteW(&record, 0) } == 0 {
        // SAFETY: this obtains the thread-local error immediately after the failed API call.
        return Err(platform_error("CredWriteW", unsafe { GetLastError() }));
    }
    Ok(())
}

fn delete_entry(key: &KeyringKey) -> Result<(), KeyringError> {
    let target = target(key);
    // SAFETY: target is a live nul-terminated UTF-16 buffer.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        // SAFETY: this obtains the thread-local error immediately after the failed API call.
        let code = unsafe { GetLastError() };
        if code != ERROR_NOT_FOUND {
            return Err(platform_error("CredDeleteW", code));
        }
    }
    Ok(())
}

#[async_trait]
impl EntryStore for WindowsCredentials {
    const ENTRY_LIMIT: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize;

    async fn read_entry(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        read_entry(key)
    }

    async fn write_entry(&self, key: &KeyringKey, value: &str) -> Result<(), KeyringError> {
        write_entry(key, value)
    }

    async fn delete_entry(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        delete_entry(key)
    }
}

#[async_trait]
impl KeyringBackend for WindowsCredentials {
    fn name(&self) -> &str {
        "Windows Credential Manager"
    }

    fn unavailable_hint(&self) -> &'static str {
        "Use a Windows session with access to Credential Manager or set credentials.store=file."
    }

    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        chunked::read_payload(self, key).await
    }

    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError> {
        chunked::write_payload(self, key, payload).await
    }

    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        chunked::delete_payload(self, key).await
    }
}
