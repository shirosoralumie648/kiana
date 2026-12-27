//! Process-local credentials and startup policy for `--ephemeral`.

use std::sync::{Arc, Mutex, MutexGuard};
use std::{
    fmt,
    future::Future,
    io::Read,
    ops::{Deref, DerefMut},
};

use async_trait::async_trait;
use indexmap::IndexMap;
use kiana_ai::auth::types::{
    AuthError, AuthOperationOptions, Credential, CredentialInfo, CredentialModifyFn,
    CredentialStore, throw_if_aborted,
};
use kiana_config::cloud_sync::TelemetryPrivacyTier;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use serde_json::Value;

use crate::cli::args::{Args, parse_args};

/// Persistence policy for a temporary CLI session.
pub struct EphemeralPolicy;

impl EphemeralPolicy {
    /// Temporary sessions do not send telemetry.
    pub const TELEMETRY_TIER: TelemetryPrivacyTier = TelemetryPrivacyTier::Off;

    pub(crate) fn requested(args: &[String]) -> bool {
        args.iter().any(|arg| arg == "--ephemeral") && parse_args(args).ephemeral
    }

    /// Disable environment-controlled telemetry for a temporary CLI process.
    ///
    /// # Safety
    /// Call this before starting any threads. The binary owns its process environment until exit.
    #[expect(
        clippy::disallowed_methods,
        reason = "启动最早期、尚未起线程/运行时，按 R09 环境注册表一次性设置 KIANA_TELEMETRY=0"
    )]
    pub unsafe fn configure_process(args: &[String]) {
        if Self::requested(args) {
            // SAFETY: the caller guarantees single-threaded startup.
            unsafe { std::env::set_var("KIANA_TELEMETRY", "0") };
        }
    }

    pub(crate) fn apply_args(args: &mut Args) {
        args.no_session = true;
        args.memory = Some(false);
        args.no_extensions = true;
        args.no_mcp = true;
        args.no_tools = true;
        args.no_context_files = true;
        args.no_skills = true;
        args.no_prompt_templates = true;
        args.no_themes = true;
        args.tools = None;
        args.extensions = None;
        args.skills = None;
        args.prompt_templates = None;
        args.themes = None;
        args.use_theme = None;
        args.agents = None;
        args.project_trust_override = Some(false);
    }

    pub(crate) fn blocked_print_command(text: &str) -> Option<&str> {
        use kiana_session::integrations::commands::is_integration_command;

        let name = text.split_whitespace().next()?.strip_prefix('/')?;
        (matches!(name, "agents" | "restore" | "sandbox" | "work") || is_integration_command(name))
            .then_some(name)
    }

    pub(crate) fn runtime_settings(settings: &SettingsManager) -> SettingsManager {
        let mut snapshot = settings.get_settings();
        snapshot.disable_all_hooks = Some(true);
        snapshot.packages = None;
        snapshot.extensions = None;
        snapshot.skills = None;
        snapshot.prompts = None;
        snapshot.themes = None;
        snapshot.theme = None;
        let settings = SettingsManager::in_memory_with_options(
            snapshot,
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );
        settings.set_cli_overrides(serde_json::json!({
            "credentials": { "store": "ephemeral" },
            "enableAnalytics": false,
            "enableInstallTelemetry": false,
            "telemetry": { "enabled": false, "contentCapture": false },
            "continuity": false,
            "cacheWarming": "off",
            "updates": { "check": false, "autoPrompt": false, "allowSelfUpdate": false }
        }));
        settings
    }
}

tokio::task_local! {
    static CREDENTIALS: Arc<TemporaryCredentials>;
}

/// Owns the temporary credential vault for one application invocation.
/// Secrets are never exported to the process environment.
#[derive(Default)]
pub struct EphemeralSessionGuard {
    credentials: Arc<TemporaryCredentials>,
}

impl EphemeralSessionGuard {
    pub(crate) async fn run<T>(&self, operation: impl Future<Output = T>) -> T {
        CREDENTIALS
            .scope(Arc::clone(&self.credentials), operation)
            .await
    }

    pub(crate) fn active_store() -> Option<Arc<dyn CredentialStore>> {
        CREDENTIALS
            .try_with(|store| Arc::clone(store) as Arc<dyn CredentialStore>)
            .ok()
    }

