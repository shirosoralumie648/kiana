use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerChange, LedgerEvent, LedgerRequest, LedgerSnapshot, WorkWriter,
};
use kiana_session::work_d0::{
    CommitError, ConversationId, Digest, IntentRevision, JournalSeq, WorkRevision, WorkUid,
    canonical_json_string,
};
use kiana_session::work_d1::repair::{
    AcceptedArtifact, AttemptReceipt, EffectReconciliation, EffectStatus, LateReceiptReason,
    ReceiptDisposition, ReceiptLedger, RepairDraft, RepairError, RepairFence, RepairState,
    RepairStep, StagedRepair, StagedWrite, commit_repair, compute_repair_closure,
    verify_repair_draft,
};
use kiana_session::work_d1::{
    ArtifactId, AttemptKey, AttemptNo, Generation, PathScope, PlanRevision, ReservationId, StepId,
    WorkspaceDigest,
};

fn ids<const N: usize>(names: [&str; N]) -> BTreeSet<StepId> {
    names.into_iter().map(|name| StepId(name.into())).collect()
}

fn scope<const N: usize>(paths: [&str; N]) -> PathScope {
    PathScope::from_paths(paths).unwrap()
}

fn step<const D: usize, const W: usize>(deps: [&str; D], writes: [&str; W]) -> RepairStep {
    RepairStep {
        required_dependencies: ids(deps),
        writes: scope(writes),
        accepted_artifacts: BTreeMap::new(),
    }
}

fn fence() -> RepairFence {
    RepairFence {
        plan: PlanRevision(3),
        intent: IntentRevision(5),
        workspace: WorkspaceDigest::from_bytes(b"original workspace"),
        generation: Generation(7),
    }
}

fn new_writer() -> (DurableWorkLedgerV3, LedgerRequest) {
    let mut writer = DurableWorkLedgerV3::in_process("work-d1-repair");
    let owner = ConversationId::new("owner").unwrap();
    let mut request = LedgerRequest {
        work_uid: WorkUid::new("repair-work").unwrap(),
        caller: owner.clone(),
        expected: WorkRevision::ZERO,
    };
    let receipt = writer
        .commit(
            request.expected,
            LedgerChange::CreateWork {
                request: request.clone(),
                owner,
                detached: false,
            },
        )
        .unwrap();
    request.expected = receipt.revision;
    (writer, request)
}

fn snapshot(writer: &DurableWorkLedgerV3) -> LedgerSnapshot {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(writer.snapshot())
        .unwrap()
        .unwrap()
}

fn attempt(step: &str, attempt: u32, generation: Generation) -> AttemptKey {
    AttemptKey {
        run: RunId("run-1".into()),
        step: StepId(step.into()),
        attempt: AttemptNo(attempt),
        generation,
    }
}

fn receipt(key: &AttemptKey, seq: u64, outcome: &str) -> AttemptReceipt {
    AttemptReceipt {
        attempt_key: key.clone(),
        terminal_seq: seq,
        effect_key: "publish:repair-work:parser".into(),
        outcome: outcome.into(),
    }
}

