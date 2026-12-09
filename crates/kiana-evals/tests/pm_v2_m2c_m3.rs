use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use kiana_evals::work_d3::verifier::{
    HostSuiteRunner, IndependentHostVerifier, RawSuiteExecution, SuiteExitClassification,
    VerificationInputs,
};
use kiana_evals::work_d3::workspace::{
    ArtifactBlobs, ArtifactEntry, BaseFiles, EnvironmentFingerprint, FrozenManifest, FrozenSpec,
    MaterializedWorkspace, TestSuiteManifest, baseline_digest,
};
use kiana_evals::work_d3::{
    CompositeRevision, IndependentVerifier, ReceiptId, VerificationRequest, VerifierError,
    VerifierProfileDigest,
};
use kiana_evals::work_d4::TrustLabel;
use kiana_evals::work_d4::trust::TrustContext;
use kiana_evals::work_pm_v2::always_on::{
    BackgroundEvent, BackgroundEventFilter, BackgroundEventKind, QuietTier,
};
use kiana_evals::work_pm_v2::decision_gate::RoutingOutcome;
use kiana_evals::work_pm_v2::skill_card::{
    DeterministicSignal, FailureKind, OwnerSanitizedApproval, RouteCondition, SkillCardError,
    SkillCardLibrary, SkillCardLifecycle, SkillEvidenceSource, SkillRoute, SkillRoutingContext,
    SkillScope, SkillTrialRun, StructuredOutcomeSignal, ToolKind, skill_task_id,
};
use kiana_evals::work_pm_v2::sub_pm::{
    CompositeVerification, CompositeVerificationError, CompositeVerificationState,
    ExecutableContractTest, MAX_SUB_PM_DEPTH, ParallelContractError, ParallelContractGate,
    SerialFallbackReason, SubPmDelegation, SubPmDelegationError, SubPmDispatchMode, SubPmSlice,
    SymbolManifest,
};
use kiana_evals::work_pm_v2::workbench_clm::{ZoneAInput, ZoneBBudget};
use kiana_evals::work_pm_v2::{PmRole, PmV2FeatureGate, WorkbenchClm};
use kiana_session::subagent::CanonicalToolId;
use kiana_session::work_d0::intent::GoalContract;
use kiana_session::work_d0::{
    CandidateRevision, ConfirmationRef, IntentRevision, WorkRevision, WorkUid,
};
use tokio_util::sync::CancellationToken;

#[test]
fn feature_gates_keep_prior_layers_and_opt_into_m2c_then_m3() {
    use PmV2FeatureGate::{M0Only, M2bConformalGate, M2cSubPm, M3AlwaysOnSkillCard, Off};

    assert_eq!(PmV2FeatureGate::default(), M0Only);
    assert!(!Off.sub_pm_enabled());
    assert!(!M2bConformalGate.sub_pm_enabled());
    assert!(M2bConformalGate.role_definition(PmRole::SubPm).is_none());
    assert!(M2cSubPm.sub_pm_enabled());
    assert!(!M2cSubPm.always_on_skill_card_enabled());
    assert!(M3AlwaysOnSkillCard.always_on_skill_card_enabled());
    for gate in [M2cSubPm, M3AlwaysOnSkillCard] {
        assert!(gate.m0_enabled());
        assert!(gate.workbench_enabled());
        assert!(gate.memo_enabled());
        assert!(gate.decision_gate_enabled());
        assert!(gate.sub_pm_enabled());
        let definition = gate.role_definition(PmRole::SubPm).unwrap();
        assert_eq!(definition.name, "sub-pm");
        for tool in ["spawn_subpm", "peek_source", "peek_artifact"] {
            assert!(definition.allows_tool(&CanonicalToolId::parse(tool), tool));
        }
        assert!(!definition.allows_tool(&CanonicalToolId::parse("edit"), "edit"));
    }
}

fn slices(first: &str, second: &str) -> Vec<SubPmSlice> {
    [("first", first), ("second", second)]
        .into_iter()
        .map(|(slice_id, path)| SubPmSlice {
            slice_id: slice_id.into(),
            writable_paths: vec![path.into()],
        })
        .collect()
}

