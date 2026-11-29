use std::collections::HashMap;

use kiana_json::js_object::stringify;
use kiana_session_core::recovery::*;
use serde_json::{Value, json};

fn evidence(source: EvidenceSource, id: &str) -> EvidenceLocator {
    EvidenceLocator::new(source, id)
}

fn binding() -> ResumeBindingCheck {
    let active = ResumeBinding {
        profile_hash: "profile".into(),
        tool_schema_hash: "schema".into(),
        binary_version: Some("version".into()),
        contract_sha256: Some("contract".into()),
    };
    ResumeBindingCheck {
        recorded: active.clone(),
        current: active,
    }
}

fn run(id: &str, seq: u64) -> RunFact {
    RunFact {
        work_uid: "work-uid".into(),
        work_id: "work-id".into(),
        run_id: id.into(),
        run_seq: seq,
        revision: 11,
        owner_epoch: 4,
        terminal: None,
        plan_hash: "plan".into(),
        resume_binding: Some(binding()),
        provider_network_attempts: 0,
        dead_letter: None,
        evidence: evidence(EvidenceSource::Ledger, id),
        created_at_ms: 100,
        finished_at_ms: None,
    }
}

fn key() -> ExecutionKey {
    ExecutionKey {
        work_uid: "work-uid".into(),
        work_id: "work-id".into(),
        run_id: "run".into(),
        tool_call_id: "tool-call".into(),
        args_digest: "args".into(),
    }
}

fn approval(status: ApprovalStatus) -> ApprovalFact {
    let binding = ApprovalBinding {
        args_digest: "args".into(),
        resource_scope: "scope".into(),
        policy_version: "policy".into(),
        profile_hash: "profile".into(),
        permission_mode: "confirm".into(),
    };
    ApprovalFact {
        approval_id: "approval".into(),
        key: key(),
        status,
        expires_at_ms: 200,
        binding: binding.clone(),
        current_binding: Some(binding),
        evidence: evidence(EvidenceSource::Approval, "approval"),
    }
}

fn facts() -> RecoveryFacts {
    RecoveryFacts {
        now_ms: 100,
        trigger: RecoveryTrigger::Startup { process_lost: true },
        approvals: vec![],
        executions: vec![],
        runs: vec![run("run", 2)],
        transcript: TranscriptFacts {
            works: vec![WorkTranscriptFacts {
                work_uid: "work-uid".into(),
                work_id: "work-id".into(),
                ..WorkTranscriptFacts::default()
            }],
        },
        background: vec![],
        lease: LeaseView {
            owned: true,
            owner_epoch: 4,
            current_owner_epoch: 4,
        },
    }
}

fn scoped_transcript(facts: &mut RecoveryFacts) -> &mut WorkTranscriptFacts {
    &mut facts.transcript.works[0]
}

fn dangling(facts: &mut RecoveryFacts, effect: EffectClass) {
    scoped_transcript(facts).calls.push(TranscriptCallFact {
        key: key(),
        effect,
        outcome: None,
        evidence: evidence(EvidenceSource::Transcript, "call-entry"),
    });
}

fn execution(phase: ExecutionPhase, approved: bool, id: &str) -> ExecutionFact {
    ExecutionFact {
        key: key(),
        approval_id: approved.then(|| "approval".to_owned()),
        phase,
        evidence: evidence(EvidenceSource::Execution, id),
    }
}

fn dispatch(effect: EffectClass, approved: bool) -> ExecutionFact {
    execution(
        ExecutionPhase::Dispatched {
            effect,
            tool: "tool".into(),
            resource_scope: "scope".into(),
        },
        approved,
        "dispatch",
    )
}

fn terminal(seq: u64, kind: TerminalKind) -> RunTerminalFact {
    RunTerminalFact {
        terminal_seq: seq,
        kind,
    }
}

fn main_writes(plan: &WorkRecoveryPlan) -> impl Iterator<Item = &RecoveryAction> {
    plan.actions.iter().filter(|action| action.requires_write())
}

fn proposal(plan: &WorkRecoveryPlan) -> &RecoveryProposal {
    plan.actions
        .iter()
        .find_map(|action| match action {
            RecoveryAction::Propose { proposal } => Some(proposal),
            _ => None,
        })
        .unwrap()
}

#[test]
fn f1_pending_approval_is_folded_before_dangling_repair() {
    let mut input = facts();
    input.approvals.push(approval(ApprovalStatus::Pending));
    dangling(&mut input, EffectClass::UnsafeToRetry);
    let plan = plan_work_recovery(&input);
    assert_eq!(
        plan.phases_executed,
        [
            RecoveryPhase::ApprovalFacts,
            RecoveryPhase::RunReconcile,
            RecoveryPhase::DanglingRepair,
            RecoveryPhase::ContextRebuild,
        ]
    );
    assert!(matches!(plan.actions.as_slice(), [
        RecoveryAction::HoldPendingApproval { approval_id },
        RecoveryAction::RebuildContext { .. },
    ] if approval_id == "approval"));
    assert_eq!(main_writes(&plan).count(), 0);
}