    pub(crate) async fn store_credential(
        provider: &str,
        credential: Credential,
    ) -> Result<(), AuthError> {
        let secret = SecretCredential(credential);
        let store = CREDENTIALS
            .try_with(Arc::clone)
            .map_err(|_| AuthError::new("Temporary session required"))?;
        let _write = store.writes.lock().await;
        let mut entries = store.lock_entries();
        let entries = entries
            .as_mut()
            .ok_or_else(|| AuthError::new("Temporary session closed"))?;
        entries.insert(provider.to_owned(), secret);
        Ok(())
    }
}

impl Drop for EphemeralSessionGuard {
    fn drop(&mut self) {
        self.credentials.lock_entries().take();
    }
}

struct SecretCredential(Credential);

pub(crate) fn clear_credential(credential: Credential) {
    drop(SecretCredential(credential));
}

impl Drop for SecretCredential {
    fn drop(&mut self) {
        let extra = match &mut self.0 {
            Credential::ApiKey(key) => {
                if let Some(key) = &mut key.key {
                    clear_secret(key);
                }
                if let Some(environment) = &mut key.env {
                    environment.values_mut().for_each(clear_secret);
                }
                &mut key.extra
            }
            Credential::OAuth(oauth) => {
                clear_secret(&mut oauth.access);
                clear_secret(&mut oauth.refresh);
                &mut oauth.extra
            }
        };
        extra.values_mut().for_each(clear_json_strings);
    }
}

fn clear_json_strings(value: &mut Value) {
    match value {
        Value::String(value) => clear_secret(value),
        Value::Array(values) => values.iter_mut().for_each(clear_json_strings),
        Value::Object(values) => values.values_mut().for_each(clear_json_strings),
        _ => {}
    }
}

pub(crate) fn clear_secret(value: &mut String) {
    let capacity = value.capacity();
    // SAFETY: the only writes through this pointer replace bytes with valid UTF-8 zeros.
    let bytes = unsafe { value.as_mut_vec().as_mut_ptr() };
    for offset in 0..capacity {
        // SAFETY: offset lies within the exclusively owned allocation, including spare capacity.
        unsafe { bytes.add(offset).write_volatile(0) };
    }
    value.clear();
}

pub(crate) fn clear_api_key_args(args: &mut [String]) {
    let mut args = args.iter_mut().peekable();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg.starts_with("--api-key=") || arg.starts_with("--api-key-stdin=") {
            clear_secret(arg);
        } else if arg == "--api-key"
            && let Some(value) = args.next_if(|value| !value.starts_with('-'))
        {
            clear_secret(value);
        }
    }
}

pub(crate) struct ProcessArgs(pub(crate) Vec<String>);

impl Deref for ProcessArgs {
    type Target = [String];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ProcessArgs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for ProcessArgs {
    fn drop(&mut self) {
        clear_api_key_args(self);
    }
}

/// An owned credential with redacted debug output and a volatile wipe on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub(crate) fn into_inner(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl Deref for SecretString {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        clear_secret(&mut self.0);
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadApiKeyError {
    #[error("Could not read the API key from stdin")]
    Read,
    #[error("api key is empty")]
    Empty,
    #[error("api key contains a control character")]
    ControlCharacter,
    #[error("API key from stdin is too long")]
    TooLong,
}

pub(crate) async fn read_api_key_from_stdin() -> Result<SecretString, ReadApiKeyError> {
    tokio::task::spawn_blocking(|| read_api_key(std::io::stdin().lock()))
        .await
        .map_err(|_| ReadApiKeyError::Read)?
}

fn read_api_key(input: impl Read) -> Result<SecretString, ReadApiKeyError> {
    const MAX_API_KEY_BYTES: usize = 16 * 1024;
    let mut input_key = SecretString(String::with_capacity(MAX_API_KEY_BYTES + 1));
    input
        .take((MAX_API_KEY_BYTES + 1) as u64)
        .read_to_string(&mut input_key.0)
        .map_err(|_| ReadApiKeyError::Read)?;
    if input_key.len() > MAX_API_KEY_BYTES {
        return Err(ReadApiKeyError::TooLong);
    }
    let key = kiana_json::js_trim(&input_key);
    if key.is_empty() {
        return Err(ReadApiKeyError::Empty);
    }
    if key.chars().any(char::is_control) {
        return Err(ReadApiKeyError::ControlCharacter);
    }
    Ok(key.to_owned().into())
}

type CredentialEntries = IndexMap<String, SecretCredential>;

struct TemporaryCredentials {
    entries: Mutex<Option<CredentialEntries>>,
    writes: tokio::sync::Mutex<()>,
}

impl Default for TemporaryCredentials {
    fn default() -> Self {
        Self {
            entries: Mutex::new(Some(IndexMap::new())),
            writes: tokio::sync::Mutex::new(()),
        }
    }
}

impl TemporaryCredentials {
    fn lock_entries(&self) -> MutexGuard<'_, Option<CredentialEntries>> {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    async fn lock_write(
        &self,
        options: &AuthOperationOptions,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>, AuthError> {
        let Some(signal) = options.signal.as_ref() else {
            return Ok(self.writes.lock().await);
        };
        let token = signal.token();
        let lock = tokio::select! {
            biased;
            () = token.cancelled() => return Err(throw_if_aborted(signal).expect_err("cancelled auth scope")),
            lock = self.writes.lock() => lock,
        };
        throw_if_aborted(signal)?;
        Ok(lock)
    }
}

fn check_cancellation(options: &AuthOperationOptions) -> Result<(), AuthError> {
    options.signal.as_ref().map_or(Ok(()), throw_if_aborted)
}

#[async_trait]
impl CredentialStore for TemporaryCredentials {
    async fn read(
        &self,
        provider_id: &str,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        check_cancellation(&options)?;
        Ok(self
            .lock_entries()
            .as_ref()
            .and_then(|entries| entries.get(provider_id).map(|secret| secret.0.clone())))
    }