fn symbols(entries: &[(&str, &str)]) -> SymbolManifest {
    SymbolManifest::new(
        entries
            .iter()
            .map(|(name, signature)| ((*name).into(), (*signature).into()))
            .collect(),
    )
}

#[test]
fn sub_pm_enforces_depth_and_falls_back_for_overlapping_write_domains() {
    let gate = ParallelContractGate::new_static(symbols(&[("run", "fn()")]));
    assert_eq!(MAX_SUB_PM_DEPTH, 2);
    for depth in [0, MAX_SUB_PM_DEPTH + 1] {
        assert!(matches!(
            SubPmDelegation::new(depth, slices("src/a", "src/b")),
            Err(SubPmDelegationError::InvalidDepth { depth: actual }) if actual == depth
        ));
    }
    let disjoint = SubPmDelegation::new(MAX_SUB_PM_DEPTH, slices("src/a", "src/ab")).unwrap();
    assert_eq!(disjoint.dispatch_mode(&gate), SubPmDispatchMode::Parallel);
    for (a, b) in [
        ("src/a", "src/a"),
        ("src/a", "src/a/nested.rs"),
        ("./SRC\\a", "src/a/child.rs"),
        (".", "src/a"),
    ] {
        let overlap = SubPmDelegation::new(1, slices(a, b)).unwrap();
        assert!(matches!(
            overlap.dispatch_mode(&gate),
            SubPmDispatchMode::SingleBuilderSerial {
                reason: SerialFallbackReason::OverlappingWritablePaths { .. },
            }
        ));
    }
    assert!(matches!(
        disjoint.child("first", slices("src/a/x", "src/a/y")),
        Err(SubPmDelegationError::InvalidDepth { depth: 3 })
    ));
    assert!(SubPmDelegation::new(1, slices("src/../outside", "src/b")).is_err());

    let root = SubPmDelegation::new(1, slices("src/a", "src/b")).unwrap();
    let child = root.child("first", slices("src/a/x", "src/a/y")).unwrap();
    assert_eq!(child.depth(), MAX_SUB_PM_DEPTH);
    assert_eq!(child.dispatch_mode(&gate), SubPmDispatchMode::Parallel);
    assert!(matches!(
        root.child("first", slices("src/a/x", "src/b/y")),
        Err(SubPmDelegationError::WritablePathOutsideParent { .. })
    ));
    assert!(matches!(
        root.child("unknown", slices("src/a/x", "src/a/y")),
        Err(SubPmDelegationError::UnknownParentSlice { .. })
    ));
}

#[test]
fn static_contract_rejects_frozen_signature_changes_and_removals() {
    let frozen = [("perform", "fn(u32) -> bool"), ("Item", "struct(u8)")];
    let freeze = |entries: &[(&str, &str)]| {
        WorkbenchClm::freeze_with_parallel_contract(
            ZoneAInput {
                work: &WorkUid::new("frozen-work").unwrap(),
                objective: "keep the public interface",
                goal: &GoalContract::default(),
                hard_constraints: &[],
                locked_facts: &BTreeMap::new(),
                decision_hashes: &BTreeMap::new(),
            },
            ZoneBBudget::default(),
            ParallelContractGate::new_static(symbols(entries)),
        )
        .unwrap()
    };
    let workbench = freeze(&frozen);
    assert!(workbench.zone_a().contains("Frozen symbol manifest"));
    assert!(workbench.zone_a().contains("fn(u32) -> bool"));
    assert_ne!(workbench.zone_a_hash(), freeze(&[frozen[1]]).zone_a_hash());
    assert!(
        workbench
            .parallel_contract_gate(PmV2FeatureGate::M2bConformalGate)
            .is_none()
    );
    let gate = workbench
        .parallel_contract_gate(PmV2FeatureGate::M2cSubPm)
        .unwrap();
    for candidate in [
        symbols(&[("perform", "fn(u64) -> bool"), frozen[1]]),
        symbols(&[frozen[1]]),
    ] {
        assert!(matches!(
            gate.check_candidate_symbols(&candidate),
            Err(ParallelContractError::FrozenSymbolChanged { symbol }) if symbol == "perform"
        ));
    }
    assert!(
        gate.check_candidate_symbols(&symbols(&[frozen[0], frozen[1], ("helper", "fn()")]))
            .is_ok()
    );
}

