use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::Path;

use kiana_session::subagent::work::{RunId, WorkId, WorkRequest, WorkStore};
use kiana_session::subagent::work_store::{
    DurableWorkStore, WorkHeader, WorkLifecycle, WorkRecord,
};
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, JournalReplayCursor, LedgerChange, LedgerEvent, LedgerRequest,
    RunTerminalOutcome, RunTerminalProjection, WorkLifecycleV3, WorkWriter,
};
use kiana_session::work_d0::migration::{
    LegacyEvidenceGap, MigrationCrashPoint, MigrationError, RejectionReason, adopt_v2_to_v3,
    archived_v2_document, dry_run_v2_to_v3, in_process_v2, migration_projection,
    replay_migration_projection, rollback_from_backup,
};
use kiana_session::work_d0::{
    CommitError, ConversationId, Digest, JournalSeq, WorkRevision, WorkUid, canonical_json_digest,
};

const OWNER: &str = "legacy-owner";
const WORK: &str = "work-1";
const ID: &str = "migration-1";
const SOURCE_FILE: &str = "work-ledger-v2.json";
const RUNNING_FIXTURE: &str = include_str!("fixtures/work_d0/running.json");
const DETACHED_FIXTURE: &str = include_str!("fixtures/work_d0/detached.json");
const UNKNOWN_FIXTURE: &str = include_str!("fixtures/work_d0/unknown-schema.json");

fn request(work: &str, caller: &str, expected: u64) -> LedgerRequest {
    LedgerRequest {
        work_uid: WorkUid(work.into()),
        caller: ConversationId(caller.into()),
        expected: WorkRevision(expected),
    }
}

fn create(work: &str, caller: &str, detached: bool) -> LedgerChange {
    LedgerChange::CreateWork {
        request: request(work, caller, 0),
        owner: ConversationId(OWNER.into()),
        detached,
    }
}

fn begin(work: &str, caller: &str, revision: u64, run: &str) -> LedgerChange {
    LedgerChange::BeginTopLevelRun {
        request: request(work, caller, revision),
        run_id: RunId::new(run),
    }
}

fn audit(work: &str, revision: u64) -> LedgerChange {
    LedgerChange::RecordAuditEvent {
        request: request(work, OWNER, revision),
        event: "owner operation".into(),
    }
}

#[test]
fn acceptance_proof_keeps_the_existing_journal_format_with_and_without_manual_review() {
    use kiana_session::work_d0::control::WorkAcceptanceProof;

    let review = serde_json::json!({
        "schemaVersion": 1, "intentRevision": 2, "graphRevision": 3,
        "workdir": "/project", "unchecked": ["manual_review:tone"],
        "key": {
            "work_uid": WORK, "run_id": "run-1", "submission_seq": 1, "epoch": 1,
            "criteria_version": 2, "criteria_hash": "criteria", "base": "rev", "head": "rev",
            "artifact_digest": "artifact", "test_source_hash": "tests", "env": "local",
            "runner_id": "local", "verifier_id": "local-host", "policy_version": 1,
            "hash_scheme": "sha256-kiana-json"
        }
    });
    for manual in [None, Some(review)] {
        let mut proof_json = serde_json::json!({
            "runId": "run-1", "verdict": "unverified", "workspaceRevision": "rev",
            "reasons": ["needs review"], "evidenceRefs": [], "criteriaHash": "criteria",
            "evidenceMismatches": 0, "evidenceUnverifiable": 0, "decidedAtMs": 42
        });
        if let Some(value) = manual {
            proof_json["manualReview"] = value;
        }
        let original = serde_json::json!({
            "kind": "change",
            "change": {
                "kind": "record_acceptance_proof",
                "request": { "workUid": WORK, "caller": OWNER, "expected": 3 },
                "proof": proof_json
            }
        });
        let wire = kiana_json::stringify_native(&original);
        let event: LedgerEvent =
            serde_json::from_value(kiana_json::parse_native(&wire).unwrap()).unwrap();
        let proof: WorkAcceptanceProof = serde_json::from_value(proof_json).unwrap();
        let expected = LedgerEvent::Change {
            change: LedgerChange::RecordAcceptanceProof {
                request: request(WORK, OWNER, 3),
                proof,
            },
        };
        assert_eq!(event, expected);
        assert_eq!(serde_json::to_value(event).unwrap(), original);
    }
}