#[test]
fn work_d1_repair_alas_closure_touches_only_affected_scope_and_preserves_protected_digests() {
    let artifact = ArtifactId::new("accepted").unwrap();
    let accepted_path = "src/parser/accepted";
    let accepted_digest = Digest::from_bytes(b"accepted bytes");
    let mut independent = step(["base"], ["src/parser_backup"]);
    independent.accepted_artifacts.insert(
        artifact.clone(),
        AcceptedArtifact {
            path: accepted_path.into(),
            digest: accepted_digest.clone(),
        },
    );
    let steps = BTreeMap::from([
        (StepId("base".into()), step([], ["data"])),
        (StepId("failed".into()), step(["base"], ["src/parser"])),
        (
            StepId("downstream".into()),
            step(["failed"], ["dist/parser"]),
        ),
        (
            StepId("conflicting".into()),
            step(["base"], ["dist/parser/cache"]),
        ),
        (StepId("transitive".into()), step(["conflicting"], [])),
        (StepId("independent".into()), independent),
    ]);
    let seeds = ids(["failed"]);
    let closure = compute_repair_closure(&steps, &seeds).unwrap();
    assert_eq!(
        closure.affected,
        ids(["failed", "downstream", "conflicting", "transitive"])
    );
    assert_eq!(
        closure.protected,
        BTreeMap::from([(artifact.clone(), accepted_digest.clone())])
    );

    let (mut writer, request) = new_writer();
    let original = snapshot(&writer);
    let reservation = ReservationId::new("repair-reservation").unwrap();
    let old_attempt = attempt("failed", 1, fence().generation);
    let downstream_attempt = attempt("downstream", 1, fence().generation);
    let untouched_attempt = attempt("independent", 1, fence().generation);
    let workspace = BTreeMap::from([(accepted_path.into(), accepted_digest.clone())]);
    let mut state = RepairState::new(
        request,
        fence(),
        steps.clone(),
        workspace.clone(),
        BTreeSet::from([reservation.clone()]),
    );
    assert!(state.receipts().activate(old_attempt.clone()));
    assert!(state.receipts().activate(downstream_attempt.clone()));
    assert!(state.receipts().activate(untouched_attempt.clone()));
    state.receipts().isolate_attempt(&old_attempt);
    assert_eq!(
        state
            .receipts()
            .record_receipt(receipt(&old_attempt, 1, "late while staging")),
        ReceiptDisposition::Audited(LateReceiptReason::InactiveAttempt)
    );

    let draft = RepairDraft {
        expected: state.fence().clone(),
        affected: closure.affected,
        protected: closure.protected,
        write_scope: scope(["src/parser", "dist/parser"]),
        reservation: reservation.clone(),
        repair_id: "repair-1".into(),
    };
    let failed = StepId("failed".into());
    let digest = Digest::from_bytes(b"repaired");
    let staged = StagedRepair {
        step_updates: BTreeMap::from([(failed.clone(), step([], ["src/parser"]))]),
        writes: BTreeMap::from([(
            "src/parser/result".into(),
            StagedWrite {
                step: failed.clone(),
                digest: Some(digest.clone()),
            },
        )]),
    };
    let verified = verify_repair_draft(&state, &seeds, draft.clone(), staged.clone()).unwrap();

    let mut outside_step = staged.clone();
    outside_step.step_updates.insert(
        untouched_attempt.step.clone(),
        step([], ["src/parser_backup"]),
    );
    assert!(matches!(
        verify_repair_draft(&state, &seeds, draft.clone(), outside_step),
        Err(RepairError::WriteScopeViolation { step, path: None }) if step == untouched_attempt.step
    ));
    for path in [
        "src/parser_backup/result",
        "src/parser/../escaped",
        "dist/parser/result",
    ] {
        let mut outside_write = staged.clone();
        outside_write.writes.insert(
            path.into(),
            StagedWrite {
                step: failed.clone(),
                digest: Some(digest.clone()),
            },
        );
        assert!(matches!(
            verify_repair_draft(&state, &seeds, draft.clone(), outside_write),
            Err(RepairError::WriteScopeViolation { path: Some(rejected), .. }) if rejected == path
        ));
    }
    let mut narrower_draft = draft.clone();
    narrower_draft.write_scope = scope(["dist/parser"]);
    assert!(matches!(
        verify_repair_draft(&state, &seeds, narrower_draft, staged.clone()),
        Err(RepairError::WriteScopeViolation { path: Some(_), .. })
    ));
    for changed in [Some(digest.clone()), None] {
        let mut tampered = staged.clone();
        tampered.writes.insert(
            accepted_path.into(),
            StagedWrite {
                step: failed.clone(),
                digest: changed,
            },
        );
        assert_eq!(
            verify_repair_draft(&state, &seeds, draft.clone(), tampered),
            Err(RepairError::ProtectedArtifactModified {
                artifact: artifact.clone()
            })
        );
    }
    let mut missing_protection = draft.clone();
    missing_protection.protected.clear();
    assert_eq!(
        verify_repair_draft(&state, &seeds, missing_protection, staged.clone()),
        Err(RepairError::ProtectedArtifactModified { artifact })
    );
    let mut oversized_closure = draft.clone();
    oversized_closure
        .affected
        .insert(untouched_attempt.step.clone());
    assert!(matches!(
        verify_repair_draft(&state, &seeds, oversized_closure, staged.clone()),
        Err(RepairError::InvalidDraft(_))
    ));
    let mut no_reservation = draft.clone();
    no_reservation.reservation = ReservationId::new("exhausted").unwrap();
    assert_eq!(
        verify_repair_draft(&state, &seeds, no_reservation.clone(), staged),
        Err(RepairError::BudgetExhausted {
            reservation: no_reservation.reservation
        })
    );

    assert_eq!(state.steps(), &steps);
    assert_eq!(state.workspace(), &workspace);
    assert_eq!(snapshot(&writer), original);
    let outcome = commit_repair(&mut state, &mut writer, verified).unwrap();
    assert_eq!(outcome.receipt.journal_seq, JournalSeq(2));
    assert_eq!(state.steps()[&failed], step([], ["src/parser"]));
    for id in ids(["base", "independent"]) {
        assert_eq!(state.steps()[&id], steps[&id]);
    }
    assert_eq!(state.workspace()[accepted_path], accepted_digest);
    assert_eq!(state.workspace()["src/parser/result"], digest);
    assert_eq!(
        state.receipts().active_attempt(&untouched_attempt.step),
        Some(&untouched_attempt)
    );
    assert!(!state.receipts().activate(old_attempt));
    assert_eq!(
        state
            .receipts()
            .record_receipt(receipt(&downstream_attempt, 10, "late after commit")),
        ReceiptDisposition::Audited(LateReceiptReason::InactiveAttempt)
    );
}