#[test]
fn f2_approval_resumes_once_only_with_ttl_live_run_and_binding() {
    let mut input = facts();
    let approved = approval(ApprovalStatus::Approved);
    input.approvals = vec![approved.clone(), approved.clone()];
    dangling(&mut input, EffectClass::UnsafeToRetry);
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::ResumeApprovedExecution { key: execution_key, guard, .. }
    ] if *execution_key == key() && guard.expected_revision == 11 && guard.expires_at_ms == 200)
    );

    input.now_ms = 200;
    let plan = plan_work_recovery(&input);
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [
            RecoveryAction::ExpireApproval { .. },
            RecoveryAction::SynthesizeToolResult {
                outcome: ToolOutcome::NotExecuted,
                reason: SyntheticResultReason::ApprovalExpired,
                synthesized: true,
                ..
            },
        ]
    ));

    input.now_ms = 100;
    input.runs[0].terminal = Some(terminal(7, TerminalKind::Succeeded));
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert_eq!(proposal(&plan).reason, ProposalReason::RunTerminal);
    assert_eq!(proposal(&plan).binding.terminal_seq, Some(7));

    input.runs[0].terminal = None;
    let mut changed = approved;
    changed.current_binding.as_mut().unwrap().permission_mode = "other-mode".into();
    input.approvals = vec![changed];
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert_eq!(
        proposal(&plan).reason,
        ProposalReason::ApprovalBindingMismatch
    );
}

#[test]
fn denied_and_expired_approval_results_mean_not_executed() {
    for (status, reason) in [
        (
            ApprovalStatus::Denied,
            SyntheticResultReason::ApprovalDenied,
        ),
        (
            ApprovalStatus::Expired,
            SyntheticResultReason::ApprovalExpired,
        ),
    ] {
        let mut input = facts();
        input.approvals.push(approval(status));
        dangling(&mut input, EffectClass::UnsafeToRetry);
        let plan = plan_work_recovery(&input);
        assert!(
            matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
            RecoveryAction::SynthesizeToolResult { outcome: ToolOutcome::NotExecuted, reason: actual, .. }
        ] if *actual == reason)
        );
    }
}

#[test]
fn f3_and_f12_dispatched_approvals_and_unsafe_tools_go_unknown_without_retry() {
    for (approved, effect, trigger, reason) in [
        (
            true,
            EffectClass::Compensable,
            RecoveryTrigger::Startup { process_lost: true },
            UnknownReason::ProcessLostAfterDispatch,
        ),
        (
            false,
            EffectClass::UnsafeToRetry,
            RecoveryTrigger::Reconnect { network_lost: true },
            UnknownReason::NetworkPartition,
        ),
        (
            false,
            EffectClass::Unknown,
            RecoveryTrigger::Startup { process_lost: true },
            UnknownReason::ProcessLostAfterDispatch,
        ),
    ] {
        let mut input = facts();
        input.trigger = trigger;
        if approved {
            input.approvals.push(approval(ApprovalStatus::Approved));
            input.now_ms = 500;
        }
        let dispatched = dispatch(effect, approved);
        input.executions.extend([dispatched.clone(), dispatched]);
        dangling(&mut input, effect);
        let plan = plan_work_recovery(&input);
        assert!(
            matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
            RecoveryAction::MarkOutcomeUnknown { reason: actual, .. },
            RecoveryAction::SynthesizeToolResult { outcome: ToolOutcome::OutcomeUnknown, effect: actual_effect, synthesized: true, .. },
            RecoveryAction::NeedsManualReconciliation { cause: ReconciliationCause::OutcomeUnknown, freeze_new_writes: true, .. },
        ] if *actual == reason && *actual_effect == effect)
        );
        assert_eq!(proposal(&plan).reason, ProposalReason::OutcomeUnknown);
    }
}

#[test]
fn f4_and_f5_use_durable_result_and_completion_evidence() {
    let mut input = facts();
    dangling(&mut input, EffectClass::UnsafeToRetry);
    input
        .executions
        .push(dispatch(EffectClass::UnsafeToRetry, false));
    input.executions.push(execution(
        ExecutionPhase::Result {
            result: ExecutionResult {
                status: EffectStatus::Succeeded,
                output_digest: Some("result-hash".into()),
                result_ref: Some("evidence-lookup".into()),
            },
        },
        false,
        "result",
    ));
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::RestoreRecordedToolResult { result, .. }
    ] if result.result_ref.as_deref() == Some("evidence-lookup"))
    );

    let calls = std::mem::take(&mut scoped_transcript(&mut input).calls);
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::TranscriptResultMissing)
    );
    scoped_transcript(&mut input).calls = calls;

    let ExecutionPhase::Result { result } = &mut input.executions[1].phase else {
        panic!("expected result");
    };
    result.result_ref = None;
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::TranscriptResultMissing)
    );

    let transcript = scoped_transcript(&mut input);
    transcript.calls[0].outcome = Some(ToolOutcome::Succeeded);
    let completion = evidence(EvidenceSource::Transcript, "completion");
    transcript.runs.push(TranscriptRunFact {
        run_id: "run".into(),
        state: TranscriptRunState::ReadyToFinalize {
            kind: TerminalKind::Succeeded,
        },
        evidence: completion.clone(),
    });
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::FinalizeRun { terminal: TerminalKind::Succeeded, evidence, expected_revision: 11, .. }
    ] if *evidence == completion)
    );

    input.runs[0].terminal = Some(terminal(10, TerminalKind::Succeeded));
    assert_eq!(main_writes(&plan_work_recovery(&input)).count(), 0);
}

