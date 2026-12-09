use std::collections::HashMap;
use std::sync::Mutex;

use super::*;

#[derive(Default)]
struct MemoryStore {
    entries: Mutex<HashMap<String, String>>,
    fail_write: Mutex<Option<String>>,
    fail_delete: Mutex<Option<String>>,
}

#[async_trait]
impl EntryStore for MemoryStore {
    const ENTRY_LIMIT: usize = 1600;

    async fn read_entry(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        Ok(self.entries.lock().unwrap().get(key.service()).cloned())
    }

    async fn write_entry(&self, key: &KeyringKey, value: &str) -> Result<(), KeyringError> {
        assert!(value.len() <= Self::ENTRY_LIMIT);
        if self.fail_write.lock().unwrap().as_deref() == Some(key.service()) {
            return Err(KeyringError::Unavailable("write interrupted".into()));
        }
        self.entries
            .lock()
            .unwrap()
            .insert(key.service().to_owned(), value.to_owned());
        Ok(())
    }

    async fn delete_entry(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        if self.fail_delete.lock().unwrap().as_deref() == Some(key.service()) {
            return Err(KeyringError::Unavailable("delete interrupted".into()));
        }
        self.entries.lock().unwrap().remove(key.service());
        Ok(())
    }
}

fn large_payload(value: &str) -> String {
    let json = format!(
        r#"{{"provider-1":{{"type":"oauth","access":"{a}","refresh":"{b}"}},"provider-2":{{"type":"oauth","access":"{b}","refresh":"{a}"}}}}"#,
        a = value.repeat(1800),
        b = "填充".repeat(900),
    );
    assert!(json.len() > 4096);
    json
}

#[tokio::test]
async fn migrates_legacy_entry_and_round_trips_multiple_large_credentials() {
    let store = MemoryStore::default();
    let key = KeyringKey::new("legacy", "tester");
    store.write_entry(&key, "{}").await.unwrap();
    assert_eq!(
        read_payload(&store, &key).await.unwrap().as_deref(),
        Some("{}")
    );

    let large = large_payload("密🔑 abc");
    write_payload(&store, &key, &large).await.unwrap();
    assert_eq!(read_payload(&store, &key).await.unwrap(), Some(large));
    assert!(store.entries.lock().unwrap().len() > 3);

    write_payload(&store, &key, "{\"small\":{}}").await.unwrap();
    assert_eq!(store.entries.lock().unwrap().len(), 1);
    delete_payload(&store, &key).await.unwrap();
    assert!(store.entries.lock().unwrap().is_empty());
    assert_eq!(read_payload(&store, &key).await.unwrap(), None);
}

#[tokio::test]
async fn failed_chunk_write_leaves_previous_commit_and_is_retryable() {
    let store = MemoryStore::default();
    let key = KeyringKey::new("transaction", "tester");
    let previous = large_payload("original");
    let replacement = large_payload("next");
    write_payload(&store, &key, &previous).await.unwrap();
    *store.fail_write.lock().unwrap() = Some(slot_key(&key, 1, 1).service().to_owned());
    assert!(write_payload(&store, &key, &replacement).await.is_err());
    assert_eq!(read_payload(&store, &key).await.unwrap(), Some(previous));
    assert!(
        store
            .read_entry(&slot_key(&key, 1, "count"))
            .await
            .unwrap()
            .is_some()
    );

    *store.fail_write.lock().unwrap() = None;
    write_payload(&store, &key, &replacement).await.unwrap();
    assert_eq!(read_payload(&store, &key).await.unwrap(), Some(replacement));
    assert!(
        store
            .read_entry(&slot_key(&key, 0, "count"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn damaged_chunk_is_an_error_and_interrupted_deletion_can_retry() {
    let store = MemoryStore::default();
    let key = KeyringKey::new("damaged", "tester");
    write_payload(&store, &key, &large_payload("test"))
        .await
        .unwrap();
    let chunk = slot_key(&key, 0, 1);
    store
        .write_entry(&chunk, &format!("{RECORD_PREFIX}different."))
        .await
        .unwrap();
    assert!(matches!(
        read_payload(&store, &key).await,
        Err(KeyringError::BackendError(_))
    ));

    *store.fail_delete.lock().unwrap() = Some(chunk.service().to_owned());
    assert!(delete_payload(&store, &key).await.is_err());
    assert_eq!(read_payload(&store, &key).await.unwrap(), None);
    *store.fail_delete.lock().unwrap() = None;
    delete_payload(&store, &key).await.unwrap();
    assert!(store.entries.lock().unwrap().is_empty());
}