#[tokio::test]
async fn work_d0_ledger_single_active_run_and_cas_revision_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let left = DurableWorkLedgerV3::new(temp.path(), OWNER);
    let right = DurableWorkLedgerV3::new(temp.path(), OWNER);
    let mut sync_writer = left.clone();
    let created = std::thread::spawn(move || {
        WorkWriter::commit(
            &mut sync_writer,
            WorkRevision::ZERO,
            create(WORK, OWNER, false),
        )
    })
    .join()
    .unwrap()
    .unwrap();
    assert_eq!(created.revision, WorkRevision(1));

    let (first, second) = tokio::join!(
        left.commit_async(WorkRevision(1), begin(WORK, OWNER, 1, "run-a")),
        right.commit_async(WorkRevision(1), begin(WORK, OWNER, 1, "run-b")),
    );
    let expected_conflict = CommitError::RevisionConflict {
        expected: WorkRevision(1),
        actual: WorkRevision(2),
    };
    let winner = match (first, second) {
        (Ok(winner), Err(error)) | (Err(error), Ok(winner)) => {
            assert_eq!(error, expected_conflict);
            winner.active_run.unwrap()
        }
        pair => panic!("expected one CAS winner, got {pair:?}"),
    };
    assert_eq!(
        right.commit_async(WorkRevision(1), audit(WORK, 1)).await,
        Err(expected_conflict),
    );
    let before_rejections = tree(temp.path(), true);
    assert_eq!(
        right
            .commit_async(WorkRevision(2), begin(WORK, OWNER, 2, "run-c"))
            .await,
        Err(CommitError::ActiveRunConflict {
            work: WorkUid(WORK.into()),
            active_run: winner.0.clone(),
        }),
    );
    let finish = |run_id| LedgerChange::FinishTopLevelRun {
        request: request(WORK, OWNER, 2),
        terminal: RunTerminalProjection {
            run_id,
            outcome: RunTerminalOutcome::Success,
        },
    };
    assert!(matches!(
        right
            .commit_async(WorkRevision(2), finish(RunId::new("run-c")))
            .await,
        Err(CommitError::InvalidTransition(_))
    ));
    assert_eq!(tree(temp.path(), true), before_rejections);
    left.commit_async(WorkRevision(2), finish(winner.clone()))
        .await
        .unwrap();
    let snapshot = right.snapshot().await.unwrap().unwrap();
    let state = &snapshot.works[&WorkUid(WORK.into())];
    assert_eq!(state.active_run, None);
    assert_eq!(state.run_terminal.as_ref().unwrap().run_id, winner);
    assert_eq!(state.lifecycle, WorkLifecycleV3::Submitted);
    assert!(matches!(
        left.commit_async(WorkRevision(3), begin(WORK, OWNER, 3, &winner.0))
            .await,
        Err(CommitError::InvalidChange(_))
    ));
}

#[tokio::test]
async fn work_d0_ledger_rejects_detached_and_owner_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let store = DurableWorkLedgerV3::new(temp.path(), OWNER);
    assert_eq!(
        store
            .commit_async(WorkRevision::ZERO, create(WORK, OWNER, true))
            .await,
        Err(CommitError::DetachedWork {
            work: WorkUid(WORK.into())
        }),
    );
    assert_eq!(
        store
            .commit_async(WorkRevision::ZERO, create(WORK, "other", false))
            .await,
        Err(CommitError::OwnerMismatch {
            work: WorkUid(WORK.into()),
            owner: ConversationId(OWNER.into()),
            caller: ConversationId("other".into()),
        }),
    );
    assert!(tree(temp.path(), false).is_empty());

    store
        .commit_async(WorkRevision::ZERO, create(WORK, OWNER, false))
        .await
        .unwrap();
    let before = tree(temp.path(), false);
    assert!(matches!(
        store
            .commit_async(WorkRevision::ZERO, begin(WORK, "other", 0, "unauthorized"))
            .await,
        Err(CommitError::OwnerMismatch { .. })
    ));
    assert_eq!(tree(temp.path(), false), before);

    let detached = in_process_v2(OWNER, DETACHED_FIXTURE).await.unwrap();
    adopt_v2_to_v3(&detached, &temp.path().join("backup"), ID, |_| false)
        .await
        .unwrap();
    let before = detached.snapshot().await.unwrap().unwrap();
    let detached_work = WorkUid("legacy-detached".into());
    assert!(before.works[&detached_work].detached);
    assert_eq!(before.works[&detached_work].active_run, None);
    assert_eq!(
        detached
            .commit_async(WorkRevision(1), audit(detached_work.as_str(), 1))
            .await,
        Err(CommitError::DetachedWork {
            work: detached_work
        }),
    );
    assert_eq!(detached.snapshot().await.unwrap().unwrap(), before);
}

