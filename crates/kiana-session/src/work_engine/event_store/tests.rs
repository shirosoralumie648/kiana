use super::*;
use crate::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest};
use crate::work_d0::{ConversationId, WorkRevision};

struct SetGeneration(&'static str);
#[async_trait]
impl SessionChange for SetGeneration {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let mut doc = tx.doc(&target()).await?;
        doc.value_mut()["works"]["legacy-work"]["generation"] = Value::String(self.0.into());
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn inbox_commit_checks_work_in_same_transaction_and_read_does_not_create() {
    let temp = tempfile::tempdir().unwrap();
    let owner = "owner";
    let uid = WorkUid("work".into());
    let ledger = DurableWorkLedgerV3::new(temp.path(), owner);
    let request = |revision| LedgerRequest {
        work_uid: uid.clone(),
        caller: ConversationId(owner.into()),
        expected: WorkRevision(revision),
    };
    ledger
        .commit_async(
            WorkRevision(0),
            LedgerChange::CreateWork {
                request: request(0),
                owner: ConversationId(owner.into()),
                detached: false,
            },
        )
        .await
        .unwrap();
    let store = DurableSessionStore::new(temp.path());
    let read = InboxChange {
        owner,
        uid: &uid,
        write: false,
        action: Mutex::new(Some(Box::new(|previous, _| {
            assert!(previous.is_none());
            Ok((Value::Null, ()))
        }))),
    };
    store.commit(owner, &read).await.unwrap();
    assert!(store.snapshot(owner, &target()).await.unwrap().is_none());
    let write = InboxChange {
        owner,
        uid: &uid,
        write: true,
        action: Mutex::new(Some(Box::new(|_, _| {
            Ok((Value::String("event".into()), ()))
        }))),
    };
    store.commit(owner, &write).await.unwrap();
    ledger
        .commit_async(
            WorkRevision(1),
            LedgerChange::UpdateLifecycle {
                request: request(1),
                lifecycle: WorkLifecycleV3::Closed,
            },
        )
        .await
        .unwrap();
    let after_close = InboxChange {
        owner,
        uid: &uid,
        write: true,
        action: Mutex::new(Some(Box::new(|_, _| Ok((Value::Null, ()))))),
    };
    assert!(store.commit(owner, &after_close).await.is_err());
    let stored = store.snapshot(owner, &target()).await.unwrap().unwrap();
    assert_eq!(stored["works"]["work"]["payload"], "event");
}
#[tokio::test]
async fn legacy_write_preserves_ledger_and_does_not_create_v3() {
    use crate::subagent::work::WorkId;
    use crate::subagent::work_store::WorkHeader;
    use crate::work_d0::control::WorkControl;
    let temp = tempfile::tempdir().unwrap();
    let owner = "owner";
    let uid = WorkUid("legacy-work".into());
    let legacy = DurableWorkStore::new(temp.path());
    legacy
        .create_work(WorkHeader {
            revision: 1,
            owner_epoch: 1,
            reconciliation: Vec::new(),
            control: WorkControl::default(),
            work_uid: uid.0.clone(),
            work_id: WorkId(5),
            conversation_id: owner.into(),
            owner_conversation_id: owner.into(),
            reference_only: false,
            forked_from: None,
            objective: "work".into(),
            constraints: Vec::new(),
            acceptance_criteria: Vec::new(),
            default_profile: "general-purpose".into(),
            state: WorkLifecycle::Open,
            active_run_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            created_by: "user".into(),
            legacy_resumed_from: None,
            detached: false,
            runs: Default::default(),
        })
        .await
        .unwrap();
    let store = DurableSessionStore::new(temp.path());
    let before = store.snapshot(owner, &work_target()).await.unwrap();
    let write = InboxChange {
        owner,
        uid: &uid,
        write: true,
        action: Mutex::new(Some(Box::new(|_, generation| {
            assert_eq!(generation, "legacy:1");
            Ok((Value::String("event".into()), ()))
        }))),
    };
    store.commit(owner, &write).await.unwrap();
    assert_eq!(before, store.snapshot(owner, &work_target()).await.unwrap());
    assert!(
        store
            .snapshot(owner, &ledger_target())
            .await
            .unwrap()
            .is_none()
    );
    let ledger = DurableWorkLedgerV3::new(temp.path(), owner);
    crate::work_d0::migration::adopt_v2_to_v3(
        &ledger,
        &temp.path().join("backup"),
        "event-test",
        |_| false,
    )
    .await
    .unwrap();
    store
        .commit(owner, &SetGeneration("legacy:2"))
        .await
        .unwrap();
    let stale = InboxChange {
        owner,
        uid: &uid,
        write: false,
        action: Mutex::new(Some(Box::new(|_, _| Ok((Value::Null, ()))))),
    };
    assert!(store.commit(owner, &stale).await.is_err());
    store
        .commit(owner, &SetGeneration("legacy:1"))
        .await
        .unwrap();
    let read = InboxChange {
        owner,
        uid: &uid,
        write: false,
        action: Mutex::new(Some(Box::new(|previous, generation| {
            assert_eq!(generation, "v3:1");
            assert_eq!(previous, Some(Value::String("event".into())));
            Ok((Value::Null, ()))
        }))),
    };
    store.commit(owner, &read).await.unwrap();
    let after = store.snapshot(owner, &target()).await.unwrap().unwrap();
    assert_eq!(after["works"]["legacy-work"]["generation"], "legacy:1");
    let migrate = InboxChange {
        owner,
        uid: &uid,
        write: true,
        action: Mutex::new(Some(Box::new(|previous, _| Ok((previous.unwrap(), ()))))),
    };
    store.commit(owner, &migrate).await.unwrap();
    let after = store.snapshot(owner, &target()).await.unwrap().unwrap();
    assert_eq!(after["works"]["legacy-work"]["generation"], "v3:1");
}