    async fn list(&self, options: AuthOperationOptions) -> Result<Vec<CredentialInfo>, AuthError> {
        check_cancellation(&options)?;
        Ok(self
            .lock_entries()
            .iter()
            .flat_map(|entries| entries.iter())
            .map(|(provider_id, secret)| CredentialInfo {
                provider_id: provider_id.clone(),
                r#type: secret.0.type_(),
            })
            .collect())
    }

    async fn modify(
        &self,
        provider_id: &str,
        update: CredentialModifyFn,
        options: AuthOperationOptions,
    ) -> Result<Option<Credential>, AuthError> {
        let _write = self.lock_write(&options).await?;
        let current = self.read(provider_id, options.clone()).await?;
        let Some(next) = update(current).await?.map(SecretCredential) else {
            return self.read(provider_id, options).await;
        };
        check_cancellation(&options)?;
        let mut entries = self.lock_entries();
        let entries = entries
            .as_mut()
            .ok_or_else(|| AuthError::new("Temporary session closed"))?;
        let result = next.0.clone();
        entries.insert(provider_id.to_owned(), next);
        Ok(Some(result))
    }

    async fn delete(
        &self,
        provider_id: &str,
        options: AuthOperationOptions,
    ) -> Result<(), AuthError> {
        let _write = self.lock_write(&options).await?;
        if let Some(entries) = self.lock_entries().as_mut() {
            entries.shift_remove(provider_id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_sessions_disable_discovery_and_explicit_resource_loading() {
        let mut args = Args {
            skills: Some(vec!["local-skill".into()]),
            prompt_templates: Some(vec!["local-prompt".into()]),
            themes: Some(vec!["local-theme".into()]),
            use_theme: Some("local-theme".into()),
            agents: Some("local-agents".into()),
            ..Args::default()
        };
        EphemeralPolicy::apply_args(&mut args);
        assert!(args.no_context_files);
        assert!(args.no_skills);
        assert!(args.no_prompt_templates);
        assert!(args.no_themes);
        assert!(args.skills.is_none());
        assert!(args.prompt_templates.is_none());
        assert!(args.themes.is_none());
        assert!(args.use_theme.is_none());
        assert!(args.agents.is_none());
    }

    #[test]
    fn stdin_api_key_rejects_invalid_input() {
        let key = read_api_key(&b"  fixture-key\r\n"[..]).unwrap();
        assert_eq!(&*key, "fixture-key");
        assert!(matches!(
            read_api_key(&b"\n"[..]),
            Err(ReadApiKeyError::Empty)
        ));
        assert!(matches!(
            read_api_key(&b"one\ntwo"[..]),
            Err(ReadApiKeyError::ControlCharacter)
        ));
        assert!(matches!(
            read_api_key(&[0xff][..]),
            Err(ReadApiKeyError::Read)
        ));
        assert!(matches!(
            read_api_key(std::io::repeat(b'x')),
            Err(ReadApiKeyError::TooLong)
        ));
    }
}