#[tokio::test]
async fn work_d0_ledger_atomic_revision_state_journal_sync_and_zero_dual_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = DurableWorkLedgerV3::new(root, OWNER);
    let changes = [
        create(WORK, OWNER, false),
        begin(WORK, OWNER, 1, "run-a"),
        LedgerChange::UpdateLifecycle {
            request: request(WORK, OWNER, 2),
            lifecycle: WorkLifecycleV3::AwaitingApproval,
        },
        audit(WORK, 3),
        LedgerChange::FinishTopLevelRun {
            request: request(WORK, OWNER, 4),
            terminal: RunTerminalProjection {
                run_id: RunId::new("run-a"),
                outcome: RunTerminalOutcome::Success,
            },
        },
    ];
    let expected_states = [
        WorkLifecycleV3::Open,
        WorkLifecycleV3::Running,
        WorkLifecycleV3::AwaitingApproval,
        WorkLifecycleV3::AwaitingApproval,
        WorkLifecycleV3::Submitted,
    ];
    for (offset, (change, lifecycle)) in changes.into_iter().zip(expected_states).enumerate() {
        let next = offset as u64 + 1;
        let receipt = store
            .commit_async(WorkRevision(next - 1), change)
            .await
            .unwrap();
        let snapshot = store.snapshot().await.unwrap().unwrap();
        let state = &snapshot.works[&WorkUid(WORK.into())];
        let entry = &snapshot.journal[offset];
        assert_eq!(state.revision, WorkRevision(next));
        assert_eq!(state.lifecycle, lifecycle);
        assert_eq!(state.journal_cursor, JournalSeq(next));
        assert_eq!(entry.states.as_slice(), std::slice::from_ref(state));
        assert_eq!(entry.journal_seq, receipt.journal_seq);
        assert_eq!(
            receipt.event_digest,
            canonical_json_digest(&serde_json::to_value(entry).unwrap())
        );
        assert_eq!(main_commits(root), offset + 1);
    }

    let old = DurableWorkStore::new(root);
    let before = tree(root, true);
    assert!(old.allocate_work_id(OWNER).await.is_err());
    assert_eq!(main_commits(root), 5);
    assert_eq!(tree(root, true), before);
    drop(old);
    drop(store);
    let reopened = DurableWorkLedgerV3::new(root, OWNER);
    let snapshot = reopened.snapshot().await.unwrap().unwrap();
    let mut cursor = JournalReplayCursor::default();
    let mut seen = Vec::new();
    assert_eq!(
        snapshot.replay(&mut cursor, |entry| {
            if entry.journal_seq == JournalSeq(3) {
                return Err(CommitError::Storage("consumer failed".into()));
            }
            seen.push(entry.journal_seq.0);
            Ok(())
        }),
        Err(CommitError::Storage("consumer failed".into()))
    );
    assert_eq!(cursor.0, JournalSeq(2));
    assert_eq!(
        snapshot
            .replay(&mut cursor, |entry| {
                seen.push(entry.journal_seq.0);
                Ok(())
            })
            .unwrap(),
        3
    );
    assert_eq!(seen, [1, 2, 3, 4, 5]);
    assert_eq!(cursor.0, snapshot.journal_watermark());
    assert_eq!(
        snapshot
            .replay(&mut cursor, |_| panic!("duplicate replay"))
            .unwrap(),
        0
    );
    let mut gapped = snapshot;
    gapped.journal.remove(2);
    assert!(matches!(
        gapped.replay(&mut JournalReplayCursor::default(), |_| panic!(
            "gap was not rejected"
        )),
        Err(CommitError::Storage(_))
    ));
    assert_eq!(main_commits(root), 5);
}

