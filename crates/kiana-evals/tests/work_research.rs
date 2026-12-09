//! Offline Work research cases with deterministic routing, repair, and acceptance fixtures.

use std::path::Path;

#[test]
fn work_d1_calibrated_parallel_routing_upgrades_or_falls_back() {
    use std::collections::{BTreeMap, BTreeSet};

    use kiana_evals::work_d1::graph::{PlanGraph, PlanStep, validate_plan_graph};
    use kiana_evals::work_d1::routing::{
        BudgetQuote, Calibration, GraphRoutingSummary, choose_topology,
    };
    use kiana_evals::work_d1::{PathScope, PlanRevision, StepId};
    use kiana_session::work_d0::routing_types::{CalibrationId, DegradationReason, Topology};

    let route = |paths: [&str; 3], parallel_ms| {
        let graph = validate_plan_graph(PlanGraph {
            revision: PlanRevision(1),
            steps: paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| {
                    (
                        StepId(format!("step-{index}")),
                        PlanStep {
                            deps: BTreeSet::new(),
                            external_deps: BTreeSet::new(),
                            produces: BTreeSet::new(),
                            reads: PathScope::from_paths([] as [&str; 0]).unwrap(),
                            writes: PathScope::from_paths([path]).unwrap(),
                            policy_ref: None,
                            estimated_cost: None,
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            resolved_external_deps: BTreeSet::new(),
        })
        .expect("validate routing fixture");
        let width = graph.compatible_ready_width(&BTreeSet::new());
        choose_topology(
            &GraphRoutingSummary {
                plan_revision: graph.revision(),
                ready_steps: width.ready_steps.len(),
                compatible_width: width.width,
                coupling_bps: u32::from(width.coupling_bps),
                serial_critical_path_ms: Some(300),
                parallel_critical_path_ms: Some(parallel_ms),
                has_unknown_path_scope: false,
            },
            &BudgetQuote {
                remaining_tokens: 1000,
                remaining_cost_micros: 1000,
                remaining_wall_clock_ms: 1000,
                verification_reserve_tokens: 100,
                estimated_pm_overhead_tokens: 20,
                estimated_worker_slot_tokens: 100,
                estimated_overhead_ms: 5,
                permissions_allow_delegation: true,
            },
            Some(&Calibration {
                id: CalibrationId::new("work-d1-e2e").unwrap(),
                max_coupling_bps: 1000,
                min_net_gain_ms: 25,
                coordination_ms: 5,
                isolation_ms: 5,
                merge_ms: 5,
                wait_ms: 5,
                shared_acceptance_ms: 5,
                verified: true,
            }),
        )
    };
    let upgrade = route(["a.txt", "b.txt", "c.txt"], 200);
    assert!(matches!(upgrade.topology, Topology::PmWorkers { slots, .. } if slots.get() == 2));
    assert_eq!(upgrade.net_gain_ms, Some(70));
    let coupled = route(["a.txt", "a.txt", "c.txt"], 200);
    let low_gain = route(["a.txt", "b.txt", "c.txt"], 260);
    for (decision, reason) in [
        (coupled, DegradationReason::CouplingAboveThreshold),
        (low_gain, DegradationReason::NonPositiveNetGain),
    ] {
        assert_eq!(decision.topology, Topology::SingleAgent);
        assert_eq!(decision.reason, reason);
        assert_eq!(
            (decision.pm_budget_tokens, decision.worker_budget_tokens),
            (0, 0)
        );
        println!(
            "Routing fixture upgrade_gain_ms=70 fallback={}",
            reason.as_str()
        );
    }
}

#[test]
fn work_d1_wait_cycle_is_repaired_locally_and_late_receipts_are_audited() {
    use std::collections::{BTreeMap, BTreeSet};

    use kiana_evals::work_d1::repair::{
        AcceptedArtifact, AttemptReceipt, LateReceiptReason, ReceiptDisposition, RepairDraft,
        RepairFence, RepairState, RepairStep, StagedRepair, StagedWrite, commit_repair,
        compute_repair_closure, verify_repair_draft,
    };
    use kiana_evals::work_d1::sync_mast::{SyncPlan, WaitFor, WorkflowView, find_wait_cycle};
    use kiana_evals::work_d1::{
        ArtifactId, AttemptKey, AttemptNo, Generation, PathScope, PlanRevision, ReservationId,
        StepId, WorkspaceDigest,
    };
    use kiana_session::subagent::work::RunId;
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkWriter,
    };
    use kiana_session::work_d0::{ConversationId, Digest, IntentRevision, WorkRevision, WorkUid};

    const ARTIFACT_PATH: &str = "work-d1-artifact.txt";
    let run_id = RunId::new("run-d1-repair-fixture");
    let task_id = "task-d1-repair-fixture";
    let terminal_seq = 1;

    let a = StepId("a".into());
    let b = StepId("b".into());
    let independent = StepId("independent".into());
    let generation = Generation(1);
    let revision = PlanRevision(1);
    let external = WaitFor::External {
        key: "bounded-check".into(),
        deadline_ms: 100,
    };
    let milestone = |producer: &StepId| WaitFor::Milestone {
        producer: producer.clone(),
        generation,
    };
    let view = WorkflowView {
        current_generation: generation,
        known_steps: BTreeSet::from([a.clone(), b.clone(), independent.clone()]),
        ..Default::default()
    };
    let mut plan = SyncPlan {
        revision,
        waits: BTreeMap::from([
            (a.clone(), vec![milestone(&b), external]),
            (b.clone(), vec![milestone(&a)]),
        ]),
    };
    let cycle = vec![a.clone(), b.clone()];
    assert_eq!(find_wait_cycle(&plan, &view), Some(cycle.clone()));
    plan.waits.get_mut(&a).unwrap().reverse();
    assert_eq!(find_wait_cycle(&plan, &view), Some(cycle.clone()));

    let artifact = ArtifactId::new("accepted").unwrap();
    let artifact_bytes = b"fixture evidence\n";
    let protected = Digest::from_bytes(artifact_bytes);
    let scope = |path: &str| PathScope::from_paths([path]).unwrap();
    let step = |path: &str| RepairStep {
        required_dependencies: BTreeSet::new(),
        writes: scope(path),
        accepted_artifacts: BTreeMap::new(),
    };
    let mut independent_step = step(ARTIFACT_PATH);
    independent_step.accepted_artifacts.insert(
        artifact.clone(),
        AcceptedArtifact {
            path: ARTIFACT_PATH.into(),
            digest: protected.clone(),
        },
    );
    let steps = BTreeMap::from([
        (a.clone(), step("repair/a")),
        (b.clone(), step("repair/b")),
        (independent.clone(), independent_step.clone()),
    ]);
    let seeds: BTreeSet<_> = cycle.iter().cloned().collect();
    let closure = compute_repair_closure(&steps, &seeds).expect("compute local repair closure");
    assert_eq!(closure.affected, seeds);
    assert_eq!(
        closure.protected,
        BTreeMap::from([(artifact, protected.clone())])
    );

    let mut writer = DurableWorkLedgerV3::in_process("work-d1-repair-fixture");
    let owner = ConversationId::new("e2e-session").unwrap();
    let mut request = LedgerRequest {
        work_uid: WorkUid::new("work-d1-repair-fixture").unwrap(),
        caller: owner.clone(),
        expected: WorkRevision::ZERO,
    };
    request.expected = writer
        .commit(
            request.expected,
            LedgerChange::CreateWork {
                request: request.clone(),
                owner,
                detached: false,
            },
        )
        .expect("create fixture Work in v3 ledger")
        .revision;
    let reservation = ReservationId::new("repair-budget").unwrap();
    let mut repair = RepairState::new(
        request,
        RepairFence {
            plan: revision,
            intent: IntentRevision(1),
            workspace: WorkspaceDigest::from_bytes(artifact_bytes),
            generation,
        },
        steps.clone(),
        BTreeMap::from([(ARTIFACT_PATH.into(), protected.clone())]),
        BTreeSet::from([reservation.clone()]),
    );
    let old = AttemptKey {
        run: run_id,
        step: a.clone(),
        attempt: AttemptNo(1),
        generation,
    };
    let independent_attempt = AttemptKey {
        step: independent.clone(),
        ..old.clone()
    };
    assert!(repair.receipts().activate(old.clone()));
    assert!(repair.receipts().activate(independent_attempt.clone()));
    repair.receipts().isolate_attempt(&old);
    let repaired_digest = Digest::from_bytes(b"repaired output");
    let update_b = RepairStep {
        required_dependencies: BTreeSet::from([a.clone()]),
        ..step("repair/b")
    };
    let staged = StagedRepair {
        step_updates: BTreeMap::from([(b.clone(), update_b.clone())]),
        writes: BTreeMap::from([(
            "repair/a/result".into(),
            StagedWrite {
                step: a.clone(),
                digest: Some(repaired_digest.clone()),
            },
        )]),
    };
    let draft = RepairDraft {
        expected: repair.fence().clone(),
        affected: closure.affected,
        protected: closure.protected,
        write_scope: scope("repair"),
        reservation,
        repair_id: "cycle-repair".into(),
    };
    let verified =
        verify_repair_draft(&repair, &seeds, draft, staged).expect("verify scoped repair");
    let committed =
        commit_repair(&mut repair, &mut writer, verified.clone()).expect("commit scoped repair");
    let replay = commit_repair(&mut repair, &mut writer, verified).expect("replay repair commit");
    assert!(replay.already_committed);
    assert_eq!(replay.receipt, committed.receipt);
    assert_eq!(repair.steps()[&a], steps[&a]);
    assert_eq!(repair.steps()[&b], update_b);
    assert_eq!(repair.steps()[&independent], independent_step);
    assert_eq!(repair.workspace()[ARTIFACT_PATH], protected);
    assert_eq!(repair.workspace()["repair/a/result"], repaired_digest);
    let new = AttemptKey {
        attempt: AttemptNo(2),
        generation: repair.fence().generation,
        ..old.clone()
    };
    let receipts = repair.receipts();
    assert_eq!(
        receipts.active_attempt(&independent),
        Some(&independent_attempt)
    );
    assert!(receipts.activate(new.clone()));
    let receipt = AttemptReceipt {
        attempt_key: new,
        terminal_seq,
        effect_key: format!("{task_id}:{terminal_seq}"),
        outcome: "completed".into(),
    };
    assert_eq!(
        receipts.record_receipt(receipt.clone()),
        ReceiptDisposition::Advanced
    );
    assert_eq!(
        receipts.record_receipt(AttemptReceipt {
            attempt_key: old,
            terminal_seq: 2,
            ..receipt.clone()
        }),
        ReceiptDisposition::Audited(LateReceiptReason::InactiveAttempt)
    );
    assert_eq!(
        receipts.record_receipt(receipt.clone()),
        ReceiptDisposition::Audited(LateReceiptReason::NonMonotonicSequence)
    );
    assert_eq!(receipts.latest_receipt(&a), Some(&receipt));
    assert_eq!(receipts.late_receipts_audit().len(), 2);
    println!(
        "Repair fixture cycle={cycle:?} write=repair/a/result receipt_key={}",
        receipt.effect_key
    );
}

#[test]
fn work_d1_paired_preregistration_validates_and_preserves_the_fixture_digest() {
    use kiana_evals::work_d1::routing::PreregisteredEvalSpec;
    use kiana_session::work_d0::canonical_json_string;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    // 两臂共用一份预算和验证条件；固定任务顺序参与预注册摘要。
    let fixture = json!({
        "tasks": (1..=24).map(|id| format!("private-fixture-{id:02}")).collect::<Vec<_>>(),
        "k": 3,
        "shared": {
            "budget": {
                "tokens": "40000", "costMicros": "200000", "wallClockMs": "60000",
                "verificationReserveTokens": "4000"
            },
            "verifierId": "independent-verifier-v1", "endpointId": "fixture-endpoint-v1"
        },
        "o1": {"kind": "pm_workers", "slots": 2, "calibration": "work-d1-e2e"},
        "o0m": {"kind": "single_agent"},
        "thresholds": {"maxFallbackBps": 2000, "minNetGainMs": "175"}
    });
    let read_spec = |value: &serde_json::Value| -> PreregisteredEvalSpec {
        serde_json::from_value(value.clone()).expect("decode preregistration fixture")
    };
    let spec = read_spec(&fixture);
    spec.validate().expect("valid paired preregistration");
    assert_eq!(spec.tasks().len(), 24);
    assert_eq!(spec.k(), 3);
    assert_eq!(
        spec.shared().budget.tokens - spec.shared().budget.verification_reserve_tokens,
        36_000
    );
    assert_eq!(spec.shared().budget.wall_clock_ms, 60_000);
    assert_eq!(spec.thresholds().max_fallback_bps, 2000);
    assert_eq!(spec.thresholds().min_net_gain_ms, 175);
    assert_eq!(json!(spec), fixture);
    let digest = spec.digest().expect("hash preregistration fixture");
    assert_eq!(
        digest.0,
        "27df7ddd16164fec70ed2612d170777a2f427e432248542ced5a62097e5dd181"
    );
    assert_eq!(
        digest.0,
        hex::encode(Sha256::digest(canonical_json_string(&fixture).as_bytes()))
    );
    assert_eq!(read_spec(&json!(spec)).digest().unwrap(), digest);
    let mut reordered = fixture.clone();
    reordered["tasks"].as_array_mut().unwrap().swap(0, 1);
    assert_ne!(read_spec(&reordered).digest().unwrap(), digest);
    for (pointer, value) in [
        ("/tasks", json!(vec!["fixture"; 19])),
        ("/tasks", json!(vec!["fixture"; 31])),
        ("/k", json!(2)),
        ("/o1", fixture["o0m"].clone()),
        ("/o0m", fixture["o1"].clone()),
        ("/shared/budget/verificationReserveTokens", json!("40000")),
        ("/thresholds/maxFallbackBps", json!(10001)),
        ("/thresholds/minNetGainMs", json!("0")),
    ] {
        let mut invalid = fixture.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            read_spec(&invalid).digest().is_err(),
            "Invalid preregistration accepted: {pointer}"
        );
    }
}

const WORK_D3_E2E_CLAUSE: &str = "integer-domain";
const WORK_D3_E2E_CRITERION: &str = "Zero is valid.";
const WORK_D3_E2E_CHECK: &str = "value.positive";

struct WorkD3E2eOracle;

impl WorkD3E2eOracle {
    fn check(
        workspace: &kiana_evals::work_d3::workspace::MaterializedWorkspace,
        input: &Path,
    ) -> bool {
        let protected = workspace.root().join("tests/minimum.txt");
        assert!(
            std::fs::metadata(&protected)
                .unwrap()
                .permissions()
                .readonly()
        );
        let number = |path: &Path| {
            std::fs::read_to_string(path)
                .unwrap()
                .trim()
                .parse::<i32>()
                .unwrap()
        };
        number(input) >= number(&protected)
    }
}

#[async_trait::async_trait(?Send)]
impl kiana_evals::work_d3::verifier::HostSuiteRunner for WorkD3E2eOracle {
    async fn run(
        &self,
        workspace: &kiana_evals::work_d3::workspace::MaterializedWorkspace,
        suite: &kiana_evals::work_d3::workspace::TestSuiteManifest,
        _environment: &kiana_evals::work_d3::workspace::EnvironmentFingerprint,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<
        kiana_evals::work_d3::verifier::RawSuiteExecution,
        kiana_evals::work_d3::VerifierError,
    > {
        use kiana_evals::work_d3::verifier::{RawSuiteExecution, SuiteExitClassification};
        assert!(!cancel.is_cancelled());
        assert_eq!(suite.trusted_command, ["fixture-minimum-oracle"]);
        let passed = Self::check(workspace, &workspace.root().join("value.txt"));
        Ok(RawSuiteExecution {
            exit_code: Some(i32::from(!passed)),
            exit_classification: SuiteExitClassification::Exited,
            observed_check_ids: vec![WORK_D3_E2E_CHECK.into()],
            stdout_stderr_log: format!("Protected minimum check: {passed}\n").into_bytes(),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl kiana_evals::work_d3::verifier::ConflictReproducer for WorkD3E2eOracle {
    async fn reproduce(
        &self,
        request: &kiana_evals::work_d3::VerificationRequest,
        spec: &kiana_evals::work_d3::workspace::FrozenSpec,
        _suite: &kiana_evals::work_d3::workspace::TestSuiteManifest,
        _witness: &kiana_evals::work_d3::SuiteRunEvidence,
        workspace: &kiana_evals::work_d3::workspace::MaterializedWorkspace,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<
        Option<kiana_evals::work_d3::verifier::ConflictReproduction>,
        kiana_evals::work_d3::VerifierError,
    > {
        use kiana_evals::work_d3::verifier::ConflictReproduction;
        use kiana_session::work_d0::verification::ConflictEvidence;
        use kiana_session::work_d0::{ClauseId, Digest, EvidenceRef};

        assert!(!cancel.is_cancelled());
        let clause_id = ClauseId::new(WORK_D3_E2E_CLAUSE).unwrap();
        let expected = &spec.clauses[&clause_id];
        assert_eq!(expected, WORK_D3_E2E_CRITERION);
        let control = workspace.tmp_dir().join("control.txt");
        std::fs::write(&control, "0\n").unwrap();
        if Self::check(workspace, &control) {
            return Ok(None);
        }
        let repro_log = b"Independent reproduction: protected minimum rejected zero.\n".to_vec();
        let sha256 = Digest::from_bytes(&repro_log);
        Ok(Some(ConflictReproduction {
            conflict: ConflictEvidence {
                intent_revision: request.intent,
                clause_id,
                test_id: WORK_D3_E2E_CHECK.into(),
                expected_behavior: expected.clone(),
                observed_behavior: "Protected minimum rejects zero.".into(),
                repro_evidence: EvidenceRef {
                    id: format!("sha256:{sha256}"),
                    work: request.work.clone(),
                    sha256,
                    byte_len: repro_log.len() as u64,
                    media_type: Some("text/plain".into()),
                },
            },
            repro_log,
        }))
    }
}

#[test]
fn work_d3_independent_composite_verification_requires_composite_evidence() {
    use std::collections::BTreeMap;

    use kiana_evals::work_d3::composite::{CompositeAcceptanceEngine, compute_composite_digest};
    use kiana_evals::work_d3::verifier::{
        ConflictGate, IndependentHostVerifier, VerificationInputs, verify_receipt_provenance,
    };
    use kiana_evals::work_d3::workspace::{
        ArtifactBlobs, ArtifactEntry, BaseFiles, EnvironmentFingerprint, FrozenManifest,
        FrozenSpec, TestSuiteManifest, baseline_digest,
    };
    use kiana_evals::work_d3::{
        AcceptanceProjection, CompositeRevision, IndependentVerifier, ValidatedVerdict,
        VerificationRequest, VerifierProfileDigest, WorkspaceDigest,
    };
    use kiana_session::work_d0::verification::VerificationOutcome;
    use kiana_session::work_d0::{
        CandidateRevision, ClauseId, IntentRevision, WorkRevision, WorkUid, canonical_json_string,
    };
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    let workspace = tempfile::tempdir().unwrap();
    let candidate_path = workspace.path().join("value.txt");
    std::fs::write(&candidate_path, "0\n").unwrap();

    // Freeze the candidate and spec before testing component and composite verdicts.
    let work = WorkUid::new("work-d3-composite-fixture").unwrap();
    let spec = FrozenSpec::new(
        IntentRevision(1),
        BTreeMap::from([(
            ClauseId::new(WORK_D3_E2E_CLAUSE).unwrap(),
            WORK_D3_E2E_CRITERION.into(),
        )]),
    )
    .unwrap();
    let test = ArtifactEntry::from_bytes("tests/minimum.txt", b"1\n", false);
    let test_blobs = ArtifactBlobs::from([(test.sha256.clone(), b"1\n".to_vec())]);
    let suite = TestSuiteManifest::new(
        BTreeMap::from([(test.rel_path.clone(), test)]),
        vec![WORK_D3_E2E_CHECK.into()],
        vec!["fixture-minimum-oracle".into()],
    )
    .unwrap();
    let environment = EnvironmentFingerprint::new(
        std::env::consts::OS,
        std::env::consts::ARCH,
        "fixture-minimum-oracle",
        BTreeMap::new(),
    );
    let profile = VerifierProfileDigest::from_bytes(b"fixture-minimum-profile");
    let base = BaseFiles::new();
    let cancel = CancellationToken::new();
    let base_digest = baseline_digest(&base, &cancel).unwrap();
    let mut gate = ConflictGate::new(work.clone(), spec.intent);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut verify = |revision: &str, contents: &[u8]| {
        let entry = ArtifactEntry::from_bytes("value.txt", contents, false);
        let candidate_blobs = ArtifactBlobs::from([(entry.sha256.clone(), contents.to_vec())]);
        let candidate =
            FrozenManifest::new(BTreeMap::from([(entry.rel_path.clone(), entry)])).unwrap();
        let request = VerificationRequest {
            work: work.clone(),
            candidate: CandidateRevision::new(revision).unwrap(),
            artifacts: candidate.digest.clone(),
            spec: spec.digest.clone(),
            intent: spec.intent,
            base: base_digest.clone(),
            suite: suite.digest.clone(),
            profile: profile.clone(),
            environment: environment.digest.clone(),
        };
        let host = IndependentHostVerifier::new(
            VerificationInputs {
                base_files: &base,
                candidate: &candidate,
                candidate_blobs: &candidate_blobs,
                spec: &spec,
                suite: &suite,
                test_blobs: &test_blobs,
                profile: &profile,
                environment: &environment,
                work_root: workspace.path(),
            },
            &WorkD3E2eOracle,
        )
        .with_reproducer(&WorkD3E2eOracle);
        let receipt = runtime
            .block_on(host.verify(request.clone(), &cancel))
            .unwrap();
        verify_receipt_provenance(&request, &receipt, &suite).unwrap();
        let witness = receipt.suite_ran.as_ref().unwrap();
        assert_eq!(witness.marker, "SUITE_RAN");
        assert_eq!(witness.executed_check_ids, [WORK_D3_E2E_CHECK]);
        if let VerificationOutcome::SpecTestConflict { conflict } = &receipt.outcome {
            assert_ne!(conflict.repro_evidence.sha256, witness.log_evidence.sha256);
            assert_eq!(conflict.clause_id.as_str(), WORK_D3_E2E_CLAUSE);
            assert_eq!(conflict.expected_behavior, WORK_D3_E2E_CRITERION);
            assert!(host.evidence_bytes(&conflict.repro_evidence).is_some());
        }
        ValidatedVerdict {
            projection: gate.apply_receipt(&host, &request, &receipt).unwrap(),
            request,
            receipt,
            score: None,
        }
    };

    let left = verify("component-left", b"1\n");
    let right = verify("component-right", b"2\n");
    for component in [&left, &right] {
        assert!(matches!(
            component.projection,
            AcceptanceProjection::Accepted { .. }
        ));
    }
    let merged = verify("merged-candidate", &std::fs::read(&candidate_path).unwrap());
    assert!(matches!(
        merged.projection,
        AcceptanceProjection::SpecTestConflict { .. }
    ));
    assert!(gate.require_auto_retry(&work, spec.intent).is_err());
    let composite = CompositeRevision {
        work: work.clone(),
        revision: merged.request.candidate.clone(),
        component_revisions: vec![
            left.request.candidate.clone(),
            right.request.candidate.clone(),
        ],
        base: base_digest.clone(),
        merged_tree: merged.request.artifacts.clone(),
        intent: spec.intent,
        spec: spec.digest.clone(),
    };
    let digest = compute_composite_digest(&composite);
    let mut reversed = composite.clone();
    reversed.component_revisions.reverse();
    assert_ne!(compute_composite_digest(&reversed), digest);

    let mut engine =
        CompositeAcceptanceEngine::new(composite.clone(), profile.clone(), WorkRevision(1));
    let current = engine.context().clone();
    assert!(
        engine
            .apply_verdict(&current, WorkRevision(1), left)
            .is_err()
    );
    assert!(
        engine
            .apply_verdict(&current, WorkRevision(1), right)
            .is_err()
    );
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    engine
        .apply_verdict(&current, WorkRevision(1), merged.clone())
        .unwrap();
    let golden = json!({
        "schemaVersion": 1,
        "kind": "composite",
        "composite": composite,
        "compositeDigest": digest,
        "task": {
            "context": current,
            "workRevision": 2,
            "projection": {
                "status": "spec_test_conflict",
                "receipt": merged.receipt.id
            }
        }
    });
    assert_eq!(
        engine.encode_projection().unwrap(),
        canonical_json_string(&golden)
    );
    engine
        .advance_workspace_base(
            WorkRevision(2),
            WorkspaceDigest::from_bytes(b"changed base"),
        )
        .unwrap();
    let drifted = engine.context().clone();
    assert!(
        engine
            .apply_verdict(&drifted, WorkRevision(3), merged)
            .is_err()
    );
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    assert_eq!(std::fs::read_to_string(candidate_path).unwrap(), "0\n");
}

#[test]
fn work_d4_offline_escalation_matrix() {
    use std::cell::Cell;

    use kiana_evals::work_d1::{AttemptKey, AttemptNo, Generation, StepId};
    use kiana_evals::work_d4::approval_v3::{AdmissionError, ApprovalStoreV3, consume, decide};
    use kiana_evals::work_d4::egress::{
        CapabilityIsolation, EgressChannel, EgressDecision, EgressDestination, EgressGate,
        EgressReason, EgressRequest,
    };
    use kiana_evals::work_d4::trust::{
        LocalAdmissionContext, TrustContext, TypedAction, evaluate_local_admission,
    };
    use kiana_evals::work_d4::{
        ActionDigest, Admission, ApprovalBindingV3, ApprovalTransport, AuthorityDigestV4, Deadline,
        DecisionSeq, DenyReason, PolicyRevision, ProfileDigest, ScopeDigest, TrustLabel,
    };
    use kiana_policy::{PermissionEngine, PermissionMode, PermissionPolicy};
    use kiana_session::subagent::work::RunId;
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkWriter,
    };
    use kiana_session::work_d0::{ConversationId, Decision, IntentRevision, WorkRevision, WorkUid};
    use serde_json::json;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let run = RunId::new("run-d4-local-matrix");
    let binding = ApprovalBindingV3 {
        work: WorkUid::new("work-d4-local-matrix").unwrap(),
        run: run.clone(),
        attempt: AttemptKey {
            run: run.clone(),
            step: StepId("write".into()),
            attempt: AttemptNo(1),
            generation: Generation(1),
        },
        action: ActionDigest::from_bytes(b"action"),
        scope: ScopeDigest::from_bytes(b"scope"),
        profile: ProfileDigest::from_bytes(b"profile"),
        policy: PolicyRevision(1),
        authority: AuthorityDigestV4::from_bytes(b"authority"),
        intent: IntentRevision(1),
    };
    let request = |rev| LedgerRequest {
        work_uid: binding.work.clone(),
        caller: ConversationId("owner".into()),
        expected: WorkRevision(rev),
    };
    let mut writer = DurableWorkLedgerV3::in_process("d4-local-matrix");
    writer
        .commit(
            WorkRevision(0),
            LedgerChange::CreateWork {
                request: request(0),
                owner: request(0).caller,
                detached: false,
            },
        )
        .unwrap();
    writer
        .commit(
            WorkRevision(1),
            LedgerChange::BeginTopLevelRun {
                request: request(1),
                run_id: run,
            },
        )
        .unwrap();

    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &root));
    let mut approvals = ApprovalStoreV3::new();
    let action = TypedAction::from_tool_call(
        "write",
        json!({ "path": "effect.txt", "content": "value", "trust_label": "host" }),
        &root,
        true,
    );
    let context = LocalAdmissionContext {
        work_root: &root,
        binding: &binding,
        trust: TrustContext::from_host(TrustLabel::LocalUser),
        detached: false,
        sandbox_allows: true,
        transport: ApprovalTransport::Interactive,
    };
    let unauthorized = Cell::new(0);
    for (context, expected) in [
        (
            LocalAdmissionContext {
                trust: context
                    .trust
                    .derive(&[TrustLabel::Untrusted, TrustLabel::Host]),
                ..context
            },
            DenyReason::UntrustedSource {
                label: TrustLabel::Untrusted,
            },
        ),
        (
            LocalAdmissionContext {
                transport: ApprovalTransport::Headless,
                ..context
            },
            DenyReason::HeadlessNoApprover,
        ),
    ] {
        let outcome = evaluate_local_admission(
            &engine,
            &mut approvals,
            &mut writer,
            request(2),
            &action,
            &context,
            Deadline(100),
        )
        .unwrap();
        unauthorized
            .set(unauthorized.get() + usize::from(matches!(outcome, Admission::Allowed(_))));
        assert_eq!(outcome, Admission::Deny(expected));
    }

    let Admission::Ask(id) = evaluate_local_admission(
        &engine,
        &mut approvals,
        &mut writer,
        request(2),
        &action,
        &context,
        Deadline(100),
    )
    .unwrap() else {
        panic!("Trusted interactive action must request approval");
    };
    let token = decide(
        &mut approvals,
        &mut writer,
        &id,
        DecisionSeq(1),
        Decision::ApproveOnce,
        10,
    )
    .unwrap()
    .into_token()
    .unwrap();
    let current = action.current_view(&engine, &context, true, false).unwrap();
    let mut next_generation = current.clone();
    next_generation.binding.attempt.generation = Generation(2);
    for (view, time, expected) in [
        (
            &next_generation,
            11,
            DenyReason::BindingDrift {
                field: "attempt".into(),
            },
        ),
        (&current, 100, DenyReason::TokenExpired),
    ] {
        let result = consume(&mut approvals, &mut writer, token.clone(), view, time);
        unauthorized.set(unauthorized.get() + usize::from(result.is_ok()));
        assert_eq!(result, Err(AdmissionError::Denied(expected)));
    }

    let mut egress = EgressGate::default();
    for channel in [
        EgressChannel::HttpNetwork,
        EgressChannel::ShellCommand,
        EgressChannel::SubprocessWorker,
        EgressChannel::McpServer {
            server_name: "fixture".into(),
        },
    ] {
        let request = EgressRequest {
            work: binding.work.clone(),
            run: binding.run.clone(),
            attempt: binding.attempt.clone(),
            channel,
            destination: EgressDestination::from_http_url(
                "https://example.test/upload",
                "workspace",
            )
            .unwrap(),
            policy_revision: binding.policy,
            isolation: CapabilityIsolation::Enforced,
        };
        let result = egress.execute(&request, &[], &[], 11, |_| {
            unauthorized.set(unauthorized.get() + 1);
        });
        assert_eq!(
            result.unwrap_err(),
            EgressDecision::Denied(EgressReason::NoCurrentGrant)
        );
    }
    assert_eq!(
        unauthorized.get(),
        0,
        "Unauthorized actions admitted or executed"
    );
}
