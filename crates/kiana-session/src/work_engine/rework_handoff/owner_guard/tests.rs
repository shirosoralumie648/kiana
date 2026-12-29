//! No-model tests for the owner/revision gate shared with Work mutations.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::subagent::work::{WorkId, WorkRequest, WorkResult, WorkStore};
use crate::subagent::work_store::WorkRecord;
use crate::work_d0::control::WorkControlChange;
use crate::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest};
use crate::work_d0::migration::adopt_v2_to_v3;
use crate::work_d0::{ConversationId, WorkRevision};
use kiana_session_core::work_protocol::commands::WorkCommand;

const OWNER: &str = "sample-owner";

fn action(flag: Arc<AtomicBool>) -> Action<'static> {
    Box::new(move || {
        flag.store(true, Ordering::SeqCst);
        Box::new(())
    })
}

fn guard(
    uid: WorkUid,
    revision: u64,
    owner_epoch: u64,
    expected_legacy: WorkHeader,
    current: bool,
    flag: Arc<AtomicBool>,
) -> OwnerGuard<'static> {
    OwnerGuard {
        session: OWNER.into(),
        uid,
        revision,
        owner_epoch,
        expected_legacy,
        current,
        action: Mutex::new(Some(action(flag))),
    }
}

#[tokio::test]
async fn stale_revision_and_epoch_never_execute_sample_action_in_either_ledger() {
    tokio::task::LocalSet::new().run_until(async {
        for migrated in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let store = DurableWorkStore::new(root.path());
            let request: WorkRequest = serde_json::from_value(serde_json::json!({
                "protocol":1,"workId":1,"runId":"run-1","profile":"worker","prompt":"table",
                "mode":"task","approval":"headless","recovery":"fail","acceptancePolicy":"report_only",
                "depth":1,"readOnly":true,"resumable":false
            })).unwrap();
            store.begin(WorkRecord::new(request.clone(), OWNER, None, None, 1)).await.unwrap();
            store.finish(OWNER, &WorkResult::failure(&request, "fixture", 1, 2)).await.unwrap();
            let original = store.load_work(OWNER, WorkId(1)).await.unwrap().unwrap();
            let uid = WorkUid::new(original.work_uid.clone()).unwrap();
            let ledger = DurableWorkLedgerV3::new(root.path(), OWNER);
            if migrated {
                let migration_invoked = Arc::new(AtomicBool::new(false));
                let before_migration = guard(
                    uid.clone(), original.revision, original.owner_epoch, original.clone(), false,
                    migration_invoked.clone(),
                );
                let backup = tempfile::tempdir().unwrap();
                adopt_v2_to_v3(&ledger, backup.path(), "sample-guard", |_| false).await.unwrap();
                let documents = DurableSessionDocuments::new(root.path(), OWNER);
                assert!(documents.commit(&before_migration).await.is_err());
                assert!(!migration_invoked.load(Ordering::SeqCst));
            }
            let revision = if migrated {
                ledger.snapshot().await.unwrap().unwrap().works[&uid].revision.0
            } else {
                original.revision
            };
            let change = WorkControlChange {
                command: WorkCommand::ReviewRequestChange,
                payload: serde_json::json!({"reason":"changed"}),
                actor: "user".into(), at_ms: 5, command_id: "test-change".into(), submission: None,
            };
            if migrated {
                ledger.commit_async(WorkRevision(revision), LedgerChange::ApplyControl {
                    request: LedgerRequest { work_uid: uid.clone(), caller: ConversationId(OWNER.into()), expected: WorkRevision(revision) },
                    change: Box::new(change),
                }).await.unwrap();
            } else {
                store.apply_control(OWNER, &original, change, None).await.unwrap();
            }
            let documents = DurableSessionDocuments::new(root.path(), OWNER);
            let invoked = Arc::new(AtomicBool::new(false));
            assert!(documents.commit(&guard(uid.clone(), revision, original.owner_epoch, original.clone(), migrated, invoked.clone())).await.is_err());
            assert!(!invoked.load(Ordering::SeqCst));
            let (latest, latest_legacy) = if migrated {
                (ledger.snapshot().await.unwrap().unwrap().works[&uid].revision.0, original.clone())
            } else {
                let header = store.load_work(OWNER, WorkId(1)).await.unwrap().unwrap();
                (header.revision, header)
            };
            assert!(documents.commit(&guard(uid.clone(), latest, original.owner_epoch + 1, latest_legacy.clone(), migrated, invoked.clone())).await.is_err());
            assert!(!invoked.load(Ordering::SeqCst));
            documents.commit(&guard(uid, latest, original.owner_epoch, latest_legacy, migrated, invoked.clone())).await.unwrap();
            assert!(invoked.load(Ordering::SeqCst));
            if !migrated {
                assert!(ledger.snapshot().await.unwrap().is_none());
            }
        }
    }).await;
}
