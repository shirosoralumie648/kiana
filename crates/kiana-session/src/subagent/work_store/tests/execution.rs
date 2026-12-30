use super::*;

#[tokio::test]
async fn execution_evidence_is_versioned_at_finish_and_survives_reopening() {
    use crate::subagent::WorkExecutionEvidence;

    let temp = tempfile::tempdir().unwrap();
    let session = "execution-evidence";
    let store = DurableWorkStore::new(temp.path());
    let legacy = failure(1, "run-1");
    store
        .begin(WorkRecord::new(request(1, "run-1"), session, None, None, 1))
        .await
        .unwrap();
    store.finish(session, &legacy).await.unwrap();
    store
        .begin(WorkRecord::new(request(2, "run-2"), session, None, None, 2))
        .await
        .unwrap();
    let mut capped = failure(2, "run-2");
    capped.execution = Some(WorkExecutionEvidence::TokenBudget {
        limit: u64::MAX - 1,
        used: u64::MAX,
        step: 3,
    });
    assert!(store.finish(session, &capped).await.is_err());
    capped.terminal = WorkTerminal::Failed {
        error: "budget exhausted".into(),
        stop_reason: Some("token_capped".into()),
    };
    assert!(matches!(
        store.finish(session, &capped).await.unwrap(),
        WorkFinish::Finished(_)
    ));

    let reopened = DurableWorkStore::new(temp.path());
    let old = reopened
        .load(session, legacy.work_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old.version, LEGACY_WORK_RECORD_VERSION);
    assert_eq!(old.terminal_result(), Some(&legacy));
    let new = reopened
        .load(session, capped.work_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(new.version, WORK_RECORD_VERSION);
    assert_eq!(new.terminal_result(), Some(&capped));
    let mut stored = encode_record(&new).unwrap();
    stored["version"] = JsonValue::from(LEGACY_WORK_RECORD_VERSION);
    assert!(decode_record(&stored).is_err());
}
