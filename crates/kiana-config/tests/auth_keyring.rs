//! 钥匙串存储验收，使用内存后端模拟整表读写、超时与并发。

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_ai::auth::types::{
    ApiKeyCredential, AuthOperationOptions, Credential, CredentialStore, OAuthCredential,
};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::auth::keyring::{KeyringBackend, KeyringError, KeyringKey};
use kiana_config::auth::lock::{LockOptions, try_lock_sync};
use kiana_config::auth::storage::AuthStorage;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::time::{Instant, advance};

#[derive(Default)]
struct BackendState {
    payloads: HashMap<String, String>,
    read_failure: Option<KeyringError>,
    write_failure: Option<KeyringError>,
    hang: bool,
    read_gate: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    reads: usize,
    writes: usize,
    deletes: usize,
}

#[derive(Default)]
struct FakeKeyringBackend {
    state: Mutex<BackendState>,
}

impl FakeKeyringBackend {
    fn counts(&self) -> (usize, usize, usize) {
        let state = self.state.lock().unwrap();
        (state.reads, state.writes, state.deletes)
    }

    fn hold_next_read(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state.lock().unwrap().read_gate = Some((started_tx, release_rx));
        (started_rx, release_tx)
    }
}

#[async_trait]
impl KeyringBackend for FakeKeyringBackend {
    fn name(&self) -> &str {
        "secret-tool (fake)"
    }

    fn unavailable_hint(&self) -> &'static str {
        "Install libsecret or set credentials.store=file."
    }

    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        let (payload, failure, hang, gate) = {
            let mut state = self.state.lock().unwrap();
            state.reads += 1;
            (
                state.payloads.get(key.service()).cloned(),
                state.read_failure.clone(),
                state.hang,
                state.read_gate.take(),
            )
        };
        if let Some((started, release)) = gate {
            let _ = started.send(());
            let _ = release.await;
        }
        if hang {
            std::future::pending().await
        } else if let Some(failure) = failure {
            Err(failure)
        } else {
            Ok(payload)
        }
    }

    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError> {
        let mut state = self.state.lock().unwrap();
        state.writes += 1;
        if let Some(failure) = state.write_failure.clone() {
            return Err(failure);
        }
        state.payloads.insert(key.service().into(), payload.into());
        Ok(())
    }

    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        let mut state = self.state.lock().unwrap();
        state.deletes += 1;
        state.payloads.remove(key.service());
        Ok(())
    }
}

fn options() -> AuthOperationOptions {
    AuthOperationOptions::default()
}

fn api_key(value: &str) -> Credential {
    Credential::ApiKey(ApiKeyCredential {
        key: Some(value.into()),
        env: None,
        extra: Default::default(),
    })
}

async fn put(store: &dyn CredentialStore, provider: &str, credential: Credential) {
    store
        .modify(
            provider,
            Box::new(|_| Box::pin(async move { Ok(Some(credential)) })),
            options(),
        )
        .await
        .unwrap();
}

fn store_at(path: &Path, backend: &Arc<FakeKeyringBackend>) -> AuthStorage {
    AuthStorage::with_keyring_backend(path.to_str().unwrap(), backend.clone())
}

fn setup() -> (TempDir, AuthStorage, Arc<FakeKeyringBackend>, KeyringKey) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("agent/auth.json");
    let backend = Arc::new(FakeKeyringBackend::default());
    let store = store_at(&path, &backend);
    let key = KeyringKey::for_auth_path(&path);
    (root, store, backend, key)
}