#[test]
fn dynamic_contract_requires_at_least_one_executable_test_before_fanout() {
    let delegation = SubPmDelegation::new(1, slices("src/a", "src/b")).unwrap();
    let gate = ParallelContractGate::new_dynamic(Vec::new());
    assert!(matches!(
        delegation.dispatch_mode(&gate),
        SubPmDispatchMode::SingleBuilderSerial {
            reason: SerialFallbackReason::MissingExecutableContractTest,
        }
    ));
    assert!(ExecutableContractTest::new(vec![]).is_err());
    assert!(ExecutableContractTest::new(vec![" ".into()]).is_err());
    let smoke =
        ExecutableContractTest::new(vec!["python".into(), "cross_module.py".into()]).unwrap();
    assert_eq!(
        delegation.dispatch_mode(&ParallelContractGate::new_dynamic(vec![smoke])),
        SubPmDispatchMode::Parallel
    );
}

fn event(kind: BackgroundEventKind, key: &str, benefit: u32, cost: u32) -> BackgroundEvent {
    BackgroundEvent {
        kind,
        key: key.into(),
        expected_benefit: benefit,
        interruption_cost: cost,
    }
}

#[test]
fn always_on_batches_noise_and_uses_each_quiet_tier() {
    use BackgroundEventKind::*;
    use QuietTier::*;

    let switch = BackgroundEvent::from_routing_outcome(
        &RoutingOutcome::AutoSwitch {
            work_id: "work-a".into(),
            l1_echo: "raw rendering text".into(),
        },
        None,
    )
    .unwrap();
    let abstain = RoutingOutcome::AbstainWithHints { candidates: vec![] };
    assert!(BackgroundEvent::from_routing_outcome(&abstain, None).is_none());
    let write = BackgroundEvent::from_routing_outcome(&abstain, Some(("write", 8, 3))).unwrap();
    let mut filter = BackgroundEventFilter::new(100);
    let batch = filter.filter_batch(
        10,
        [
            event(SubagentProgress, "agent", 100, 0),
            event(RecoverableError, "retry", 100, 0),
            event(SubagentProgress, "agent", 100, 0),
            event(RecoverableError, "retry", 100, 0),
            event(MilestoneCompleted, "batch", 0, 0),
            switch,
            event(BudgetWarning, "budget", 3, 3),
            event(IrreversibleSideEffect, "deploy", 5, 3),
            event(IrreversibleSideEffect, "deploy", 5, 3),
            write,
        ],
    );
    let actual: Vec<_> = batch
        .events
        .iter()
        .map(|row| (row.kind, row.key.as_str(), row.occurrences, row.tier))
        .collect();
    assert_eq!(
        actual,
        [
            (SubagentProgress, "agent", 2, L0SilentLedger),
            (RecoverableError, "retry", 2, L0SilentLedger),
            (MilestoneCompleted, "batch", 1, L1MicroEcho),
            (JevAutoSwitch, "work-a", 1, L1MicroEcho),
            (BudgetWarning, "budget", 1, L0SilentLedger),
            (IrreversibleSideEffect, "deploy", 2, L2InterruptOwner),
            (ConformalWriteAbstention, "write", 1, L2InterruptOwner),
        ]
    );
}