#[tokio::test]
async fn work_d0_migration_dry_run_is_readonly_stable_and_covers_all_v2_fixtures() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/work_d0");
    let before = tree(&fixtures, false);
    let first = dry_run_v2_to_v3(&fixtures).unwrap();
    let second = dry_run_v2_to_v3(&fixtures).unwrap();
    assert_eq!(
        first.canonical_json().unwrap(),
        second.canonical_json().unwrap()
    );
    assert_eq!(tree(&fixtures, false), before);
    assert_eq!(first.sources.len(), 7);
    let reports: BTreeMap<_, _> = first
        .sources
        .iter()
        .map(|report| (report.source.as_str(), report))
        .collect();

    let terminal = &reports["terminal.json"].conversion_plan[0];
    assert_eq!(terminal.legacy_lifecycle, WorkLifecycleV3::Accepted);
    assert_eq!(terminal.state.lifecycle, WorkLifecycleV3::Submitted);
    assert_eq!(
        terminal.state.run_terminal.as_ref().unwrap().outcome,
        RunTerminalOutcome::Success
    );
    assert!(
        terminal
            .legacy_evidence_gaps
            .contains(&LegacyEvidenceGap::NoIndependentVerdictBinding)
    );
    assert!(
        terminal
            .legacy_evidence_gaps
            .contains(&LegacyEvidenceGap::MissingRawEvidence)
    );
    let running = &reports["running.json"].conversion_plan[0].state;
    assert_eq!(running.active_run, Some(RunId::new("run-active")));
    let detached = &reports["detached.json"].conversion_plan[0];
    assert!(detached.state.detached);
    assert_eq!(detached.state.active_run, None);
    assert_eq!(
        detached.state.lifecycle,
        WorkLifecycleV3::NeedsManualReconciliation
    );
    assert!(!reports["terminal.json"].keys_to_add.is_empty());
    let unverified = &reports["unverified.json"].conversion_plan[0];
    assert_eq!(
        unverified.state.lifecycle,
        WorkLifecycleV3::UserAcceptedUnverified
    );
    assert!(
        unverified
            .legacy_evidence_gaps
            .contains(&LegacyEvidenceGap::UnverifiedLegacyAcceptance)
    );
    assert_eq!(
        reports["duplicate-id.json"].rejections[0].reason,
        RejectionReason::DuplicateId
    );
    assert!(reports["duplicate-id.json"].keys_to_add.is_empty());
    assert_eq!(reports["unknown-schema.json"].source_version, Some(99));
    assert_eq!(
        reports["unknown-schema.json"].rejections[0].reason,
        RejectionReason::UnsupportedSchema
    );
    assert_eq!(
        reports["corrupt-header.json"].rejections[0].reason,
        RejectionReason::CorruptHeader
    );

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let work_uid = seed_native_v2(root).await;
    let legacy = DurableWorkStore::new(root);
    legacy
        .set_work_state(
            OWNER,
            WorkId(1),
            &[WorkLifecycle::Running],
            WorkLifecycle::NeedsManualReconciliation,
        )
        .await
        .unwrap();
    drop(legacy);
    let committed = dry_run_v2_to_v3(root).unwrap();
    let manual = committed.sources[0]
        .conversion_plan
        .iter()
        .find(|conversion| conversion.work_uid == work_uid)
        .unwrap();
    assert_eq!(
        manual.state.lifecycle,
        WorkLifecycleV3::NeedsManualReconciliation
    );
    assert_eq!(manual.state.active_run, None);
    assert!(
        manual
            .legacy_evidence_gaps
            .contains(&LegacyEvidenceGap::ActiveRunNeedsReconciliation)
    );
    let main = fs::read_dir(root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("main.jsonl");
    fs::OpenOptions::new()
        .append(true)
        .open(main)
        .unwrap()
        .write_all(b"{torn")
        .unwrap();
    let with_torn_tail = tree(root, false);
    assert_eq!(dry_run_v2_to_v3(root).unwrap(), committed);
    assert_eq!(tree(root, false), with_torn_tail);
}

