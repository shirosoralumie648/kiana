#[path = "support/keyring.rs"]
mod directory_keyring;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(unix)]
use std::process::ExitStatus;
use std::sync::Arc;

use directory_keyring::DirectoryKeyring;
use kiana_ai::auth::types::{ApiKeyCredential, Credential, CredentialStore};
use kiana_config::auth::keyring::{
    AutoAuthStorage, ConfiguredCredentialStore, KeyringBackend, KeyringError, KeyringKey,
};
#[cfg(unix)]
use kiana_config::auth::lock::{LockOptions, try_lock_sync};
use kiana_config::settings::{CredentialsStoreMode, Settings, SettingsManager};
use kiana_json::js_object::{stringify, stringify_pretty};
use serde_json::{Value, json};
use tempfile::TempDir;

const FALLBACK_WARNING: &str = "keyring unavailable: directory-keyring: backend offline";
const MERGED_WARNING: &str = "credentials diverged: merged plaintext and keyring";

struct Fixture {
    dir: TempDir,
    path: PathBuf,
    backend: Arc<DirectoryKeyring>,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("auth.json");
        let backend = Arc::new(DirectoryKeyring::new(&dir.path().join("keyring")));
        Self { dir, path, backend }
    }

    fn auto(&self) -> AutoAuthStorage {
        AutoAuthStorage::new(self.path.to_str().unwrap(), self.backend.clone())
    }

    async fn configured(&self, mode: CredentialsStoreMode) -> ConfiguredCredentialStore {
        ConfiguredCredentialStore::new(
            self.path.to_str().unwrap(),
            mode,
            false,
            Some(self.backend.clone()),
            None,
        )
        .await
        .unwrap()
    }

    fn write_plaintext(&self, value: &Value) -> String {
        let bytes = stringify_pretty(value, 2);
        fs::write(&self.path, &bytes).unwrap();
        bytes
    }

    async fn payload(&self) -> Option<String> {
        self.backend
            .get(&KeyringKey::for_auth_path(&self.path))
            .await
            .unwrap()
    }

    fn child(&self, name: &str) -> Command {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", test_name!(name)])
            .current_dir(self.dir.path())
            .env("KIANA_TEST_AUTH_PATH", &self.path)
            .env("KIANA_TEST_KEYRING_DIR", self.dir.path().join("keyring"));
        child
    }

    #[cfg(unix)]
    fn crash_migration(&self, crash_hook: &str) -> ExitStatus {
        self.child("crash_child_mid_auto_migration")
            .env("KIANA_TEST_CRASH_CHILD", "1")
            .env_remove("KIANA_TEST_CRASH_BEFORE_DELETE")
            .env_remove("KIANA_TEST_CRASH_BEFORE_KEYRING_WRITE")
            .env(crash_hook, "1")
            .status()
            .unwrap()
    }
}

fn api_key(key: &str) -> Credential {
    Credential::ApiKey(ApiKeyCredential {
        key: Some(key.to_owned()),
        ..Default::default()
    })
}

async fn put(store: &dyn CredentialStore, provider: &str, key: &str) {
    let credential = api_key(key);
    assert_eq!(
        store
            .modify(
                provider,
                Box::new(move |_| Box::pin(async move { Ok(Some(credential)) })),
                Default::default(),
            )
            .await
            .unwrap(),
        Some(api_key(key))
    );
}

async fn assert_key(store: &dyn CredentialStore, provider: &str, key: &str) {
    assert_eq!(
        store.read(provider, Default::default()).await.unwrap(),
        Some(api_key(key))
    );
}

