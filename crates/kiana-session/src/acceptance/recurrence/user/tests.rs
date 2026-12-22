use super::*;
use crate::acceptance::recurrence::{CiOutcome, Exclusion, RecurrenceStatus};
use crate::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerRequest, RunTerminalOutcome, RunTerminalProjection,
};
use crate::work_d0::types::{
    CandidateRevision, ConversationId, Digest, EvidenceRef, IntentRevision, WorkRevision,
};
use crate::work_d0::verification::{VERIFICATION_SCHEMA_VERSION, VerificationRecord};

const OWNER: &str = "recurrence-owner";

async fn submitted(ledger: &DurableWorkLedgerV3, uid: &WorkUid, run_id: &RunId) {
    let owner = ConversationId(OWNER.into());
    let request = |revision| LedgerRequest {
        work_uid: uid.clone(),
        caller: owner.clone(),
        expected: WorkRevision(revision),
    };
    for (revision, change) in [
        (
            0,
            LedgerChange::CreateWork {
                request: request(0),
                owner: owner.clone(),
                detached: false,
            },
        ),
        (
            1,
            LedgerChange::BeginTopLevelRun {
                request: request(1),
                run_id: run_id.clone(),
            },
        ),
        (
            2,
            LedgerChange::FinishTopLevelRun {
                request: request(2),
                terminal: RunTerminalProjection {
                    run_id: run_id.clone(),
                    outcome: RunTerminalOutcome::Success,
                },
            },
        ),
    ] {
        ledger
            .commit_async(WorkRevision(revision), change)
            .await
            .unwrap();
    }
}

async fn accept(ledger: &DurableWorkLedgerV3, uid: &WorkUid) {
    let state = &ledger.snapshot().await.unwrap().unwrap().works[uid];
    let candidate = CandidateRevision::new("git:accepted").unwrap();
    let intent = IntentRevision(state.control.intent_revision);
    ledger
        .commit_async(
            state.revision,
            LedgerChange::RecordVerificationOutcome {
                request: LedgerRequest {
                    work_uid: uid.clone(),
                    caller: ConversationId(OWNER.into()),
                    expected: state.revision,
                },
                candidate: candidate.clone(),
                intent,
                record: Box::new(VerificationRecord {
                    schema_version: VERIFICATION_SCHEMA_VERSION,
                    work: uid.clone(),
                    candidate,
                    intent,
                    outcome: VerificationOutcome::Passed {
                        evidence: EvidenceRef {
                            id: "verified-evidence".into(),
                            work: uid.clone(),
                            sha256: Digest::from_bytes(b"test evidence"),
                            byte_len: 13,
                            media_type: None,
                        },
                    },
                }),
            },
        )
        .await
        .unwrap();
}

fn mark() -> UserAction {
    UserAction::Mark(RecurrenceMarkRequest {
        test_id: "test".into(),
        environment: "linux".into(),
        original_error: "timeout".into(),
        source: "ci/project".into(),
        ends_at_ms: 200,
        required_passes: 1,
    })
}

fn result(id: &str, candidate: &str, time: i64, outcome: CiOutcome) -> CiObservation {
    CiObservation {
        source: "ci/project".into(),
        observation_id: id.into(),
        execution_group: id.into(),
        candidate: candidate.into(),
        test_id: "test".into(),
        environment: "linux".into(),
        finished_at_ms: time,
        receipt: format!("receipt/{id}"),
        cached: false,
        outcome,
    }
}

async fn commit(
    store: &DurableSessionStore,
    change: WorkObservationChange<'_>,
) -> Result<WorkRecurrenceView, String> {
    let output = store.commit(OWNER, &change).await?;
    Ok(*output.downcast::<WorkRecurrenceView>().unwrap())
}

#[tokio::test]
async fn accepted_run_observations_survive_reopen_without_mutating_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let uid = WorkUid("observed-work".into());
    let run = RunId::new("accepted-run");
    let ledger = DurableWorkLedgerV3::new(dir.path(), OWNER);
    let store = DurableSessionStore::new(dir.path());
    submitted(&ledger, &uid, &run).await;
    accept(&ledger, &uid).await;
    let accepted = ledger.snapshot().await.unwrap().unwrap();
    let change = |now_ms, action| WorkObservationChange {
        owner: OWNER,
        work_id: WorkId(1),
        uid: &uid,
        expected_revision: accepted.works[&uid].revision.0,
        v3: true,
        run_id: &run,
        now_ms,
        action,
    };
    let view = commit(&store, change(100, mark())).await.unwrap();
    assert_eq!(view.summary.mark.candidate, "git:accepted");
    assert_eq!(view.summary.mark.starts_at_ms, 100);
    assert!(view.render().contains("用户自报"));

    let reports = vec![
        result("a", "git:other", 101, CiOutcome::Passed),
        result("b", "git:accepted", 102, CiOutcome::Passed),
        result(
            "c",
            "git:accepted",
            103,
            CiOutcome::Failed {
                fingerprint: "timeout".into(),
            },
        ),
    ];
    let first = commit(&store, change(104, UserAction::Import(reports.clone())))
        .await
        .unwrap();
    assert_eq!(first.imported.unwrap().inserted, 3);
    let repeated = commit(&store, change(105, UserAction::Import(reports)))
        .await
        .unwrap();
    assert_eq!(repeated.imported.unwrap().duplicates, 3);
    assert_eq!(ledger.snapshot().await.unwrap().unwrap(), accepted);
    drop(ledger);
    assert!(store.release_sessions_blocking());

    let reopened = DurableSessionStore::new(dir.path());
    let view = commit(&reopened, change(201, UserAction::Show))
        .await
        .unwrap();
    assert_eq!(view.summary.status, RecurrenceStatus::Recurred);
    assert_eq!(view.summary.comparable_passes, 1);
    assert_eq!(view.summary.excluded[&Exclusion::OtherCandidate], 1);
    assert_eq!(view.summary.first_recurrence.unwrap().receipt, "receipt/c");
}

#[tokio::test]
async fn unaccepted_wrong_run_owner_and_stale_revision_do_not_create_observations() {
    let dir = tempfile::tempdir().unwrap();
    let uid = WorkUid("binding-work".into());
    let run = RunId::new("expected");
    let unrelated = RunId::new("unrelated");
    let ledger = DurableWorkLedgerV3::new(dir.path(), OWNER);
    let store = DurableSessionStore::new(dir.path());
    submitted(&ledger, &uid, &run).await;
    let change = |owner, run_id, expected_revision| WorkObservationChange {
        owner,
        work_id: WorkId(1),
        uid: &uid,
        expected_revision,
        v3: true,
        run_id,
        now_ms: 100,
        action: mark(),
    };
    assert!(
        commit(&store, change(OWNER, &run, 3))
            .await
            .unwrap_err()
            .contains("no durable")
    );
    accept(&ledger, &uid).await;
    assert!(
        commit(&store, change(OWNER, &unrelated, 4))
            .await
            .unwrap_err()
            .contains("no durable")
    );
    assert!(
        commit(&store, change(OWNER, &run, 3))
            .await
            .unwrap_err()
            .contains("revision changed")
    );
    assert!(
        commit(&store, change("another-owner", &run, 4))
            .await
            .unwrap_err()
            .contains("owner or revision changed")
    );
    assert!(
        store
            .snapshot(OWNER, &DocTarget::session(&OBSERVATIONS))
            .await
            .unwrap()
            .is_none()
    );
}