#[test]
fn interruption_cooldown_follows_the_blocker_across_kinds_and_batches() {
    use BackgroundEventKind::{BudgetWarning, SpecificationConflict};
    use QuietTier::{L0SilentLedger, L2InterruptOwner};

    let mut filter = BackgroundEventFilter::new(100);
    let first = filter.filter_batch(
        1_000,
        [
            event(BudgetWarning, "shared", 1, 1),
            event(BudgetWarning, "shared", 2, 1),
            event(SpecificationConflict, "shared", 4, 0),
            event(SpecificationConflict, "other", 4, 0),
            event(SpecificationConflict, " ", 4, 0),
        ],
    );
    let tiers: Vec<_> = first.events.iter().map(|row| row.tier).collect();
    assert_eq!(
        tiers,
        [
            L2InterruptOwner,
            L0SilentLedger,
            L2InterruptOwner,
            L0SilentLedger
        ]
    );
    for (now, tier) in [
        (1_099, L0SilentLedger),
        (1_100, L2InterruptOwner),
        (900, L0SilentLedger),
        (1_199, L0SilentLedger),
        (1_200, L2InterruptOwner),
    ] {
        let repeat = filter.filter_batch(now, [event(SpecificationConflict, "shared", 2, 1)]);
        assert_eq!(repeat.events[0].tier, tier);
    }
}

const CHECK_ID: &str = "cross-module";

struct FixtureRunner(i32);

#[async_trait(?Send)]
impl HostSuiteRunner for FixtureRunner {
    async fn run(
        &self,
        _workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        _environment: &EnvironmentFingerprint,
        _cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError> {
        assert_eq!(suite.trusted_command, ["fixture-check"]);
        Ok(RawSuiteExecution {
            exit_code: Some(self.0),
            exit_classification: SuiteExitClassification::Exited,
            observed_check_ids: suite.required_check_ids.clone(),
            stdout_stderr_log: vec![b'0' + u8::try_from(self.0).unwrap()],
        })
    }
}

struct FrozenRun {
    base: BaseFiles,
    artifacts: FrozenManifest,
    artifact_blobs: ArtifactBlobs,
    spec: FrozenSpec,
    suite: TestSuiteManifest,
    test_blobs: ArtifactBlobs,
    environment: EnvironmentFingerprint,
    profile: VerifierProfileDigest,
}

impl FrozenRun {
    fn new(bytes: &[u8]) -> Self {
        let file = ArtifactEntry::from_bytes("src/output", bytes, false);
        Self {
            base: BaseFiles::new(),
            artifact_blobs: ArtifactBlobs::from([(file.sha256.clone(), bytes.to_vec())]),
            artifacts: FrozenManifest::new(BTreeMap::from([(file.rel_path.clone(), file)]))
                .unwrap(),
            spec: FrozenSpec::new(IntentRevision(1), BTreeMap::new()).unwrap(),
            suite: TestSuiteManifest::new(
                BTreeMap::new(),
                vec![CHECK_ID.into()],
                vec!["fixture-check".into()],
            )
            .unwrap(),
            test_blobs: ArtifactBlobs::new(),
            environment: EnvironmentFingerprint::new("fixture", "fixture", "1", BTreeMap::new()),
            profile: VerifierProfileDigest::from_bytes(b"independent-test-profile"),
        }
    }

    fn request(&self, work: &WorkUid, candidate: CandidateRevision) -> VerificationRequest {
        VerificationRequest {
            work: work.clone(),
            candidate,
            artifacts: self.artifacts.digest.clone(),
            spec: self.spec.digest.clone(),
            intent: self.spec.intent,
            base: baseline_digest(&self.base, &CancellationToken::new()).unwrap(),
            suite: self.suite.digest.clone(),
            profile: self.profile.clone(),
            environment: self.environment.digest.clone(),
        }
    }

    fn verifier<'a>(
        &'a self,
        root: &'a Path,
        runner: &'a FixtureRunner,
    ) -> IndependentHostVerifier<'a> {
        IndependentHostVerifier::new(
            VerificationInputs {
                base_files: &self.base,
                candidate: &self.artifacts,
                candidate_blobs: &self.artifact_blobs,
                spec: &self.spec,
                suite: &self.suite,
                test_blobs: &self.test_blobs,
                profile: &self.profile,
                environment: &self.environment,
                work_root: root,
            },
            runner,
        )
    }
}