fn old_credentials() -> Value {
    json!({
        "openai": {"type": "api_key", "key": "original"},
        "anthropic": {"type": "api_key", "key": "second"},
    })
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[tokio::test]
async fn default_store_remains_plaintext_file() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let tools = fixture.dir.path().join("bin");
    fs::create_dir(&tools).unwrap();
    for tool in ["security", "secret-tool"] {
        let path = tools.join(tool);
        fs::write(&path, "#!/bin/sh\nprintf called >> keyring-calls\nexit 1\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let result = fixture
        .child("default_store_child")
        .env("KIANA_TEST_DEFAULT_CHILD", "1")
        .env("PATH", tools)
        .status()
        .unwrap();
    assert!(result.success());
    assert!(!fixture.dir.path().join("keyring-calls").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn default_store_child() {
    use std::os::unix::fs::PermissionsExt;

    if std::env::var("KIANA_TEST_DEFAULT_CHILD").as_deref() != Ok("1") {
        return;
    }
    let path = PathBuf::from(std::env::var_os("KIANA_TEST_AUTH_PATH").unwrap());
    for (index, value) in [json!({}), json!({"credentials": {"store": "file"}})]
        .into_iter()
        .enumerate()
    {
        if index == 1 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let settings: Settings = serde_json::from_value(value).unwrap();
        let manager = SettingsManager::in_memory(settings);
        assert_eq!(manager.get_credentials_store(), CredentialsStoreMode::File);
        let store = ConfiguredCredentialStore::new(
            path.to_str().unwrap(),
            manager.get_credentials_store(),
            false,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(store.effective_store(), CredentialsStoreMode::File);
        assert!(store.warnings().is_empty());
        put(store.store().as_ref(), "openai", "test-key").await;
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            stringify_pretty(
                &json!({"openai": {"type": "api_key", "key": "test-key"}}),
                2
            )
        );
        assert_eq!(mode(&path), 0o600);
    }
}

#[tokio::test]
async fn auto_mode_migrates_then_deletes_plaintext() {
    let fixture = Fixture::new();
    let mut expected = old_credentials();
    fixture.write_plaintext(&expected);

    let store = fixture.auto();
    put(&store, "google", "third").await;

    expected["google"] = json!({"type": "api_key", "key": "third"});
    assert!(!fixture.path.exists());
    assert_eq!(fixture.payload().await.unwrap(), stringify(&expected));
    let reads = fixture.backend.reads();
    assert_key(&store, "google", "third").await;
    assert_eq!(fixture.backend.reads(), reads + 1);
    assert!(store.warnings().is_empty());
    assert_eq!(store.effective_store(), CredentialsStoreMode::Keyring);
}

#[tokio::test]
async fn auto_mode_keeps_plaintext_when_readback_mismatch() {
    let fixture = Fixture::new();
    let original = fixture.write_plaintext(&old_credentials());
    let previous = stringify(&json!({"google": {"type": "api_key", "key": "old"}}));
    let key = KeyringKey::for_auth_path(&fixture.path);
    // Cover both restoration of the previous payload and clearing a previously absent entry.
    for previous in [Some(previous.as_str()), None] {
        match previous {
            Some(bytes) => fixture.backend.set(&key, bytes).await.unwrap(),
            None => fixture.backend.delete(&key).await.unwrap(),
        }
        fixture.backend.corrupt_next_write();
        let store = fixture.auto();
        let error = store
            .modify(
                "google",
                Box::new(|_| Box::pin(async { Ok(Some(api_key("changed"))) })),
                Default::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.error_code.as_deref(), Some("keyring_verify_failed"));
        assert_eq!(fs::read_to_string(&fixture.path).unwrap(), original);
        assert_eq!(fixture.payload().await.as_deref(), previous);
        assert_key(&store, "openai", "original").await;
    }
}

#[tokio::test]
async fn auto_falls_back_to_file_with_warning() {
    let fixture = Fixture::new();
    fixture.backend.set_unavailable(true);
    let store = fixture.configured(CredentialsStoreMode::Auto).await;
    let credentials = store.store();

    assert!(
        credentials
            .list(Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!fixture.path.exists());
    put(credentials.as_ref(), "openai", "local").await;
    assert_key(credentials.as_ref(), "openai", "local").await;
    assert!(fixture.path.is_file());
    assert_eq!(fixture.backend.writes(), 0);
    assert_eq!(store.warnings(), [FALLBACK_WARNING]);
    assert_eq!(store.effective_store(), CredentialsStoreMode::File);

    fixture.backend.set_unavailable(false);
    put(credentials.as_ref(), "google", "recover").await;
    assert_key(credentials.as_ref(), "openai", "local").await;
    assert!(!fixture.path.exists());
    assert_eq!(store.effective_store(), CredentialsStoreMode::Keyring);
    assert_eq!(store.warnings(), [FALLBACK_WARNING]);
}

#[tokio::test]
async fn auto_fallback_does_not_delete_existing_plaintext() {
    let fixture = Fixture::new();
    fixture.backend.set_unavailable(true);
    let mut expected = old_credentials();
    fixture.write_plaintext(&expected);
    let store = fixture.auto();

    assert_key(&store, "anthropic", "second").await;
    put(&store, "google", "new").await;
    expected["google"] = json!({"type": "api_key", "key": "new"});
    assert_eq!(
        fs::read_to_string(&fixture.path).unwrap(),
        stringify_pretty(&expected, 2)
    );
    #[cfg(unix)]
    assert_eq!(mode(&fixture.path), 0o600);
    assert_eq!(store.warnings(), [FALLBACK_WARNING]);
}

#[tokio::test]
async fn unavailable_keyring_allows_deleting_a_plaintext_credential() {
    let fixture = Fixture::new();
    fixture.write_plaintext(&old_credentials());
    fixture.backend.set_unavailable(true);

    let store = fixture.auto();
    store.delete("anthropic", Default::default()).await.unwrap();
    assert_eq!(
        kiana_json::parse(&fs::read_to_string(&fixture.path).unwrap()).unwrap(),
        json!({"openai": old_credentials()["openai"]})
    );
    assert_eq!(fixture.backend.writes(), 0);
    assert_eq!(store.effective_store(), CredentialsStoreMode::File);
}

#[tokio::test]
async fn a_transient_or_unclassified_keyring_failure_preserves_plaintext_on_delete() {
    for error in [
        KeyringError::Locked,
        KeyringError::Timeout,
        KeyringError::BackendError("test backend failure".into()),
    ] {
        let fixture = Fixture::new();
        let original = fixture.write_plaintext(&old_credentials());
        let code = error.code();
        fixture.backend.fail_with(error);
        let store = fixture.auto();

        let result = store.delete("anthropic", Default::default()).await;
        assert_eq!(result.unwrap_err().error_code.as_deref(), Some(code));
        assert_eq!(fs::read_to_string(&fixture.path).unwrap(), original);
        assert_eq!(fixture.backend.writes(), 0);
    }
}

#[tokio::test]
async fn ephemeral_mode_is_process_local() {
    let fixture = Fixture::new();
    let store = fixture.configured(CredentialsStoreMode::Ephemeral).await;
    let credentials = store.store();
    put(credentials.as_ref(), "openai", "only here").await;
    assert_key(store.store().as_ref(), "openai", "only here").await;
    assert_eq!(store.effective_store(), CredentialsStoreMode::Ephemeral);
    assert!(!fixture.path.exists());
    assert_eq!(fixture.backend.reads(), 0);
    assert_eq!(fixture.backend.writes(), 0);
    assert!(
        fs::read_dir(fixture.dir.path().join("keyring"))
            .unwrap()
            .next()
            .is_none()
    );

    let result = fixture
        .child("ephemeral_mode_child")
        .env("KIANA_TEST_EPHEMERAL_CHILD", "1")
        .status()
        .unwrap();
    assert!(result.success());
    credentials
        .delete("openai", Default::default())
        .await
        .unwrap();
    assert!(
        credentials
            .list(Default::default())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn session_model_runtime_selects_credentials_after_settings_reload() {
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };

    let fixture = Fixture::new();
    let settings = SettingsManager::in_memory(Settings::default());
    let path = fixture.path.to_str().unwrap().to_owned();
    ModelRuntime::with_credential_settings(path.clone(), settings.clone(), async {
        settings.set_cli_overrides(json!({"credentials": {"store": "ephemeral"}}));
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            auth_path: Some(path),
            models_path: ModelsPathOption::Disabled,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(
            runtime
                .list_credentials(Default::default())
                .await
                .unwrap()
                .is_empty()
        );
    })
    .await;
    assert!(!fixture.path.exists());
}

#[tokio::test]
async fn ephemeral_mode_child() {
    if std::env::var("KIANA_TEST_EPHEMERAL_CHILD").as_deref() != Ok("1") {
        return;
    }
    let path = std::env::var("KIANA_TEST_AUTH_PATH").unwrap();
    let store = ConfiguredCredentialStore::new(
        &path,
        CredentialsStoreMode::Ephemeral,
        false,
        Some(Arc::new(DirectoryKeyring::from_child_env())),
        None,
    )
    .await
    .unwrap();
    assert_eq!(store.effective_store(), CredentialsStoreMode::Ephemeral);
    assert!(
        store
            .store()
            .list(Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!Path::new(&path).exists());
}

#[tokio::test]
async fn migration_preserves_unknown_entries_verbatim() {
    let fixture = Fixture::new();
    let legacy = json!({
        "unknown-provider": {"type": "future-type", "opaque": 1e5, "tags": ["a", "b"]},
        "openai": {"type": "oauth", "expires": "0", "access": "a", "refresh": "r", "extra": true},
        "empty": {},
        "scalar": "legacy",
        "null": null,
        "array": [true, 3, {}],
    });
    fixture.write_plaintext(&legacy);
    fixture
        .auto()
        .delete("missing", Default::default())
        .await
        .unwrap();
    assert_eq!(fixture.payload().await.unwrap(), stringify(&legacy));
    assert!(!fixture.path.exists());
}

#[tokio::test]
async fn switching_back_to_file_restores_from_keyring() {
    for existing in [false, true] {
        let fixture = Fixture::new();
        fixture.write_plaintext(&old_credentials());
        put(&fixture.auto(), "google", "third").await;
        let payload = fixture.payload().await.unwrap();
        assert!(!fixture.path.exists());

        let manual = existing.then(|| fixture.write_plaintext(&old_credentials()));
        let store = fixture.configured(CredentialsStoreMode::File).await;
        assert_eq!(store.effective_store(), CredentialsStoreMode::File);
        assert_eq!(
            fs::read_to_string(&fixture.path).unwrap(),
            *manual.as_ref().unwrap_or(&payload)
        );
        assert_key(store.store().as_ref(), "openai", "original").await;
        assert_eq!(fixture.payload().await.unwrap(), payload);
        if existing {
            assert_eq!(
                store.warnings(),
                ["credentials diverged: kept plaintext file"]
            );
        } else {
            #[cfg(unix)]
            assert_eq!(mode(&fixture.path), 0o600);
            assert_key(store.store().as_ref(), "google", "third").await;
            assert_eq!(store.warnings(), ["restored credentials from keyring"]);
        }
        let reads = fixture.backend.reads();
        let reopened = fixture.configured(CredentialsStoreMode::File).await;
        assert!(reopened.warnings().is_empty());
        assert_eq!(fixture.backend.reads(), reads);
    }
}

#[tokio::test]
async fn crash_child_mid_auto_migration() {
    if std::env::var("KIANA_TEST_CRASH_CHILD").as_deref() != Ok("1") {
        return;
    }
    let path = std::env::var("KIANA_TEST_AUTH_PATH").unwrap();
    let store = AutoAuthStorage::new(&path, Arc::new(DirectoryKeyring::from_child_env()));
    put(&store, "openai", "child update").await;
    panic!("the child did not abort at its configured write boundary");
}

#[cfg(unix)]
#[tokio::test]
async fn crash_mid_auto_migration_recovers_on_next_read() {
    let expected = stringify(&old_credentials());
    for _ in 0..2 {
        let fixture = Fixture::new();
        let original = fixture.write_plaintext(&old_credentials());
        let child = fixture.crash_migration("KIANA_TEST_CRASH_BEFORE_DELETE");
        assert_eq!(child.code(), None);
        assert_eq!(fs::read_to_string(&fixture.path).unwrap(), original);
        let mut child_data = old_credentials();
        child_data["openai"]["key"] = json!("child update");
        assert_eq!(fixture.payload().await.unwrap(), stringify(&child_data));

        let store = fixture.auto();
        assert_key(&store, "openai", "original").await;
        assert_key(&store, "anthropic", "second").await;
        assert_eq!(store.warnings(), [MERGED_WARNING]);

        let lockfile = fixture.path.with_extension("json.lockfile");
        assert!(lockfile.is_file());
        assert!(try_lock_sync(&fixture.path, &LockOptions::sync_default()).is_ok());
        put(&store, "openai", "original").await;
        assert!(!fixture.path.exists());
        assert!(lockfile.is_file());
        assert_eq!(fixture.payload().await.unwrap(), expected);
        put(&store, "openai", "original").await;
        assert_eq!(fixture.payload().await.unwrap(), expected);
        assert_eq!(store.warnings(), [MERGED_WARNING]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn crash_before_keyring_write_keeps_plaintext_usable() {
    let fixture = Fixture::new();
    let original = fixture.write_plaintext(&old_credentials());
    let child = fixture.crash_migration("KIANA_TEST_CRASH_BEFORE_KEYRING_WRITE");
    assert_eq!(child.code(), None);
    assert_eq!(fs::read_to_string(&fixture.path).unwrap(), original);
    assert_eq!(fixture.payload().await, None);

    let store = fixture.auto();
    assert_key(&store, "openai", "original").await;
    assert_key(&store, "anthropic", "second").await;
    assert!(store.warnings().is_empty());
    assert!(!fixture.dir.path().join("auth.json.keyring").exists());
}

#[tokio::test]
async fn locked_delete_requires_retry_after_restart() {
    let fixture = Fixture::new();
    put(&fixture.auto(), "provider", "stored").await;
    fixture
        .backend
        .locked
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        fixture
            .auto()
            .delete("provider", Default::default())
            .await
            .unwrap_err()
            .error_code
            .as_deref(),
        Some("keyring_locked")
    );
    fixture
        .backend
        .locked
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let restarted = fixture.auto();
    assert_key(&restarted, "provider", "stored").await;
    restarted
        .delete("provider", Default::default())
        .await
        .unwrap();
    assert!(
        fixture
            .auto()
            .read("provider", Default::default())
            .await
            .unwrap()
            .is_none()
    );
}
