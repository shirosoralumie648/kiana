use super::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    id: String,
    value: u64,
    #[serde(default)]
    version: u64,
}

#[test]
fn compare_and_swap_is_versioned_and_update_is_atomic() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = JsonRecordStore::new(temp.path()).expect("store");
    store
        .put(
            "jobs",
            "a",
            &Record {
                id: "a".to_string(),
                value: 1,
                version: 0,
            },
        )
        .expect("put");
    let candidate = serde_json::json!({"id":"a","value":2,"version":0});
    assert!(
        store
            .compare_and_swap("jobs", "a", 0, &candidate)
            .expect("cas")
    );
    let stored: Record = store.get("jobs", "a").expect("get").expect("record");
    assert_eq!(stored.version, 1);
    assert_eq!(stored.value, 2);
    assert!(
        !store
            .compare_and_swap("jobs", "a", 0, &candidate)
            .expect("stale cas")
    );

    let updated = store
        .update::<Record, u64>("jobs", "a", |record| {
            record.value += 1;
            Some(record.value)
        })
        .expect("update");
    assert_eq!(updated, Some(3));
    let stored: Record = store.get("jobs", "a").expect("get").expect("record");
    assert_eq!(stored.value, 3);
}

#[test]
fn records_survive_a_new_store_instance() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = JsonRecordStore::new(temp.path()).expect("store");
    first
        .put(
            "executions",
            "e1",
            &Record {
                id: "e1".to_string(),
                value: 7,
                version: 0,
            },
        )
        .expect("put");
    drop(first);
    let second = JsonRecordStore::new(temp.path()).expect("store");
    let records: Vec<Record> = second.list("executions").expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].value, 7);
}

#[test]
fn nested_large_integers_round_trip_without_javascript_rounding() {
    let temp = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(temp.path()).unwrap();
    let record = json!({"version": 1, "owner": {"startTime": 133_800_000_000_000_003_u64},
        "values": [-9_007_199_254_740_993_i64, 9_007_199_254_740_991_u64, 1.25]});
    store.put("jobs", "job", &record).unwrap();
    let reopened = JsonRecordStore::new(temp.path()).unwrap();
    let saved: Value = reopened.get("jobs", "job").unwrap().unwrap();
    assert_eq!(saved, record);
}

#[test]
fn stored_record_uses_javascript_property_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(dir.path()).unwrap();
    store
        .put(
            "records",
            "item",
            &serde_json::json!({"20": true, "2": false}),
        )
        .unwrap();
    let text = std::fs::read_to_string(store.record_path("records", "item").unwrap()).unwrap();
    assert!(text.find("\"2\"").unwrap() < text.find("\"20\"").unwrap());
}

#[test]
fn creation_and_zero_version_cas_have_distinct_preconditions() {
    let directory = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();
    let payload = json!({"value": 42, "version": 0});

    assert!(!store.compare_and_swap("jobs", "job", 0, &payload).unwrap());
    assert!(store.create_if_absent("jobs", "job", &payload).unwrap());
    assert!(!store.create_if_absent("jobs", "job", &payload).unwrap());
    let created: Value = store.get("jobs", "job").unwrap().unwrap();
    assert_eq!(created, json!({"value": 42, "version": 1}));
}

#[test]
fn malformed_versions_are_never_overwritten() {
    let directory = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();
    store.ensure_collection("jobs").unwrap();
    let path = store.record_path("jobs", "job").unwrap();
    let payload = json!({"value": 42});
    for malformed in [
        "{}",
        r#"{"version":null}"#,
        r#"{"version":"0"}"#,
        r#"{"version":-1}"#,
        r#"{"version":0.0}"#,
        r#"{"version":18446744073709551616}"#,
    ] {
        fs::write(&path, malformed).unwrap();
        assert!(matches!(
            store.compare_and_swap("jobs", "job", 0, &payload),
            Err(JsonRecordStoreError::Corrupt { .. })
        ));
        assert!(!store.create_if_absent("jobs", "job", &payload).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), malformed);
    }
}