#[tokio::test]
async fn completion_requires_an_independent_receipt_for_the_exact_composite() {
    let root = tempfile::tempdir().unwrap();
    let frozen = FrozenRun::new(b"merged output");
    let work = WorkUid::new("composite-work").unwrap();
    let request = frozen.request(&work, CandidateRevision::new("merged").unwrap());
    let branch = CandidateRevision::new("branch-one").unwrap();
    let mut verification = CompositeVerification::new(
        CompositeRevision {
            work: work.clone(),
            revision: request.candidate.clone(),
            component_revisions: vec![
                branch.clone(),
                CandidateRevision::new("branch-two").unwrap(),
            ],
            base: request.base.clone(),
            merged_tree: request.artifacts.clone(),
            intent: request.intent,
            spec: request.spec.clone(),
        },
        request.clone(),
        WorkRevision::ZERO,
    );
    assert_eq!(verification.state(), CompositeVerificationState::Pending);
    assert!(!verification.can_declare_complete());

    let cancel = CancellationToken::new();
    let host = frozen.verifier(root.path(), &FixtureRunner(0));
    let branch_request = frozen.request(&work, branch);
    let branch_receipt = host.verify(branch_request.clone(), &cancel).await.unwrap();
    assert!(
        verification
            .apply_receipt(&host, branch_request, branch_receipt)
            .is_err()
    );

    let mut alternate = FrozenRun::new(b"merged output");
    alternate.suite = TestSuiteManifest::new(
        BTreeMap::new(),
        vec!["another-check".into()],
        vec!["fixture-check".into()],
    )
    .unwrap();
    let alternate_req = alternate.request(&work, request.candidate.clone());
    let alternate_host = alternate.verifier(root.path(), &FixtureRunner(0));
    let alternate_receipt = alternate_host
        .verify(alternate_req.clone(), &cancel)
        .await
        .unwrap();
    assert!(matches!(
        verification.apply_receipt(&alternate_host, alternate_req, alternate_receipt),
        Err(CompositeVerificationError::FrozenRequestMismatch)
    ));

    let failed_host = frozen.verifier(root.path(), &FixtureRunner(1));
    let failed = failed_host.verify(request.clone(), &cancel).await.unwrap();
    assert_eq!(
        verification
            .apply_receipt(&failed_host, request.clone(), failed.clone())
            .unwrap(),
        CompositeVerificationState::Failed {
            receipt_id: failed.id
        }
    );
    assert!(!verification.can_declare_complete());

    let passed = host.verify(request.clone(), &cancel).await.unwrap();
    let mut forged = passed.clone();
    forged.id = ReceiptId::new("self-reported").unwrap();
    assert!(
        verification
            .apply_receipt(&host, request.clone(), forged)
            .is_err()
    );
    assert!(!verification.can_declare_complete());
    assert_eq!(
        verification
            .apply_receipt(&host, request, passed.clone())
            .unwrap(),
        CompositeVerificationState::Passed {
            receipt_id: passed.id
        }
    );
    assert!(verification.can_declare_complete());
    verification
        .advance_workspace_base(kiana_evals::work_d3::WorkspaceDigest::from_bytes(
            b"changed",
        ))
        .unwrap();
    assert_eq!(verification.state(), CompositeVerificationState::Pending);
    assert!(!verification.can_declare_complete());
}

fn signal() -> StructuredOutcomeSignal {
    StructuredOutcomeSignal {
        exit_code: 1,
        failure_kind: FailureKind::Test,
        tool_kinds: vec![ToolKind::Test],
        outcome_delta_bp: 500,
        dependency_fingerprint_sha256: [1; 32],
    }
}

fn source(label: TrustLabel, deterministic: DeterministicSignal) -> SkillEvidenceSource {
    SkillEvidenceSource {
        trust: TrustContext::from_host(label),
        deterministic,
    }
}

fn skill_route(trigger: u32) -> SkillRoute {
    SkillRoute::new(
        [RouteCondition::Trigger(trigger)],
        [RouteCondition::Tool(ToolKind::Read)],
    )
    .unwrap()
}