#[test]
fn three_source_conflict_cites_each_contradiction_and_freezes_the_work() {
    let mut input = facts();
    let denied = approval(ApprovalStatus::Denied);
    input.approvals.push(denied.clone());
    dangling(&mut input, EffectClass::UnsafeToRetry);
    let transcript = scoped_transcript(&mut input);
    transcript.calls[0].outcome = Some(ToolOutcome::Succeeded);
    let call = transcript.calls[0].evidence.clone();
    let finish = evidence(EvidenceSource::Transcript, "uncommitted-terminal");
    transcript.runs.push(TranscriptRunFact {
        run_id: "run".into(),
        state: TranscriptRunState::Terminal {
            terminal: terminal(10, TerminalKind::Succeeded),
        },
        evidence: finish.clone(),
    });
    let plan = plan_work_recovery(&input);
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::NeedsManualReconciliation {
            cause: ReconciliationCause::SourceConflict,
            freeze_new_writes: true,
            ..
        }]
    ));
    assert!(plan.conflicts.contains(&SourceConflict {
        kind: SourceConflictKind::ApprovalVsTranscript,
        evidence: [denied.evidence, call],
    }));
    assert!(plan.conflicts.contains(&SourceConflict {
        kind: SourceConflictKind::LedgerVsTranscript,
        evidence: [input.runs[0].evidence.clone(), finish],
    }));
    for conflict in &plan.conflicts {
        assert!(
            plan.report
                .proposals
                .iter()
                .any(|proposal| proposal.evidence == conflict.evidence)
        );
    }
}

#[test]
fn execution_key_collision_never_runs_either_argument_version() {
    let mut input = facts();
    input.approvals.push(approval(ApprovalStatus::Approved));
    let mut conflicting_dispatch = dispatch(EffectClass::UnsafeToRetry, true);
    conflicting_dispatch.key.args_digest = "wrong-args".into();
    input.executions.push(conflicting_dispatch);
    let plan = plan_work_recovery(&input);
    assert_eq!(
        plan.conflicts[0].kind,
        SourceConflictKind::ApprovalVsExecution
    );
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::NeedsManualReconciliation { .. }]
    ));
}

#[test]
fn f7_and_f8_durability_failure_preserves_side_effect_semantics() {
    let mut input = facts();
    dangling(&mut input, EffectClass::UnsafeToRetry);
    input.executions.push(execution(
        ExecutionPhase::DispatchWriteFailed,
        false,
        "enospc-dispatch",
    ));
    let plan = plan_work_recovery(&input);
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::DispatchPersistenceFailed {
                error: EnvErrorKind::Permanent,
            })
    );
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::SynthesizeToolResult {
            outcome: ToolOutcome::NotExecuted,
            ..
        }]
    ));

    input.executions = vec![
        dispatch(EffectClass::UnsafeToRetry, false),
        execution(
            ExecutionPhase::OutcomeUnknown {
                reason: UnknownReason::ResultWriteFailed,
            },
            false,
            "enospc-result",
        ),
    ];
    let plan = plan_work_recovery(&input);
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [
            RecoveryAction::SynthesizeToolResult {
                outcome: ToolOutcome::OutcomeUnknown,
                ..
            },
            RecoveryAction::NeedsManualReconciliation { .. },
        ]
    ));
}

#[test]
fn f9_late_receipts_use_sequences_and_preserve_current_run() {
    let mut input = facts();
    input.trigger = RecoveryTrigger::BackgroundSweep;
    input.runs[0].terminal = Some(terminal(4, TerminalKind::Succeeded));
    input.runs[0].finished_at_ms = Some(20);
    let mut old = run("old", 1);
    old.terminal = Some(terminal(3, TerminalKind::Succeeded));
    old.finished_at_ms = Some(200);
    input.runs.push(old);
    let receipt = TerminalReceipt {
        work_uid: "work-uid".into(),
        work_id: "work-id".into(),
        run_id: "old".into(),
        run_seq: 1,
        terminal: terminal(3, TerminalKind::Succeeded),
        owner_epoch: 4,
        challenges_acceptance: true,
        evidence: evidence(EvidenceSource::Background, "late-finish"),
    };
    let duplicate_current = TerminalReceipt {
        run_id: "run".into(),
        run_seq: 2,
        terminal: terminal(4, TerminalKind::Succeeded),
        challenges_acceptance: false,
        evidence: evidence(EvidenceSource::Background, "duplicate-finish"),
        ..receipt.clone()
    };
    input.background = vec![
        BackgroundFact::RunResult(duplicate_current),
        BackgroundFact::RunResult(receipt.clone()),
        BackgroundFact::RunResult(receipt),
    ];
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::ArchiveLateResult { archive: late },
        RecoveryAction::ArchiveLateResult { archive: duplicate },
    ] if late.reason == LateResultReason::StaleRun
        && late.receipt.run_id == "old"
        && duplicate.reason == LateResultReason::DuplicateTerminal)
    );
    assert_eq!(
        proposal(&plan).action,
        RecoveryProposalAction::ReviewLateResult
    );
    assert_eq!(proposal(&plan).binding.run_id, "run");

    input.runs.reverse();
    input.runs[0].finished_at_ms = Some(1);
    input.runs[1].finished_at_ms = Some(5_000);
    assert_eq!(plan_work_recovery(&input), plan);
}