#[tokio::test]
async fn work_d0_migration_crash_matrix_c1_c2_c3_c4_and_backup_rollback_drill() {
    use MigrationCrashPoint::*;

    let temp = tempfile::tempdir().unwrap();
    for (index, point) in [
        C1BeforeCommitAfterFreeze,
        C2BuildingAtomicBatchBeforeCommit,
        C3AfterStorageCommitBeforeAck,
        C4AfterCommitBeforeProjectionReplay,
    ]
    .into_iter()
    .enumerate()
    {
        let root = temp.path().join(format!("live-{index}"));
        let backup = temp.path().join(format!("backup-{index}"));
        let restore = temp.path().join(format!("restored-{index}"));
        let work_uid = seed_native_v2(&root).await;
        let before = tree(&root, false);
        let dry_run = dry_run_v2_to_v3(&root).unwrap();
        assert_eq!(tree(&root, false), before);
        let report = &dry_run.sources[0];
        assert_eq!(report.source_version, Some(2));
        assert_eq!(report.conversion_plan.len(), 2);
        assert!(report.rejections.is_empty());
        let was_committed = matches!(
            point,
            C3AfterStorageCommitBeforeAck | C4AfterCommitBeforeProjectionReplay
        );
        {
            let store = DurableWorkLedgerV3::new(&root, OWNER);
            assert!(matches!(
                adopt_v2_to_v3(&store, &backup, ID, |seen| seen == point).await,
                Err(MigrationError::Interrupted(seen)) if seen == point
            ));
        }

        let restarted = DurableWorkLedgerV3::new(&root, OWNER);
        let legacy = DurableWorkStore::new(&root);
        assert_eq!(
            migration_projection(&restarted).await.unwrap().cursor,
            JournalSeq::ZERO
        );
        if was_committed {
            let snapshot = restarted.snapshot().await.unwrap().unwrap();
            assert_eq!(snapshot.schema_version, 3);
            assert_eq!(snapshot.journal.len(), 1);
            assert_eq!(snapshot.works.len(), 2);
            assert_eq!(
                snapshot.works[&work_uid].active_run,
                Some(RunId::new("native-run"))
            );
            assert!(legacy.allocate_work_id(OWNER).await.is_err());
            if point == C4AfterCommitBeforeProjectionReplay {
                let projection = replay_migration_projection(&restarted).await.unwrap();
                assert_eq!(projection.cursor, snapshot.journal_watermark());
                assert_eq!(projection.replay_count, 1);
            }
        } else {
            assert!(restarted.snapshot().await.unwrap().is_none());
            assert_eq!(tree(&root, true), before);
            let header = legacy.load_work(OWNER, WorkId(1)).await.unwrap().unwrap();
            assert_eq!(header.active_run_id, Some(RunId::new("native-run")));
            assert_eq!(dry_run_v2_to_v3(&root).unwrap(), dry_run);
        }

        let receipt = adopt_v2_to_v3(&restarted, &backup, ID, |_| false)
            .await
            .unwrap();
        assert_eq!(receipt.source_fingerprint, report.source_fingerprint);
        assert_eq!(receipt.migrated_works, 2);
        assert_eq!(receipt.journal_seq, JournalSeq(1));
        let snapshot = restarted.snapshot().await.unwrap().unwrap();
        assert_eq!(snapshot.journal.len(), 1);
        assert_eq!(snapshot.journal[0].journal_seq, JournalSeq(1));
        assert!(
            matches!(&snapshot.journal[0].event, LedgerEvent::AdoptV2 { migration_id, source_fingerprint }
            if migration_id == ID && source_fingerprint == &receipt.source_fingerprint)
        );
        assert_eq!(snapshot.works[&work_uid].journal_cursor, JournalSeq(1));
        assert_eq!(
            snapshot.works[&work_uid].active_run,
            Some(RunId::new("native-run"))
        );
        assert!(legacy.allocate_work_id(OWNER).await.is_err());
        let archived = archived_v2_document(&restarted).await.unwrap().unwrap();
        assert_eq!(
            archived.as_bytes(),
            fs::read(backup.join(SOURCE_FILE)).unwrap()
        );
        assert_eq!(
            Digest::from_bytes(archived.as_bytes()),
            receipt.source_fingerprint
        );

        let after = tree(&root, true);
        assert_eq!(
            adopt_v2_to_v3(&restarted, &backup, ID, |_| panic!("retry must not commit"))
                .await
                .unwrap(),
            receipt
        );
        assert!(matches!(
            adopt_v2_to_v3(&restarted, &backup, "different-id", |_| false).await,
            Err(MigrationError::AdoptionConflict)
        ));
        assert_eq!(
            replay_migration_projection(&restarted)
                .await
                .unwrap()
                .replay_count,
            1
        );
        assert_eq!(tree(&root, true), after);

        rollback_from_backup(&backup, &restore).await.unwrap();
        let restored = DurableWorkLedgerV3::new(&restore, OWNER);
        assert!(restored.snapshot().await.unwrap().is_none());
        assert_eq!(dry_run_v2_to_v3(&restore).unwrap(), dry_run);
        let restored_v2 = DurableWorkStore::new(&restore);
        assert_eq!(
            restored_v2
                .load_work(OWNER, WorkId(1))
                .await
                .unwrap()
                .unwrap()
                .active_run_id,
            Some(RunId::new("native-run"))
        );
        assert_eq!(
            restored_v2.allocate_work_id(OWNER).await.unwrap(),
            WorkId(3)
        );
        assert_eq!(tree(&root, true), after);

        fs::write(backup.join(SOURCE_FILE), b"tampered").unwrap();
        let rejected_restore = temp.path().join("rejected-backup");
        assert!(matches!(
            rollback_from_backup(&backup, &rejected_restore).await,
            Err(MigrationError::BackupMismatch(_))
        ));
        assert!(!rejected_restore.exists());
    }

    // 内存和 JSONL 使用相同的原子事务；构造批次后中止应完整丢弃草稿。
    let memory = in_process_v2(OWNER, RUNNING_FIXTURE).await.unwrap();
    let backup = temp.path().join("memory");
    assert!(matches!(
        adopt_v2_to_v3(&memory, &backup, ID, |point| point
            == C2BuildingAtomicBatchBeforeCommit)
        .await,
        Err(MigrationError::Interrupted(
            C2BuildingAtomicBatchBeforeCommit
        ))
    ));
    assert!(memory.snapshot().await.unwrap().is_none());
    assert_eq!(
        adopt_v2_to_v3(&memory, &backup, ID, |_| false)
            .await
            .unwrap()
            .migrated_works,
        1
    );

    let unknown = in_process_v2(OWNER, UNKNOWN_FIXTURE).await.unwrap();
    let backup = temp.path().join("unknown-backup");
    assert!(matches!(
        adopt_v2_to_v3(&unknown, &backup, ID, |_| false).await,
        Err(MigrationError::UnsupportedSchema(99))
    ));
    assert!(!backup.exists());
    assert!(unknown.snapshot().await.unwrap().is_none());

    let root = temp.path().join("changed-source");
    seed_native_v2(&root).await;
    let changed = DurableWorkLedgerV3::new(&root, OWNER);
    let backup = temp.path().join("changed-backup");
    let result = adopt_v2_to_v3(&changed, &backup, ID, |point| {
        if point == C1BeforeCommitAfterFreeze {
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap()
                            .block_on(async {
                                let legacy = DurableWorkStore::new(&root);
                                assert_eq!(
                                    legacy.allocate_work_id(OWNER).await.unwrap(),
                                    WorkId(3)
                                );
                            });
                    })
                    .join()
                    .unwrap();
            });
        }
        false
    })
    .await;
    assert!(matches!(
        result,
        Err(MigrationError::SourceRevisionConflict)
    ));
    assert!(changed.snapshot().await.unwrap().is_none());
    assert!(matches!(
        adopt_v2_to_v3(&changed, &backup, ID, |_| false).await,
        Err(MigrationError::BackupMismatch(_))
    ));
}