fn add_skill(
    library: &mut SkillCardLibrary,
    id: u32,
    scope: SkillScope,
) -> Result<(), SkillCardError> {
    library.add_candidate(
        u64::from(id),
        scope,
        skill_route(id),
        [9; 32],
        signal(),
        source(TrustLabel::Host, DeterministicSignal::TestExit),
    )
}

#[test]
fn skill_extraction_only_accepts_closed_signals_from_the_host() {
    // Exhaustive destructuring makes widening the input type a compile-time test failure.
    let StructuredOutcomeSignal {
        exit_code,
        failure_kind,
        tool_kinds,
        outcome_delta_bp,
        dependency_fingerprint_sha256,
    } = signal();
    let _: (i32, FailureKind, Vec<ToolKind>, i32, [u8; 32]) = (
        exit_code,
        failure_kind,
        tool_kinds,
        outcome_delta_bp,
        dependency_fingerprint_sha256,
    );

    let holdout = [4; 32];
    let mut library = SkillCardLibrary::new([holdout]);
    for (task, trust, expected) in [
        (
            [9; 32],
            source(TrustLabel::Untrusted, DeterministicSignal::TestExit),
            SkillCardError::UntrustedSource,
        ),
        (
            [9; 32],
            source(TrustLabel::Host, DeterministicSignal::Missing),
            SkillCardError::MissingDeterministicSignal,
        ),
        (
            holdout,
            source(TrustLabel::Host, DeterministicSignal::TestExit),
            SkillCardError::HoldoutUsedForExtraction,
        ),
    ] {
        assert_eq!(
            library.add_candidate(1, SkillScope::Global, skill_route(1), task, signal(), trust),
            Err(expected)
        );
        assert!(library.get(1).is_none());
    }
}

async fn record_trial(
    library: &mut SkillCardLibrary,
    root: &Path,
    task: &WorkUid,
    (baseline_exit, candidate_exit): (i32, i32),
    forge: bool,
) -> Result<(), SkillCardError> {
    let baseline = FrozenRun::new(b"baseline output");
    let skill = FrozenRun::new(b"skill output");
    let baseline_req = baseline.request(task, CandidateRevision::new("baseline").unwrap());
    let skill_req = skill.request(task, library.get(1).unwrap().evaluation_revision());
    let baseline_runner = FixtureRunner(baseline_exit);
    let baseline_host = baseline.verifier(root, &baseline_runner);
    let runner = FixtureRunner(candidate_exit);
    let skill_host = skill.verifier(root, &runner);
    let cancel = CancellationToken::new();
    let baseline_receipt = baseline_host
        .verify(baseline_req.clone(), &cancel)
        .await
        .unwrap();
    let mut skill_receipt = skill_host.verify(skill_req.clone(), &cancel).await.unwrap();
    if forge {
        skill_receipt.id = ReceiptId::new("fabricated").unwrap();
    }
    library.record_verifier_trial(
        1,
        SkillTrialRun {
            verifier: &baseline_host,
            request: &baseline_req,
            receipt: &baseline_receipt,
        },
        SkillTrialRun {
            verifier: &skill_host,
            request: &skill_req,
            receipt: &skill_receipt,
        },
    )
}