#[test]
fn f10_unowned_stale_holder_and_stale_run_emit_audit_and_zero_writes() {
    for (lease, run_epoch) in [
        (
            LeaseView {
                owned: false,
                owner_epoch: 4,
                current_owner_epoch: 4,
            },
            4,
        ),
        (
            LeaseView {
                owned: true,
                owner_epoch: 3,
                current_owner_epoch: 4,
            },
            4,
        ),
        (
            LeaseView {
                owned: true,
                owner_epoch: 4,
                current_owner_epoch: 4,
            },
            3,
        ),
    ] {
        let mut input = facts();
        input.lease = lease;
        input.runs[0].owner_epoch = run_epoch;
        dangling(&mut input, EffectClass::UnsafeToRetry);
        input.approvals.push(approval(ApprovalStatus::Approved));
        let plan = plan_work_recovery(&input);
        assert_eq!(main_writes(&plan).count(), 0);
        assert_eq!(plan.report.planned_write_count, 0);
        assert!(plan.report.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic,
            RecoveryAudit::LeaseUnowned | RecoveryAudit::StaleOwnerEpoch { .. }
        )));
    }
}

#[test]
fn f11_provider_exhaustion_interrupts_and_allows_a_forward_resume() {
    let mut input = facts();
    input.trigger = RecoveryTrigger::Reconnect { network_lost: true };
    input.runs[0].provider_network_attempts = 2;
    assert_eq!(main_writes(&plan_work_recovery(&input)).count(), 0);
    input.runs[0].provider_network_attempts = 3;
    let plan = plan_work_recovery(&input);
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::FinalizeRun {
            terminal: TerminalKind::InterruptedNetwork,
            ..
        }]
    ));
    input.runs[0].terminal = Some(terminal(10, TerminalKind::InterruptedNetwork));
    input.trigger = RecoveryTrigger::UserResume {
        work_uid: "work-uid".into(),
    };
    assert!(matches!(
        main_writes(&plan_work_recovery(&input))
            .collect::<Vec<_>>()
            .as_slice(),
        [RecoveryAction::ResumeForward { .. },]
    ));
}

#[test]
fn f13_and_f14_background_loss_and_notification_deduplication() {
    let mut input = facts();
    input.runs.clear();
    input.transcript.works.clear();
    let task = |id: &str, state, work_backed| {
        BackgroundFact::Task(BackgroundTaskFact {
            task_id: id.into(),
            owner_epoch: 4,
            work_backed,
            attempts: u8::from(state == BackgroundState::Dispatched),
            state,
            evidence: evidence(EvidenceSource::Background, id),
        })
    };
    let to_notify = BackgroundState::Terminal {
        terminal_seq: 8,
        notified: false,
    };
    input.background = vec![
        task("queued", BackgroundState::Queued, false),
        task("lost", BackgroundState::Queued, false),
        task("lost", BackgroundState::Dispatched, false),
        task("work-backed", BackgroundState::Queued, true),
        task("terminal", to_notify, false),
        task("terminal", to_notify, false),
        task("done", to_notify, false),
        task(
            "done",
            BackgroundState::Terminal {
                terminal_seq: 8,
                notified: true,
            },
            false,
        ),
    ];
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(main_writes(&plan).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::MarkBackgroundNeverStarted { task_id: queued },
        RecoveryAction::NotifyBackgroundTerminal { task_id: terminal, terminal_seq: 8 },
    ] if queued == "queued" && terminal == "terminal")
    );
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::BackgroundOutcomeUnknown)
    );
}