#[test]
fn large_versions_round_trip_and_overflow_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();
    store
        .put("jobs", "job", &json!({"version": u64::MAX - 1}))
        .unwrap();
    let payload = json!({"value": 42});
    assert!(
        store
            .compare_and_swap("jobs", "job", u64::MAX - 1, &payload)
            .unwrap()
    );
    assert!(matches!(
        store.compare_and_swap("jobs", "job", u64::MAX, &payload),
        Err(JsonRecordStoreError::Corrupt { .. })
    ));
    let stored: Value = store.get("jobs", "job").unwrap().unwrap();
    assert_eq!(stored, json!({"value": 42, "version": u64::MAX}));
}

#[test]
fn paths_are_portable_and_list_sorts_by_id() {
    let directory = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();
    for id in ["z", "a..archive", "a!", "a"] {
        store.put("jobs", id, &id).unwrap();
    }
    assert_eq!(
        store.list::<String>("jobs").unwrap(),
        ["a", "a!", "a..archive", "z"]
    );
    for invalid in ["", ".", "..", "a/b", "a\\b", "a:b", "\0", "NUL", "LPT¹.foo"] {
        assert!(matches!(
            store.put("jobs", invalid, &true),
            Err(JsonRecordStoreError::Corrupt { .. })
        ));
    }
    for invalid in [".", "..", "c:", ".LOCK", "jobs.", "a\0b"] {
        assert!(matches!(
            store.ensure_collection(invalid),
            Err(JsonRecordStoreError::Corrupt { .. })
        ));
    }
}

#[cfg(unix)]
#[test]
fn paths_cannot_follow_symbolic_links() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();
    symlink(outside.path(), directory.path().join("linked")).unwrap();
    assert!(matches!(
        store.put("linked", "victim", &true),
        Err(JsonRecordStoreError::Corrupt { .. })
    ));
    store.ensure_collection("jobs").unwrap();
    let victim = outside.path().join("victim.json");
    fs::write(&victim, "true").unwrap();
    symlink(&victim, directory.path().join("jobs/linked.json")).unwrap();
    assert!(matches!(
        store.get::<Value>("jobs", "linked"),
        Err(JsonRecordStoreError::Corrupt { .. })
    ));
    assert!(matches!(
        store.list::<Value>("jobs"),
        Err(JsonRecordStoreError::Corrupt { .. })
    ));
    assert_eq!(fs::read_to_string(victim).unwrap(), "true");
}

#[test]
fn collection_preparation_recovers_orphan_temp_files() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("jobs");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join(".tmp-42-1234"), "interrupted").unwrap();
    fs::write(parent.join(".tmp-valid.json"), "true").unwrap();
    let store = JsonRecordStore::new(directory.path()).unwrap();

    store.put("jobs", "first", &true).unwrap();
    assert!(!parent.join(".tmp-42-1234").exists());
    assert!(parent.join(".tmp-valid.json").exists());

    fs::write(parent.join(TEMP_RECORD), "interrupted again").unwrap();
    store.put("jobs", "second", &true).unwrap();
    assert!(!parent.join(TEMP_RECORD).exists());

    fs::write(parent.join(".tmp-42-5678"), "legacy orphan").unwrap();
    store.ensure_collection("jobs").unwrap();
    assert!(!parent.join(".tmp-42-5678").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn local_set_remains_responsive_during_lock_contention() {
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let store = JsonRecordStore::new_async(directory.path()).await.unwrap();
            let lock = open_lock(&directory.path().join(".lock")).unwrap();
            lock.try_lock().unwrap();
            assert!(matches!(
                store.get::<bool>("jobs", "first"),
                Err(JsonRecordStoreError::Io { source, .. })
                    if source.kind() == io::ErrorKind::WouldBlock
            ));

            let pending = store.run_blocking(|store| store.put("jobs", "first", &true));
            tokio::pin!(pending);
            tokio::select! {
                result = &mut pending => panic!("write completed while the lock was held: {result:?}"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
            drop(lock);
            pending.await.unwrap();
            let stored: Option<bool> = store
                .run_blocking(|store| store.get("jobs", "first"))
                .await
                .unwrap();
            assert_eq!(stored, Some(true));
        })
        .await;
}