#[tokio::test]
async fn skill_requires_two_independent_held_out_tasks_and_retires_after_repeated_failures() {
    let root = tempfile::tempdir().unwrap();
    let [
        holdout_a,
        holdout_b,
        ordinary,
        failure_a,
        pass,
        failure_b,
        failure_c,
    ] = [
        "holdout-a",
        "holdout-b",
        "ordinary",
        "failure-a",
        "recovery",
        "failure-b",
        "failure-c",
    ]
    .map(|id| WorkUid::new(id).unwrap());
    let mut library = SkillCardLibrary::new([skill_task_id(&holdout_a), skill_task_id(&holdout_b)]);
    add_skill(&mut library, 1, SkillScope::Global).unwrap();
    let routing = SkillRoutingContext {
        repo: None,
        trigger: 1,
        failure_kind: FailureKind::Test,
        tool_kinds: &[ToolKind::Test],
    };
    assert_eq!(
        library.get(1).unwrap().lifecycle(),
        SkillCardLifecycle::Candidate
    );
    assert!(library.active_instruction(&routing).is_none());
    assert_eq!(
        record_trial(&mut library, root.path(), &ordinary, (1, 0), false).await,
        Err(SkillCardError::NotHoldoutTask)
    );
    assert_eq!(
        record_trial(&mut library, root.path(), &holdout_a, (1, 0), true).await,
        Err(SkillCardError::InvalidVerifierReceipt)
    );
    record_trial(&mut library, root.path(), &holdout_a, (1, 0), false)
        .await
        .unwrap();
    assert_eq!(
        library.promote_to_active(1),
        Err(SkillCardError::InsufficientBenefit)
    );
    assert_eq!(
        record_trial(&mut library, root.path(), &holdout_a, (1, 0), false).await,
        Err(SkillCardError::DuplicateTrial)
    );
    record_trial(&mut library, root.path(), &holdout_b, (1, 0), false)
        .await
        .unwrap();
    library.promote_to_active(1).unwrap();
    assert!(library.active_instruction(&routing).is_some());
    assert!(
        library
            .active_instruction(&SkillRoutingContext {
                tool_kinds: &[ToolKind::Read],
                ..routing
            })
            .is_none()
    );

    for (task, outcome) in [(&failure_a, 1), (&pass, 0), (&failure_b, 1)] {
        record_trial(&mut library, root.path(), task, (1, outcome), false)
            .await
            .unwrap();
        assert_eq!(
            library.get(1).unwrap().lifecycle(),
            SkillCardLifecycle::Active
        );
    }
    record_trial(&mut library, root.path(), &failure_c, (1, 1), false)
        .await
        .unwrap();
    assert_eq!(
        library.get(1).unwrap().lifecycle(),
        SkillCardLifecycle::Retired
    );
    assert!(library.active_instruction(&routing).is_none());
}

#[tokio::test]
async fn equal_gains_and_regressions_cannot_promote_a_skill() {
    let root = tempfile::tempdir().unwrap();
    let tasks = ["gain-a", "gain-b", "loss-a", "loss-b"].map(|id| WorkUid::new(id).unwrap());
    let mut library = SkillCardLibrary::new(tasks.iter().map(skill_task_id));
    add_skill(&mut library, 1, SkillScope::Global).unwrap();
    for (task, exits) in tasks.iter().zip([(1, 0), (1, 0), (0, 1), (0, 1)]) {
        record_trial(&mut library, root.path(), task, exits, false)
            .await
            .unwrap();
    }
    assert_eq!(
        library.promote_to_active(1),
        Err(SkillCardError::InsufficientBenefit)
    );
}