#[test]
fn work_d1_repair_four_fence_cas_rejects_any_drift_and_retries_idempotently() {
    let (mut writer, request) = new_writer();
    let original = snapshot(&writer);
    let expected = fence();
    let seeds = ids(["failed"]);
    let failed = StepId("failed".into());
    let steps = BTreeMap::from([(failed.clone(), step([], ["src"]))]);
    let reservation = ReservationId::new("reservation").unwrap();
    let workspace = BTreeMap::new();
    let mut state = RepairState::new(
        request.clone(),
        expected.clone(),
        steps.clone(),
        workspace.clone(),
        BTreeSet::from([reservation.clone()]),
    );
    let old = attempt("failed", 1, expected.generation);
    assert!(state.receipts().activate(old.clone()));
    let draft = RepairDraft {
        expected: expected.clone(),
        affected: seeds.clone(),
        protected: BTreeMap::new(),
        write_scope: scope(["src"]),
        reservation: reservation.clone(),
        repair_id: "repair-cas".into(),
    };
    let staged = StagedRepair {
        step_updates: BTreeMap::new(),
        writes: BTreeMap::from([(
            "src/file".into(),
            StagedWrite {
                step: failed.clone(),
                digest: Some(Digest::from_bytes(b"repaired")),
            },
        )]),
    };
    let repair = verify_repair_draft(&state, &seeds, draft.clone(), staged.clone()).unwrap();
    let mut different_stage = staged.clone();
    different_stage.writes.get_mut("src/file").unwrap().digest =
        Some(Digest::from_bytes(b"different"));
    let conflicting = verify_repair_draft(&state, &seeds, draft.clone(), different_stage).unwrap();
    let mut alternate_draft = draft.clone();
    alternate_draft.repair_id = "alternate".into();
    let alternate = verify_repair_draft(&state, &seeds, alternate_draft, staged.clone()).unwrap();

    for actual in [
        RepairFence {
            plan: PlanRevision(4),
            ..expected.clone()
        },
        RepairFence {
            intent: IntentRevision(6),
            ..expected.clone()
        },
        RepairFence {
            workspace: WorkspaceDigest::from_bytes(b"drift"),
            ..expected.clone()
        },
        RepairFence {
            generation: Generation(8),
            ..expected.clone()
        },
    ] {
        state.refresh(
            request.expected,
            actual.clone(),
            steps.clone(),
            workspace.clone(),
        );
        assert_eq!(
            commit_repair(&mut state, &mut writer, repair.clone()),
            Err(RepairError::FenceDrift {
                expected: Box::new(expected.clone()),
                actual: Box::new(actual.clone()),
            })
        );
        assert_eq!(state.fence(), &actual);
        assert_eq!(state.steps(), &steps);
        assert_eq!(state.workspace(), &workspace);
        assert_eq!(state.receipts().active_attempt(&failed), Some(&old));
        assert_eq!(snapshot(&writer), original);
    }

    state.refresh(
        WorkRevision::ZERO,
        expected.clone(),
        steps.clone(),
        workspace.clone(),
    );
    assert!(matches!(
        commit_repair(&mut state, &mut writer, repair.clone()),
        Err(RepairError::Writer(CommitError::RevisionConflict { .. }))
    ));
    assert_eq!(snapshot(&writer), original);
    assert_eq!(state.fence(), &expected);
    assert_eq!(state.steps(), &steps);
    assert_eq!(state.workspace(), &workspace);
    assert_eq!(state.receipts().active_attempt(&failed), Some(&old));
    state.refresh(
        request.expected,
        expected.clone(),
        steps.clone(),
        workspace.clone(),
    );

    let committed = commit_repair(&mut state, &mut writer, repair.clone()).unwrap();
    assert!(!committed.already_committed);
    assert_eq!(state.fence().generation, Generation(8));
    assert_eq!(state.fence().plan, PlanRevision(4));
    assert_eq!(state.fence().intent, expected.intent);
    assert_ne!(state.fence().workspace, expected.workspace);
    let journal = snapshot(&writer);
    assert_eq!(journal.journal_watermark(), JournalSeq(2));
    let LedgerEvent::Change {
        change: LedgerChange::RecordAuditEvent { event, .. },
    } = &journal.journal[1].event
    else {
        panic!("expected a committed repair event");
    };
    let value = kiana_json::parse(event).unwrap();
    assert_eq!(*event, canonical_json_string(&value));
    assert_eq!(value["draft"]["repairId"].as_str(), Some("repair-cas"));
    assert_eq!(value["next"]["generation"].as_u64(), Some(8));

    let replay = commit_repair(&mut state, &mut writer, repair).unwrap();
    assert!(replay.already_committed);
    assert_eq!(replay.receipt, committed.receipt);
    assert_eq!(
        commit_repair(&mut state, &mut writer, conflicting),
        Err(RepairError::RepairIdConflict(draft.repair_id.clone()))
    );
    assert!(matches!(
        commit_repair(&mut state, &mut writer, alternate),
        Err(RepairError::FenceDrift { .. })
    ));
    assert_eq!(snapshot(&writer), journal);

    let mut state = RepairState::new(
        request,
        expected,
        steps,
        workspace,
        BTreeSet::from([reservation.clone()]),
    );
    let mut draft = draft;
    draft.repair_id = "revoked".into();
    let repair = verify_repair_draft(&state, &seeds, draft, staged).unwrap();
    state.revoke_reservation(&reservation);
    assert_eq!(
        commit_repair(&mut state, &mut writer, repair),
        Err(RepairError::BudgetExhausted { reservation })
    );
    assert_eq!(snapshot(&writer), journal);
}