#[tokio::test]
async fn keyring_roundtrip_uses_kiana_json_bytes() {
    let (_root, store, backend, key) = setup();
    let file_root = tempfile::tempdir().unwrap();
    let file_path = file_root.path().join("auth.json");
    let file = AuthStorage::create(file_path.to_str().unwrap());
    let initial = r#"{"legacy":{"type":"unrecognized","future":{"6":"six","1":"one"}},"raw":7}"#;
    backend
        .state
        .lock()
        .unwrap()
        .payloads
        .insert(key.service().into(), initial.into());
    fs::write(&file_path, initial).unwrap();

    let Credential::ApiKey(mut api) = api_key("测试-key-\n") else {
        unreachable!();
    };
    api.extra
        .insert("futureField".into(), json!({"active": true}));
    let api = Credential::ApiKey(api);
    let oauth = Credential::OAuth(OAuthCredential::new("access", "refresh", 1234.0));
    for storage in [&store, &file] {
        put(storage, "zeta", api.clone()).await;
        put(storage, "alpha", oauth.clone()).await;
    }

    let payload = backend.state.lock().unwrap().payloads[key.service()].clone();
    let expected = kiana_json::js_object::stringify(
        &kiana_json::js_parse::parse(&fs::read_to_string(file_path).unwrap()).unwrap(),
    );
    assert_eq!(payload, expected);
    assert!(!payload.contains('\n'));
    assert!(payload.starts_with(
        r#"{"legacy":{"type":"unrecognized","future":{"1":"one","6":"six"}},"raw":7,"zeta":"#
    ));

    let fresh = AuthStorage::with_keyring_backend(store.path().unwrap(), backend.clone());
    let list = fresh.list(options()).await.unwrap();
    assert_eq!(list, file.list(options()).await.unwrap());
    assert_eq!(
        list.iter()
            .map(|entry| entry.provider_id.as_str())
            .collect::<Vec<_>>(),
        ["zeta", "alpha"],
    );
    for provider in ["zeta", "alpha", "legacy", "raw", "absent"] {
        assert_eq!(
            fresh.read(provider, options()).await.unwrap(),
            file.read(provider, options()).await.unwrap()
        );
    }
    assert_eq!(fresh.read("zeta", options()).await.unwrap(), Some(api));
    assert_eq!(fresh.read("alpha", options()).await.unwrap(), Some(oauth));
}

#[tokio::test]
async fn keyring_never_writes_auth_json() {
    let (_root, store, backend, _) = setup();
    let path = store.path().unwrap();
    let target = Path::new(path).to_owned();
    assert!(!Path::new(path).parent().unwrap().exists());
    assert!(store.list_credentials(&options()).await.unwrap().is_empty());
    assert!(!Path::new(path).parent().unwrap().exists());

    store
        .modify_credential(
            "provider",
            Box::new(move |_| {
                Box::pin(async move {
                    assert!(
                        try_lock_sync(&target, &LockOptions::sync_default())
                            .unwrap_err()
                            .is_locked()
                    );
                    Ok(Some(api_key("first")))
                })
            }),
            &options(),
        )
        .await
        .unwrap();
    assert!(!Path::new(path).exists());
    assert!(!Path::new(&format!("{path}.lock")).exists());
    assert!(Path::new(&format!("{path}.lockfile")).is_file());
    assert!(try_lock_sync(Path::new(path), &LockOptions::sync_default()).is_ok());

    // 已存在的明文也不会被读取、修复或删除。
    fs::write(path, "invalid JSON".as_bytes()).unwrap();
    assert_eq!(
        store.read_credential("provider", &options()).await.unwrap(),
        Some(api_key("first"))
    );
    store
        .delete_credential("provider", &options())
        .await
        .unwrap();
    assert_eq!(backend.counts().2, 1);
    assert_eq!(fs::read(path).unwrap(), b"invalid JSON");
}

#[tokio::test]
async fn keyring_mode_errors_when_backend_unavailable() {
    for reason in ["Could not start command", "Command failed (exit status: 1)"] {
        let (_root, store, backend, _) = setup();
        backend.state.lock().unwrap().read_failure = Some(KeyringError::Unavailable(reason.into()));
        let read = store.read("provider", options()).await.unwrap_err();
        let list = store.list(options()).await.unwrap_err();
        assert_eq!(read, list);
        assert_eq!(read.error_code.as_deref(), Some("keyring_unavailable"));
        for text in ["secret-tool", reason, "libsecret", "credentials.store=file"] {
            assert!(read.message.contains(text));
        }
        assert_eq!(backend.counts(), (1, 0, 0));
        assert!(!Path::new(store.path().unwrap()).exists());
    }
}