#[tokio::test]
async fn dependency_drift_and_owner_policy_edits_invalidate_previously_earned_evidence() {
    let repo = |dep_fingerprint| SkillScope::RepoScoped {
        repo_id: 1,
        dep_fingerprint,
    };
    let root = tempfile::tempdir().unwrap();
    let [a, b] = ["holdout-a", "holdout-b"].map(|id| WorkUid::new(id).unwrap());
    let mut library = SkillCardLibrary::new([skill_task_id(&a), skill_task_id(&b)]);
    assert_eq!(
        add_skill(&mut library, 1, repo([2; 32])),
        Err(SkillCardError::DependencyMismatch)
    );
    add_skill(&mut library, 1, repo([1; 32])).unwrap();
    for task in [&a, &b] {
        record_trial(&mut library, root.path(), task, (1, 0), false)
            .await
            .unwrap();
    }
    library.promote_to_active(1).unwrap();
    let previous = library.get(1).unwrap().evaluation_revision();
    assert_eq!(library.refresh_dependency(2, [2; 32]), 0);
    assert_eq!(library.refresh_dependency(1, [2; 32]), 1);
    assert_eq!(library.refresh_dependency(1, [2; 32]), 0);
    assert_ne!(library.get(1).unwrap().evaluation_revision(), previous);
    assert_eq!(
        library.get(1).unwrap().lifecycle(),
        SkillCardLifecycle::NeedsRevalidation
    );
    assert_eq!(
        library.promote_to_active(1),
        Err(SkillCardError::InsufficientBenefit)
    );

    let confirmation = ConfirmationRef::new("owner-confirmed-exact-sanitized-text").unwrap();
    let text = "Run the focused checks in the approved test harness.";
    assert!(matches!(
        OwnerSanitizedApproval::from_owner(
            TrustContext::from_host(TrustLabel::Untrusted),
            &confirmation,
            1,
            text,
        ),
        Err(SkillCardError::OwnerApprovalRequired)
    ));
    let approval = OwnerSanitizedApproval::from_owner(
        TrustContext::from_host(TrustLabel::LocalUser),
        &confirmation,
        1,
        text,
    )
    .unwrap();
    library.apply_owner_approval(approval).unwrap();
    assert_eq!(
        library.get(1).unwrap().lifecycle(),
        SkillCardLifecycle::Candidate
    );
    assert_eq!(
        library.promote_to_active(1),
        Err(SkillCardError::InsufficientBenefit)
    );
    for task in [&a, &b] {
        record_trial(&mut library, root.path(), task, (1, 0), false)
            .await
            .unwrap();
    }
    library.promote_to_active(1).unwrap();
    let context = SkillRoutingContext {
        repo: Some((1, [2; 32])),
        trigger: 1,
        failure_kind: FailureKind::Test,
        tool_kinds: &[],
    };
    assert_eq!(library.active_instruction(&context), Some(text));
    assert!(
        library
            .active_instruction(&SkillRoutingContext {
                repo: Some((1, [1; 32])),
                ..context
            })
            .is_none()
    );
    library.rollback(1).unwrap();
    assert_eq!(
        library.get(1).unwrap().lifecycle(),
        SkillCardLifecycle::Retired
    );
    assert!(library.active_instruction(&context).is_none());
}

#[test]
fn skill_routes_require_exclusions_and_caps_apply_per_scope() {
    use RouteCondition::{Tool, Trigger};

    assert!(matches!(
        SkillRoute::new([], [Tool(ToolKind::Read)]),
        Err(SkillCardError::InvalidRoute)
    ));
    assert!(matches!(
        SkillRoute::new([Trigger(1)], []),
        Err(SkillCardError::InvalidRoute)
    ));
    let mut library = SkillCardLibrary::default();
    add_skill(&mut library, 1, SkillScope::Global).unwrap();
    assert_eq!(
        library.add_candidate(
            2,
            SkillScope::Global,
            skill_route(1),
            [9; 32],
            signal(),
            source(TrustLabel::Host, DeterministicSignal::TestExit)
        ),
        Err(SkillCardError::ConflictingRoute)
    );
    let exclusive =
        SkillRoute::new([Trigger(1), Tool(ToolKind::Read)], [Tool(ToolKind::Shell)]).unwrap();
    library
        .add_candidate(
            2,
            SkillScope::Global,
            exclusive,
            [9; 32],
            signal(),
            source(TrustLabel::Host, DeterministicSignal::TestExit),
        )
        .unwrap();
    for id in 3..=10 {
        add_skill(&mut library, id, SkillScope::Global).unwrap();
    }
    assert_eq!(
        add_skill(&mut library, 11, SkillScope::Global),
        Err(SkillCardError::CapacityReached)
    );

    let repo = |repo_id| SkillScope::RepoScoped {
        repo_id,
        dep_fingerprint: [1; 32],
    };
    for id in 100..120 {
        add_skill(&mut library, id, repo(1)).unwrap();
    }
    assert_eq!(
        add_skill(&mut library, 120, repo(1)),
        Err(SkillCardError::CapacityReached)
    );
    add_skill(&mut library, 120, repo(2)).unwrap();
}