#[test]
fn f6_checkpoint_read_validates_coverage_and_v2_is_hint_only() {
    let mut input = facts();
    let transcript = scoped_transcript(&mut input);
    transcript.mode = RecoveryMode::RebuildContext;
    transcript.entries = vec![
        TranscriptEntryFact::from_bytes("entry-a".into(), b"abc"),
        TranscriptEntryFact::from_bytes("entry-b".into(), b"another entry"),
    ];
    assert_eq!(
        transcript.entries[0].content_digest,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let checkpoint = WorkContextCheckpointV3 {
        work_uid: "work-uid".into(),
        work_id: "work-id".into(),
        run_id: "run".into(),
        base_entry_id: "entry-a".into(),
        covered_entry_ids: vec!["entry-a".into(), "entry-b".into()],
        covered_digest: covered_entries_digest(&transcript.entries),
        summary: "private checkpoint summary".into(),
        created_at_ms: 300,
        policy_version: WORK_CHECKPOINT_POLICY_VERSION,
        replay_schema_version: RECOVERY_REPLAY_SCHEMA_VERSION,
    };
    let v2 = WorkContextCheckpointV2 {
        covered_entry_ids: vec!["entry-a".into()],
        summary: "older unbound summary".into(),
    };
    transcript.checkpoints_v2.push(v2.clone());
    let wrong_work = WorkContextCheckpointV3 {
        work_uid: "different-work".into(),
        ..checkpoint.clone()
    };
    let corrupt = WorkContextCheckpointV3 {
        covered_digest: "truncated".into(),
        ..checkpoint.clone()
    };
    transcript.checkpoints_v3 = vec![checkpoint.clone(), wrong_work.clone(), corrupt.clone()];
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert!(
        matches!(plan.actions.last(), Some(RecoveryAction::RebuildContext {
        source: ContextSource::CheckpointV3 { checkpoint: chosen }, ..
    }) if *chosen == checkpoint)
    );

    let transcript = scoped_transcript(&mut input);
    let missing = WorkContextCheckpointV3 {
        covered_entry_ids: vec!["entry-a".into(), "missing".into()],
        ..checkpoint.clone()
    };
    transcript.checkpoints_v3 = vec![wrong_work, corrupt, missing];
    let plan = plan_work_recovery(&input);
    assert!(
        matches!(plan.actions.last(), Some(RecoveryAction::RebuildContext {
        source: ContextSource::ScopedTranscript { entry_ids, v2_hint: Some(hint) }, ..
    }) if entry_ids == &["entry-a", "entry-b"] && hint.unbound && hint.checkpoint == v2)
    );
    assert_eq!(
        plan.report
            .diagnostics
            .iter()
            .filter(|diagnostic| **diagnostic == RecoveryAudit::RejectedCheckpoint)
            .count(),
        3
    );

    let transcript = scoped_transcript(&mut input);
    transcript.entries.reverse();
    assert!(!checkpoint.validates(
        &transcript.work_uid,
        &transcript.work_id,
        &transcript.entries
    ));
    assert!(
        !plan
            .report
            .to_json_string()
            .contains("private checkpoint summary")
    );
    assert!(
        !plan
            .report
            .to_json_string()
            .contains("older unbound summary")
    );
}

#[test]
fn sha256_covers_empty_two_padding_blocks_and_multiple_input_blocks() {
    for (data, digest) in [
        (
            &b""[..],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            &b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"[..],
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            &[b'a'; 1_000_000][..],
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
    ] {
        assert_eq!(
            TranscriptEntryFact::from_bytes(String::new(), data).content_digest,
            digest
        );
    }
}

#[test]
fn f15_resume_and_pending_approval_fail_closed_on_binding_drift() {
    let mut input = facts();
    input.runs[0].terminal = Some(terminal(5, TerminalKind::Interrupted));
    let cases = [
        (
            ResumeDrift::ProfileHash,
            ResumeBinding {
                profile_hash: "new".into(),
                ..binding().current
            },
        ),
        (
            ResumeDrift::ToolSchemaHash,
            ResumeBinding {
                tool_schema_hash: "new".into(),
                ..binding().current
            },
        ),
        (
            ResumeDrift::BinaryVersion,
            ResumeBinding {
                binary_version: None,
                ..binding().current
            },
        ),
        (
            ResumeDrift::ContractSha256,
            ResumeBinding {
                contract_sha256: None,
                ..binding().current
            },
        ),
    ];
    for (field, active) in cases {
        input.runs[0].resume_binding.as_mut().unwrap().current = active;
        let plan = plan_work_recovery(&input);
        assert_eq!(main_writes(&plan).count(), 0);
        assert_eq!(proposal(&plan).action, RecoveryProposalAction::Resume);
        assert_eq!(
            proposal(&plan).reason,
            ProposalReason::ResumeBindingDrift {
                fields: vec![field]
            }
        );
    }

    input.runs[0].terminal = None;
    input.runs[0].resume_binding.as_mut().unwrap().current = ResumeBinding {
        tool_schema_hash: "new".into(),
        ..binding().current
    };
    input.approvals.push(approval(ApprovalStatus::Approved));
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert_eq!(
        proposal(&plan).reason,
        ProposalReason::ResumeBindingDrift {
            fields: vec![ResumeDrift::ToolSchemaHash]
        }
    );
}

#[test]
fn f16_crash_loop_survives_restart_and_only_user_can_clear_dead_letter() {
    let signature = CrashSignature {
        phase: RecoveryPhase::DanglingRepair,
        work_uid: "work-uid".into(),
        run_id: "run".into(),
        last_persisted_event_id: Some("last-event".into()),
        error_class: ErrorClass::Unknown,
    };
    for second in [
        signature.clone(),
        CrashSignature {
            phase: RecoveryPhase::ContextRebuild,
            ..signature.clone()
        },
    ] {
        let mut guard = DeadLetterGuard::default();
        assert!(guard.begin_attempt());
        assert!(!guard.begin_attempt());
        let persisted = guard.to_json_string();
        let mut guard: DeadLetterGuard = serde_json::from_str(&persisted).unwrap();
        assert!(guard.in_flight());
        assert!(
            guard
                .finish_failure(
                    &signature,
                    200,
                    evidence(EvidenceSource::Ledger, "failure-1")
                )
                .is_none()
        );
        assert!(guard.begin_attempt());
        let letter = guard
            .finish_failure(&second, 300, evidence(EvidenceSource::Ledger, "failure-2"))
            .unwrap()
            .clone();
        assert_eq!(letter.attempts, 2);
        assert_eq!(letter.signature, second.digest());
        assert_eq!(letter.first_seen_ms, 200);
        assert_eq!(letter.last_seen_ms, 300);
        assert!(!guard.begin_attempt());
        guard.finish_success();
        let mut input = facts();
        input.runs[0].dead_letter = Some(letter);
        let plan = plan_work_recovery(&input);
        assert!(matches!(
            main_writes(&plan).collect::<Vec<_>>().as_slice(),
            [RecoveryAction::NeedsManualReconciliation {
                cause: ReconciliationCause::DeadLetter,
                freeze_new_writes: true,
                ..
            }]
        ));
        assert_eq!(plan.report.dead_letters.len(), 1);
        assert_eq!(proposal(&plan).reason, ProposalReason::DeadLetter);

        assert!(!guard.decide(DeadLetterDecision::ClearDeadLetter, Decider::System));
        assert!(!guard.decide(
            DeadLetterDecision::ClearDeadLetter,
            Decider::AuthorizedHostPolicy
        ));
        assert!(guard.decide(DeadLetterDecision::ClearDeadLetter, Decider::User));
        assert_eq!(guard.recovery_attempts(), 0);
        assert!(guard.begin_attempt());
    }
}

#[test]
fn proposals_supersede_on_each_binding_change_and_apply_at_most_once() {
    let mut input = facts();
    input.runs[0].terminal = Some(terminal(7, TerminalKind::Interrupted));
    input.runs[0].resume_binding = None;
    let plan = plan_work_recovery(&input);
    let initial = proposal(&plan);
    let binding = initial.binding.clone();
    let decision = RecoveryDecision {
        proposal_id: initial.proposal_id.clone(),
        expected_plan_hash: binding.plan_hash.clone(),
        decision: ProposalDecision::Apply,
        decided_by: Decider::User,
    };
    for changed in [
        ProposalBinding {
            work_uid: "other".into(),
            ..binding.clone()
        },
        ProposalBinding {
            run_id: "new-run".into(),
            ..binding.clone()
        },
        ProposalBinding {
            run_seq: 100,
            ..binding.clone()
        },
        ProposalBinding {
            terminal_seq: None,
            ..binding.clone()
        },
        ProposalBinding {
            epoch: 90,
            ..binding.clone()
        },
        ProposalBinding {
            plan_hash: "new-plan".into(),
            ..binding.clone()
        },
    ] {
        let mut proposal = initial.clone();
        assert_eq!(
            proposal.decide(&changed, &decision, 100),
            Some(ProposalState::Superseded)
        );
        assert_eq!(proposal.decide(&binding, &decision, 100), None);
    }

    let mut proposal = initial.clone();
    let unauthed = RecoveryDecision {
        decided_by: Decider::System,
        ..decision.clone()
    };
    assert_eq!(proposal.decide(&binding, &unauthed, 100), None);
    assert_eq!(
        proposal.decide(&binding, &decision, 100),
        Some(ProposalState::Applied)
    );
    assert_eq!(proposal.decide(&binding, &decision, 100), None);
    assert_eq!(
        proposal.refresh(
            &ProposalBinding {
                epoch: 90,
                ..binding.clone()
            },
            101
        ),
        ProposalState::Applied
    );

    let mut proposal = initial.clone();
    proposal.expires_at_ms = Some(101);
    assert_eq!(
        proposal.decide(&binding, &decision, 101),
        Some(ProposalState::Expired)
    );

    input.now_ms += 1;
    assert!(
        plan_work_recovery(&input)
            .actions
            .iter()
            .any(|action| matches!(
                action,
                RecoveryAction::Propose { proposal } if proposal.proposal_id == initial.proposal_id
            ))
    );
}

fn transient_attribution() -> FailureAttribution {
    FailureAttribution {
        error_class: ErrorClass::Tool(ToolErrorKind::Transient),
        step_id: Some("step".into()),
        run_id: "run".into(),
        role: AttributionRole::Tool,
        tool: Some("read".into()),
        first_bad_event_id: "failed".into(),
        evidence_locator: evidence(EvidenceSource::Transcript, "failed"),
        confidence: AttributionConfidence::Observed,
        source: AttributionSource::Deterministic,
    }
}

fn fingerprint(digest: &str) -> ActionFingerprint {
    ActionFingerprint {
        tool: "read".into(),
        args_digest: digest.into(),
        target_resource: "input".into(),
    }
}

#[test]
fn retry_gate_needs_all_four_conditions_and_persists_budget() {
    let mut gate = RetryGate {
        last_signal_digest: Some("old".into()),
        last_failed_action: Some(fingerprint("args")),
        ..RetryGate::default()
    };
    let initial = gate.clone();
    let attribution = transient_attribution();
    let failing = FailureAttribution {
        error_class: ErrorClass::Spec,
        ..attribution.clone()
    };
    let signal = ExternalSignal {
        kind: SignalKind::Test,
        event_ids: vec!["external-event".into()],
        digest: "new".into(),
    };
    let scope = RetryScope::Step;
    let action = fingerprint("changed-args");
    assert_eq!(
        gate.request(scope, &failing, Some(&signal), &action),
        Err(RetryBlocked::NonRetryableError)
    );
    assert_eq!(
        gate.request(scope, &attribution, None, &action),
        Err(RetryBlocked::NoNewExternalSignal)
    );
    let old = ExternalSignal {
        digest: "old".into(),
        ..signal.clone()
    };
    assert_eq!(
        gate.request(scope, &attribution, Some(&old), &action),
        Err(RetryBlocked::NoNewExternalSignal)
    );
    assert_eq!(
        gate.request(scope, &attribution, Some(&signal), &fingerprint("args")),
        Err(RetryBlocked::RepeatedAction)
    );
    assert_eq!(gate, initial);
    assert_eq!(
        gate.request(scope, &attribution, Some(&signal), &action),
        Ok(())
    );
    assert_eq!(gate.budget.remaining(scope), 2);
    let persisted = stringify(&serde_json::to_value(&gate).unwrap());
    assert_eq!(serde_json::from_str::<RetryGate>(&persisted).unwrap(), gate);

    for scope in [
        RetryScope::Step,
        RetryScope::WorkResume,
        RetryScope::Replan,
        RetryScope::Recovery,
    ] {
        let mut gate = RetryGate {
            budget: RetryBudget {
                step: 3,
                work_resume: 3,
                replan: 3,
                recovery: 2,
            },
            ..initial.clone()
        };
        assert_eq!(
            gate.request(scope, &attribution, Some(&signal), &action),
            Err(RetryBlocked::ExhaustedBudget)
        );
    }

    let schedule = BackoffKind::Tool.schedule(0, 50_000, 499);
    assert_eq!(schedule.remaining_ms(50_100), 399);
    assert_eq!(schedule.remaining_ms(50_500), 0);
    assert_eq!(schedule.remaining_ms(49_999), 30_000);
    assert_eq!(schedule.remaining_ms(170_001), 30_000);
    let provider = BackoffKind::Provider.schedule(63, 100, 299_999);
    assert_eq!(provider.remaining_ms(100), 299_999);
}

#[test]
fn failure_locator_walks_only_same_run_causal_ancestors_after_checkpoint() {
    let event = |id: &str, seq, status, predecessors: Vec<&str>| CausalEvent {
        event_id: id.into(),
        work_uid: "work".into(),
        run_id: "run".into(),
        seq,
        predecessors: predecessors.into_iter().map(str::to_owned).collect(),
        status,
        step_id: Some("step".into()),
        role: AttributionRole::Worker,
        tool: None,
        evidence_locator: evidence(EvidenceSource::Transcript, id),
    };
    use FailureEventStatus::*;
    let events = vec![
        event(
            "end",
            7,
            RetryableError(ErrorClass::Verification),
            vec!["middle", "before", "foreign"],
        ),
        event("unrelated", 3, FatalError(ErrorClass::Spec), vec![]),
        event("checkpoint", 2, CommittedBoundary, vec![]),
        event("before", 1, FatalError(ErrorClass::Spec), vec![]),
        event("first", 4, FatalError(ErrorClass::Orchestration), vec![]),
        event(
            "middle",
            5,
            FatalError(ErrorClass::Tool(ToolErrorKind::Deterministic)),
            vec!["first"],
        ),
        event("debit", 6, BudgetDebit, vec![]),
        CausalEvent {
            run_id: "other".into(),
            ..event("foreign", 3, FatalError(ErrorClass::Spec), vec![])
        },
    ];
    let attribution =
        locate_first_bad_event(&events, "work", "run", FailureEnd::Event("end")).unwrap();
    assert_eq!(attribution.first_bad_event_id, "first");
    assert_eq!(attribution.error_class, ErrorClass::Orchestration);
    assert_eq!(attribution.source, AttributionSource::Deterministic);
    assert_eq!(
        locate_first_bad_event(&events, "work", "run", FailureEnd::BudgetExhausted)
            .unwrap()
            .first_bad_event_id,
        "debit"
    );
    assert!(locate_first_bad_event(&events, "work", "run", FailureEnd::Event("foreign")).is_none());
    let lost =
        locate_first_bad_event(&events[2..5], "work", "run", FailureEnd::ProcessLost).unwrap();
    assert_eq!(lost.first_bad_event_id, "first");

    let hypothesis = FailureAttribution {
        source: AttributionSource::ModelHypothesis,
        ..transient_attribution()
    };
    let signal = ExternalSignal {
        kind: SignalKind::Compiler,
        digest: "new".into(),
        event_ids: vec!["event".into()],
    };
    assert_eq!(
        RetryGate::default().request(
            RetryScope::Step,
            &hypothesis,
            Some(&signal),
            &fingerprint("new")
        ),
        Err(RetryBlocked::NonDeterministicAttribution)
    );
}

#[test]
fn effect_registry_distinguishes_trusted_tools_from_advisory_hints() {
    let registry = EffectRegistry::default();
    for tool in ["read", "grep", "ls", "find"] {
        assert_eq!(registry.classify_builtin(tool), EffectClass::PureRead);
        assert!(registry.classify_builtin(tool).is_safe_to_auto_retry());
    }
    assert_eq!(registry.classify_builtin("edit"), EffectClass::Compensable);
    assert_eq!(
        registry.classify_builtin("write"),
        EffectClass::IdempotentWrite
    );
    assert_eq!(
        registry.classify_builtin("bash"),
        EffectClass::UnsafeToRetry
    );
    assert_eq!(
        registry.classify_builtin("network"),
        EffectClass::UnsafeToRetry
    );
    assert_eq!(
        registry.classify_mcp(
            "read",
            McpEffectHints {
                read_only: true,
                idempotent: true
            }
        ),
        EffectClass::Unknown
    );
    assert_eq!(
        registry.classify_builtin("unregistered"),
        EffectClass::Unknown
    );
    for class in [
        EffectClass::Unknown,
        EffectClass::UnsafeToRetry,
        EffectClass::Compensable,
    ] {
        assert!(!class.is_safe_to_auto_retry_with(Some("hash"), &key()));
    }
    let class = EffectClass::IdempotentWrite;
    assert!(!class.is_safe_to_auto_retry());
    assert!(!class.is_safe_to_auto_retry_with(None, &key()));
    assert!(class.is_safe_to_auto_retry_with(Some("hash"), &key()));
    assert!(!class.is_safe_to_auto_retry_with(
        Some("hash"),
        &ExecutionKey {
            args_digest: String::new(),
            ..key()
        }
    ));
}

#[test]
fn explicit_modes_and_debug_replay_preserve_replay_boundary() {
    let mut input = facts();
    input.trigger = RecoveryTrigger::UserResume {
        work_uid: "work-uid".into(),
    };
    let state = scoped_transcript(&mut input);
    state.mode = RecoveryMode::ReplayUserPrompt;
    state
        .entries
        .push(TranscriptEntryFact::from_bytes("user".into(), b"prompt"));
    state.user_prompt = Some(UserPromptFact::Interrupted("user".into()));
    assert!(
        matches!(main_writes(&plan_work_recovery(&input)).collect::<Vec<_>>().as_slice(), [
        RecoveryAction::ReplayUserPrompt { entry_id, .. }
    ] if entry_id == "user")
    );
    scoped_transcript(&mut input).user_prompt =
        Some(UserPromptFact::ReplayDispatched("user".into()));
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::ReplayAlreadyDispatched)
    );
    let state = scoped_transcript(&mut input);
    state.mode = RecoveryMode::RestoreWorkspace;
    state.workspace_checkpoint_id = Some("checkpoint".into());
    let plan = plan_work_recovery(&input);
    assert_eq!(main_writes(&plan).count(), 0);
    assert_eq!(
        proposal(&plan).action,
        RecoveryProposalAction::RestoreWorkspace
    );

    let recorded = HashMap::from([("first".to_owned(), "recorded model output")]);
    let version = RECOVERY_REPLAY_SCHEMA_VERSION;
    assert_eq!(
        debug_replay(version, &["first".into()], &recorded),
        Ok(vec![&"recorded model output"])
    );
    assert_eq!(
        debug_replay(version, &["first".into(), "missing".into()], &recorded),
        Err(Unreplayable {
            replay_schema_version: version,
            missing_event_ids: vec!["missing".into()]
        })
    );
    assert!(debug_replay(version + 1, &["first".into()], &recorded).is_err());
}