#[tokio::test(start_paused = true)]
async fn keyring_timeout_is_reported_not_hung() {
    let (_root, store, backend, _) = setup();
    backend.state.lock().unwrap().hang = true;
    let start = Instant::now();
    let error = store.read("provider", options()).await.unwrap_err();
    assert!((Duration::from_secs(5)..=Duration::from_millis(5500)).contains(&start.elapsed()));
    assert_eq!(error.error_code.as_deref(), Some("keyring_unavailable"));
    assert_eq!(
        error
            .details
            .as_ref()
            .unwrap()
            .cause
            .as_ref()
            .unwrap()
            .error_code
            .as_deref(),
        Some("keyring_timeout")
    );
    for text in ["secret-tool", "5 seconds", "credentials.store=file"] {
        assert!(error.message.contains(text));
    }
    assert_eq!(store.list(options()).await.unwrap_err(), error);
    assert_eq!(backend.counts(), (1, 0, 0));
}

#[tokio::test(start_paused = true)]
async fn keyring_read_uses_ttl_cache() {
    let (_root, store, backend, key) = setup();
    backend
        .set(&key, r#"{"provider":{"type":"api_key","key":"first"}}"#)
        .await
        .unwrap();
    assert_eq!(
        store.read("provider", options()).await.unwrap(),
        Some(api_key("first"))
    );
    advance(Duration::from_secs(29)).await;
    assert_eq!(
        store.read("provider", options()).await.unwrap(),
        Some(api_key("first"))
    );
    assert_eq!(backend.counts().0, 1);

    advance(Duration::from_secs(1)).await;
    assert_eq!(store.list(options()).await.unwrap().len(), 1);
    assert_eq!(backend.counts().0, 2);
}

#[tokio::test(start_paused = true)]
async fn stale_while_error_serves_previous_value() {
    const CHILD: &str = "KIANA_TEST_KEYRING_STALE_CACHE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("stale_while_error_serves_previous_value"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.matches("serving stale cache").count(), 1);
        return;
    }

    let (_root, store, backend, key) = setup();
    let previous = Some(api_key("previous"));
    put(&store, "provider", previous.clone().unwrap()).await;
    advance(Duration::from_secs(31)).await;
    backend.state.lock().unwrap().read_failure = Some(KeyringError::Unavailable("failure".into()));
    assert_eq!(store.read("provider", options()).await.unwrap(), previous);
    assert_eq!(store.read("provider", options()).await.unwrap(), previous);
    assert_eq!(backend.counts().0, 2);

    advance(Duration::from_secs(31)).await;
    {
        let mut state = backend.state.lock().unwrap();
        state.read_failure = None;
        state.payloads.remove(key.service());
    }
    assert_eq!(store.read("provider", options()).await.unwrap(), None);
    assert!(store.list(options()).await.unwrap().is_empty());
    assert_eq!(backend.counts().0, 3);
}

#[tokio::test(start_paused = true)]
async fn cache_invalidated_on_update_and_delete() {
    let (_root, store, backend, _) = setup();
    assert_eq!(store.read("provider", options()).await.unwrap(), None);
    put(&store, "provider", api_key("updated")).await;
    assert_eq!(backend.counts(), (2, 1, 0));
    assert_eq!(
        store.read("provider", options()).await.unwrap(),
        Some(api_key("updated"))
    );
    assert_eq!(backend.counts(), (2, 1, 0));

    put(&store, "other", api_key("keep")).await;
    store.delete("provider", options()).await.unwrap();
    assert_eq!(backend.counts(), (4, 3, 0));
    assert_eq!(store.read("provider", options()).await.unwrap(), None);
    assert_eq!(
        store.read("other", options()).await.unwrap(),
        Some(api_key("keep"))
    );
    assert_eq!(backend.counts(), (4, 3, 0));

    store.delete("other", options()).await.unwrap();
    assert_eq!(backend.counts(), (5, 3, 1));
    assert!(store.list(options()).await.unwrap().is_empty());
    assert_eq!(backend.counts(), (5, 3, 1));
}