async fn seed_native_v2(root: &Path) -> WorkUid {
    let store = DurableWorkStore::new(root);
    let request: WorkRequest = serde_json::from_str(r#"{
        "protocol":1,"workId":1,"runId":"native-run","profile":"worker","prompt":"Check",
        "mode":"task","approval":"headless","recovery":"fail","acceptancePolicy":"report_only","depth":0
    }"#).unwrap();
    let record = WorkRecord::new(request, OWNER, None, None, 100);
    store.begin(record.clone()).await.unwrap();
    let mut open = WorkHeader::from_record(&record, "user");
    open.work_id = WorkId(2);
    open.state = WorkLifecycle::Open;
    open.runs.clear();
    open.active_run_id = None;
    store.create_work(open).await.unwrap();
    let header = store.load_work(OWNER, WorkId(1)).await.unwrap().unwrap();
    WorkUid(header.work_uid)
}

fn main_commits(root: &Path) -> usize {
    tree(root, true)
        .iter()
        .filter(|(path, _)| path.ends_with("/main.jsonl"))
        .map(|(_, bytes)| bytes.iter().filter(|byte| **byte == b'\n').count())
        .sum()
}

fn tree(root: &Path, ignore_live_owner: bool) -> BTreeMap<String, Vec<u8>> {
    fn visit(
        root: &Path,
        path: &Path,
        ignore_live_owner: bool,
        files: &mut BTreeMap<String, Vec<u8>>,
    ) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let child = entry.path();
            let relative = child.strip_prefix(root).unwrap().to_str().unwrap();
            if entry.file_type().unwrap().is_dir() {
                files.insert(format!("{relative}/"), Vec::new());
                visit(root, &child, ignore_live_owner, files);
            } else if !ignore_live_owner || entry.file_name() != "owner.json" {
                files.insert(relative.into(), fs::read(child).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, ignore_live_owner, &mut files);
    files
}