#[test]
fn recovery_json_uses_js_number_and_key_order_and_report_has_no_raw_evidence() {
    let mut input = facts();
    let mut approval = approval(ApprovalStatus::Approved);
    approval.binding.resource_scope = "secret-resource-path".into();
    approval.evidence = evidence(EvidenceSource::Approval, "secret-locator");
    input.approvals.push(approval);
    let plan = plan_work_recovery(&input);
    let wire = plan.to_json_string();
    let value: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(wire, stringify(&value));
    assert_eq!(
        serde_json::from_value::<WorkRecoveryPlan>(value).unwrap(),
        plan
    );
    assert!(wire.starts_with(r#"{"phases_executed":["approval_facts","run_reconcile","dangling_repair","context_rebuild"],"write_epoch":4,"actions":"#));
    let proposal = proposal(&plan);
    assert_eq!(
        proposal.to_json_string(),
        stringify(&serde_json::to_value(proposal).unwrap())
    );
    let report = plan.report.to_json_string();
    assert!(plan.report.ephemeral);
    assert_eq!(plan.report.nondeterminism_sources.len(), 5);
    assert!(!report.contains("secret-resource-path"));
    assert!(!report.contains("secret-locator"));
    assert!(!report.contains("work-uid"));
    assert!(
        serde_json::from_value::<EvidenceLocator>(json!({
            "source": "approval", "record_digest": "secret-locator"
        }))
        .is_err()
    );
}

#[test]
fn completion_evidence_blocks_an_undispatched_approval() {
    let mut input = facts();
    let approved = approval(ApprovalStatus::Approved);
    input.approvals.push(approved.clone());
    let completion = evidence(
        EvidenceSource::Transcript,
        "completed-with-pending-approval",
    );
    scoped_transcript(&mut input).runs.push(TranscriptRunFact {
        run_id: "run".into(),
        state: TranscriptRunState::ReadyToFinalize {
            kind: TerminalKind::Succeeded,
        },
        evidence: completion.clone(),
    });
    let plan = plan_work_recovery(&input);
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::NeedsManualReconciliation {
            cause: ReconciliationCause::SourceConflict,
            ..
        }]
    ));
    assert_eq!(proposal(&plan).evidence, [approved.evidence, completion]);
}