#[tokio::test]
async fn concurrent_readers_share_only_one_refresh_even_if_one_is_cancelled() {
    let (_root, store, backend, _) = setup();
    let (started, release) = backend.hold_next_read();
    let signal = AbortScope::new();
    let read = store.read(
        "provider",
        AuthOperationOptions {
            signal: Some(signal.clone()),
        },
    );
    let list = store.list(options());
    tokio::pin!(read, list);
    assert!(futures::poll!(&mut read).is_pending());
    started.await.unwrap();
    assert!(futures::poll!(&mut list).is_pending());
    assert_eq!(backend.counts().0, 1);

    signal.abort();
    assert_eq!(read.await.unwrap_err().name, "AbortError");
    release.send(()).unwrap();
    assert!(list.await.unwrap().is_empty());
    assert_eq!(backend.counts().0, 1);
}

#[tokio::test]
async fn old_refresh_cannot_restore_updated_or_deleted_values() {
    for delete in [false, true] {
        let (_root, store, backend, key) = setup();
        backend
            .set(&key, r#"{"provider":{"type":"api_key","key":"old"}}"#)
            .await
            .unwrap();
        let (started, release) = backend.hold_next_read();
        let reading = store.read("provider", options());
        tokio::pin!(reading);
        assert!(futures::poll!(&mut reading).is_pending());
        started.await.unwrap();
        let expected = if delete {
            store.delete("provider", options()).await.unwrap();
            None
        } else {
            let updated = api_key("new");
            put(&store, "provider", updated.clone()).await;
            Some(updated)
        };

        release.send(()).unwrap();
        assert_eq!(reading.await.unwrap(), expected);
        assert_eq!(store.read("provider", options()).await.unwrap(), expected);
        assert_eq!(backend.counts().0, 2);
    }
}

#[tokio::test]
async fn writes_reread_under_lock_and_keep_other_providers() {
    let (_root, store, backend, _) = setup();
    put(&store, "first", api_key("first")).await;
    let peer = AuthStorage::with_keyring_backend(store.path().unwrap(), backend.clone());
    put(&peer, "second", api_key("second")).await;
    put(&store, "third", api_key("third")).await;
    let list = store.list(options()).await.unwrap();
    assert_eq!(
        list.iter()
            .map(|entry| entry.provider_id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
    assert_eq!(backend.counts(), (3, 3, 0));
}

#[tokio::test]
async fn failed_write_and_corrupt_payload_preserve_backend_data() {
    let (_root, store, backend, key) = setup();
    put(&store, "provider", api_key("original")).await;
    backend.state.lock().unwrap().write_failure = Some(KeyringError::Locked);
    let error = store
        .modify(
            "provider",
            Box::new(|_| Box::pin(async { Ok(Some(api_key("failed"))) })),
            options(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.error_code.as_deref(), Some("keyring_locked"));
    assert_eq!(
        store.read("provider", options()).await.unwrap(),
        Some(api_key("original"))
    );

    for corrupt in ["", "[]", r#"{"private":"#] {
        backend
            .state
            .lock()
            .unwrap()
            .payloads
            .insert(key.service().into(), corrupt.into());
        store.reload();
        let error = store.delete("provider", options()).await.unwrap_err();
        assert_eq!(error.error_code.as_deref(), Some("keyring_backend_error"));
        assert_eq!(
            backend.state.lock().unwrap().payloads[key.service()],
            corrupt
        );
    }
}

#[test]
fn keyring_error_codes_are_stable() {
    assert_eq!(
        [
            KeyringError::Unavailable("missing".into()).code(),
            KeyringError::Locked.code(),
            KeyringError::Timeout.code(),
            KeyringError::VerifyFailed.code(),
            KeyringError::BackendError("failure".into()).code(),
        ],
        [
            "keyring_unavailable",
            "keyring_locked",
            "keyring_timeout",
            "keyring_verify_failed",
            "keyring_backend_error",
        ]
    );
}