#[test]
fn work_d1_repair_late_or_duplicate_receipts_never_advance_state_and_effect_keys_dedup() {
    let mut ledger = ReceiptLedger::default();
    let old = attempt("failed", 1, Generation(7));
    let active = attempt("failed", 2, Generation(8));
    let mut wrong_run = active.clone();
    wrong_run.run = RunId("run-2".into());
    let mut wrong_step = active.clone();
    wrong_step.step = StepId("another-step".into());
    let wrong_generation = attempt("failed", 2, Generation(7));

    assert!(ledger.activate(old.clone()));
    assert_eq!(
        ledger.record_receipt(receipt(&old, 12, "failed")),
        ReceiptDisposition::Advanced
    );
    assert!(ledger.activate(active.clone()));
    let first = receipt(&active, 3, "accepted");
    assert_eq!(
        ledger.record_receipt(first.clone()),
        ReceiptDisposition::Advanced
    );
    assert!(ledger.activate(active.clone()));
    let rejected = [
        (
            receipt(&old, 99, "old attempt"),
            LateReceiptReason::InactiveAttempt,
        ),
        (
            receipt(&wrong_run, 99, "wrong run"),
            LateReceiptReason::InactiveAttempt,
        ),
        (
            receipt(&wrong_step, 99, "wrong step"),
            LateReceiptReason::InactiveAttempt,
        ),
        (
            receipt(&wrong_generation, 99, "wrong generation"),
            LateReceiptReason::InactiveAttempt,
        ),
        (first.clone(), LateReceiptReason::NonMonotonicSequence),
        (
            receipt(&active, 2, "lower sequence"),
            LateReceiptReason::NonMonotonicSequence,
        ),
    ];
    for (late, reason) in &rejected {
        assert_eq!(
            ledger.record_receipt(late.clone()),
            ReceiptDisposition::Audited(*reason)
        );
        assert_eq!(ledger.latest_receipt(&active.step), Some(&first));
    }
    assert_eq!(
        ledger
            .late_receipts_audit()
            .iter()
            .map(|entry| (&entry.receipt, entry.reason))
            .collect::<Vec<_>>(),
        rejected
            .iter()
            .map(|(receipt, reason)| (receipt, *reason))
            .collect::<Vec<_>>()
    );
    assert!(ledger.latest_receipt(&wrong_step.step).is_none());
    let next = receipt(&active, 4, "complete");
    assert_eq!(
        ledger.record_receipt(next.clone()),
        ReceiptDisposition::Advanced
    );
    assert_eq!(ledger.latest_receipt(&active.step), Some(&next));
    assert_eq!(ledger.late_receipts_audit().len(), rejected.len());

    let applied = Cell::new(0);
    let apply = || {
        applied.set(applied.get() + 1);
        Ok::<_, ()>(())
    };
    assert_eq!(
        ledger.reconcile_effect(&first.effect_key, || EffectStatus::NotApplied, apply),
        EffectReconciliation::Confirmed {
            already_applied: false
        }
    );
    assert_eq!(
        ledger.reconcile_effect(
            &next.effect_key,
            || panic!("known effect queried again"),
            apply
        ),
        EffectReconciliation::Confirmed {
            already_applied: true
        }
    );
    assert_eq!(
        ledger.reconcile_effect("external", || EffectStatus::Applied, apply),
        EffectReconciliation::Confirmed {
            already_applied: true
        }
    );
    assert_eq!(
        ledger.reconcile_effect("ambiguous", || EffectStatus::Unknown, apply),
        EffectReconciliation::EscalateUnknown
    );
    assert_eq!(
        ledger.reconcile_effect("failed", || EffectStatus::NotApplied, || Err(())),
        EffectReconciliation::EscalateUnknown
    );
    assert_eq!(applied.get(), 1);
}