#[test]
fn stale_current_receipt_is_rejected_before_any_approval_dispatch() {
    let mut input = facts();
    input.approvals.push(approval(ApprovalStatus::Approved));
    input
        .background
        .push(BackgroundFact::RunResult(TerminalReceipt {
            work_uid: key().work_uid,
            work_id: key().work_id,
            run_id: key().run_id,
            run_seq: 2,
            terminal: terminal(4, TerminalKind::Succeeded),
            owner_epoch: 3,
            challenges_acceptance: false,
            evidence: evidence(EvidenceSource::Background, "stale-owner-receipt"),
        }));
    let plan = plan_work_recovery(&input);
    assert!(
        plan.report
            .diagnostics
            .contains(&RecoveryAudit::StaleOwnerEpoch {
                observed: 3,
                current: 4,
            })
    );
    assert!(matches!(
        main_writes(&plan).collect::<Vec<_>>().as_slice(),
        [RecoveryAction::ArchiveLateResult { archive }]
            if archive.reason == LateResultReason::StaleEpoch
    ));
}

#[test]
fn resolved_historical_outcome_unknown_does_not_freeze_next_run() {
    let mut input = facts();
    input.runs[0].run_id = "run-1".into();
    input.runs[0].run_seq = 1;
    input.runs[0].terminal = Some(terminal(1, TerminalKind::Interrupted));
    input.runs.push(RunFact {
        run_id: "run-2".into(),
        run_seq: 2,
        terminal: None,
        ..input.runs[0].clone()
    });
    let mut old_key = key();
    old_key.run_id = "run-1".into();
    input.executions.push(ExecutionFact {
        key: old_key,
        approval_id: None,
        phase: ExecutionPhase::Dispatched {
            effect: EffectClass::UnsafeToRetry,
            tool: "bash".into(),
            resource_scope: "workspace".into(),
        },
        evidence: evidence(EvidenceSource::Execution, "old-dispatch"),
    });
    let plan = plan_work_recovery(&input);
    assert!(
        !plan
            .actions
            .iter()
            .any(|action| matches!(action, RecoveryAction::NeedsManualReconciliation { .. })),
        "historical resolved OutcomeUnknown must not freeze run-2: {:?}",
        plan.actions
    );
}
