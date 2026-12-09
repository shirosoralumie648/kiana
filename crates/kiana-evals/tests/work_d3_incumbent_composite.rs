use std::collections::BTreeMap;

use kiana_evals::work_d3::composite::{
    CompositeAcceptanceEngine, DivergedAcceptancePair, compute_composite_digest,
    encode_task_projection,
};
use kiana_evals::work_d3::incumbent::{
    CurrentAcceptanceContext, IncumbentLedger, JudgeProposal, apply_verdict,
    project_verification_receipt,
};
use kiana_evals::work_d3::profiles::{
    FieldConstraint, ManualConfirmationLedger, ManualConfirmationRecord, ProjectionSurfaceView,
    StructuredDeliverableOracle, StructuredDeliverableSchema,
};
use kiana_evals::work_d3::{
    AcceptanceProjection, ArtifactManifestDigest, CompositeRevision, DecisionId, DivergedCandidate,
    EnvironmentDigest, FrozenSpecDigest, NonCodingProfile, ReceiptId, TestManifestDigest,
    ValidatedVerdict, VerificationReceipt, VerificationRequest, VerifiedScore,
    VerifierProfileDigest, WorkspaceDigest,
};
use kiana_session::work_d0::types::{
    CandidateRevision, CommitError, Digest, EvidenceRef, IntentRevision, WorkRevision, WorkUid,
};
use kiana_session::work_d0::verification::VerificationOutcome;
use serde_json::json;

fn revision(label: &str) -> CandidateRevision {
    CandidateRevision::new(label).unwrap()
}

fn digest(digit: char) -> Digest {
    Digest::parse(digit.to_string().repeat(64)).unwrap()
}

fn request(candidate: &str, artifact: char) -> VerificationRequest {
    VerificationRequest {
        work: WorkUid::new("work").unwrap(),
        candidate: revision(candidate),
        artifacts: ArtifactManifestDigest(digest(artifact)),
        spec: FrozenSpecDigest(digest('1')),
        intent: IntentRevision(2),
        base: WorkspaceDigest(digest('3')),
        suite: TestManifestDigest(digest('4')),
        profile: VerifierProfileDigest(digest('5')),
        environment: EnvironmentDigest(digest('6')),
    }
}

fn evidence(request: &VerificationRequest, label: &str) -> EvidenceRef {
    EvidenceRef {
        id: label.into(),
        work: request.work.clone(),
        sha256: Digest::from_bytes(label.as_bytes()),
        byte_len: label.len() as u64,
        media_type: None,
    }
}

fn verdict(
    request: &VerificationRequest,
    label: &str,
    passed: bool,
    score: Option<(i64, &str)>,
) -> ValidatedVerdict {
    let evidence = evidence(request, label);
    let outcome = if passed {
        VerificationOutcome::Passed {
            evidence: evidence.clone(),
        }
    } else {
        VerificationOutcome::Failed {
            evidence: evidence.clone(),
        }
    };
    let receipt = VerificationReceipt {
        id: ReceiptId::new(label).unwrap(),
        request: request.digest().unwrap(),
        suite_ran: None,
        outcome,
        evidence,
    };
    ValidatedVerdict {
        request: request.clone(),
        projection: project_verification_receipt(&receipt),
        receipt,
        score: score.map(|(primary_points, key)| VerifiedScore {
            primary_points,
            secondary_points: 0,
            tie_break_key: key.into(),
        }),
    }
}

fn wave_one(request: &VerificationRequest) -> IncumbentLedger {
    let context = CurrentAcceptanceContext::from(request);
    let mut ledger = IncumbentLedger::new(context.clone(), WorkRevision::ZERO);
    ledger
        .commit_wave_one(
            &context,
            WorkRevision::ZERO,
            verdict(request, "wave-one-pass", true, Some((20, "a"))),
            "Wave one rollout".into(),
            50,
        )
        .unwrap();
    ledger
}

#[test]
fn work_d3_ac04_pdr_incumbent_survives_judge_drop_wave2_failure_crash_and_cas_replaces_better() {
    let first = request("wave-one", '7');
    let mut ledger = wave_one(&first);
    let incumbent = ledger.incumbent().unwrap().clone();
    assert_eq!(incumbent.incumbent.incumbent_revision, 1);
    assert_eq!(incumbent.incumbent.bytes, first.artifacts);
    assert_eq!(incumbent.incumbent.receipt.as_str(), "wave-one-pass");
    assert_eq!(incumbent.incumbent.score.primary_points, 20);
    assert_eq!(incumbent.rollout_summary, "Wave one rollout");
    assert!(matches!(
        ledger.projection(),
        AcceptanceProjection::Accepted { receipt } if receipt == &incumbent.incumbent.receipt
    ));

    let second = request("wave-two", '8');
    let challenger = CurrentAcceptanceContext::from(&second);
    let proposal = JudgeProposal {
        suggested_winner: Some(second.candidate.clone()),
        drop_incumbent_request: true,
        ranking: vec![second.candidate.clone()],
    };
    ledger.apply_judge_proposal(proposal.clone());
    assert_eq!(ledger.judge_proposals(), &[proposal]);
    assert_eq!(ledger.incumbent(), Some(&incumbent));
    assert_eq!(ledger.work_revision(), WorkRevision(1));

    let persisted = ledger.serialize_snapshot().unwrap();
    let mut ledger = IncumbentLedger::restore_snapshot(&persisted).unwrap();
    assert_eq!(ledger.serialize_snapshot().unwrap(), persisted);
    let revision = ledger
        .advance_context(WorkRevision(1), challenger.clone())
        .unwrap();
    assert!(incumbent.incumbent.is_eligible_for(&challenger));
    assert!(ledger.start_wave_two(revision, 51).is_err());
    assert_eq!(ledger.incumbent(), Some(&incumbent));
    let attempt = ledger.start_wave_two(revision, 50).unwrap();
    assert_eq!(attempt.verification_budget(), 50);
    assert_eq!(attempt.expected_incumbent_revision(), 1);

    let during_wave_two = ledger.serialize_snapshot().unwrap();
    let mut restored = IncumbentLedger::restore_snapshot(&during_wave_two).unwrap();
    assert_eq!(restored.running_wave_two(), Some(&attempt));
    assert_eq!(restored.incumbent(), Some(&incumbent));
    restored.abandon_wave_two(&attempt).unwrap();
    assert!(restored.running_wave_two().is_none());
    assert_eq!(restored.incumbent(), Some(&incumbent));

    let mut failed = IncumbentLedger::restore_snapshot(&during_wave_two).unwrap();
    let receipt = failed
        .finish_wave_two(
            &challenger,
            &attempt,
            1,
            verdict(&second, "wave-two-fail", false, Some((100, "b"))),
            String::new(),
        )
        .unwrap();
    assert!(matches!(
        receipt.projection,
        AcceptanceProjection::Rejected { .. }
    ));
    assert_eq!(failed.incumbent(), Some(&incumbent));
    assert!(failed.running_wave_two().is_none());

    for (score, key) in [(19, "z"), (20, "a")] {
        let mut weaker = ledger.clone();
        weaker
            .finish_wave_two(
                &challenger,
                &attempt,
                1,
                verdict(&second, "wave-two-weaker", true, Some((score, key))),
                "Weaker rollout".into(),
            )
            .unwrap();
        assert_eq!(weaker.incumbent(), Some(&incumbent));
        assert!(weaker.incumbent_history().is_empty());
    }

    let stale = verdict(&second, "stale-incumbent-cas", true, Some((20, "b")));
    let current_projection = ledger.projection().clone();
    assert!(matches!(
        ledger.finish_wave_two(&challenger, &attempt, 0, stale.clone(), "Rollout".into()),
        Err(CommitError::RevisionConflict { .. })
    ));
    assert_eq!(ledger.incumbent(), Some(&incumbent));
    assert_eq!(ledger.projection(), &current_projection);
    assert!(ledger.historical_receipts().contains(&stale));

    let better = verdict(&second, "wave-two-better", true, Some((20, "b")));
    let receipt = ledger
        .finish_wave_two(
            &challenger,
            &attempt,
            1,
            better.clone(),
            "Better rollout".into(),
        )
        .unwrap();
    assert_eq!(receipt.work_revision, WorkRevision(3));
    let promoted = ledger.incumbent().unwrap();
    assert_eq!(promoted.incumbent.incumbent_revision, 2);
    assert_eq!(promoted.incumbent.receipt, better.receipt.id);
    assert_eq!(promoted.incumbent.bytes, second.artifacts);
    assert_eq!(ledger.incumbent_history(), &[incumbent]);
    let saved = ledger.serialize_snapshot().unwrap();
    assert_eq!(IncumbentLedger::restore_snapshot(&saved).unwrap(), ledger);
}

#[test]
fn work_d3_ac04_drift_preserves_historical_verdict_and_requires_reverification() {
    let first = request("wave-one", '7');
    let original = CurrentAcceptanceContext::from(&first);
    let ledger = wave_one(&first);

    let mut revision_only = ledger.clone();
    revision_only
        .advance_context(WorkRevision(1), original.clone())
        .unwrap();
    let stale = verdict(&first, "same-context-old-work-revision", true, None);
    assert!(matches!(
        apply_verdict(
            &mut revision_only,
            &original,
            WorkRevision(1),
            stale.clone()
        ),
        Err(CommitError::RevisionConflict { .. })
    ));
    assert_eq!(revision_only.historical_receipts().last(), Some(&stale));
    assert_eq!(revision_only.projection(), ledger.projection());

    let mut changed_work = first.clone();
    changed_work.work = WorkUid::new("other-work").unwrap();
    let mut changed_candidate = first.clone();
    changed_candidate.candidate = revision("changed-candidate");
    let mut changed_spec = first.clone();
    changed_spec.spec = FrozenSpecDigest(digest('9'));
    let mut changed_intent = first.clone();
    changed_intent.intent = IntentRevision(3);
    let mut changed_base = first.clone();
    changed_base.base = WorkspaceDigest(digest('9'));
    let mut changed_profile = first.clone();
    changed_profile.profile = VerifierProfileDigest(digest('9'));
    for (changed, eligible) in [
        (changed_work, false),
        (changed_candidate, true),
        (changed_spec, false),
        (changed_intent, false),
        (changed_base, false),
        (changed_profile, false),
    ] {
        let mut store = ledger.clone();
        let changed_context = CurrentAcceptanceContext::from(&changed);
        let stale = verdict(&changed, "mismatched-field", true, None);
        assert!(matches!(
            apply_verdict(&mut store, &original, WorkRevision(1), stale.clone()),
            Err(CommitError::InvalidTransition(_))
        ));
        assert_eq!(store.historical_receipts().last(), Some(&stale));
        assert_eq!(store.projection(), ledger.projection());
        assert_eq!(store.incumbent(), ledger.incumbent());
        assert_eq!(
            store
                .incumbent()
                .unwrap()
                .incumbent
                .is_eligible_for(&changed_context),
            eligible
        );

        if changed_context.work == original.work {
            let live_revision = store
                .advance_context(WorkRevision(1), changed_context.clone())
                .unwrap();
            let live_projection = store.projection().clone();
            let before_change = verdict(&first, "before-drift", true, None);
            assert!(matches!(
                apply_verdict(
                    &mut store,
                    &changed_context,
                    WorkRevision(1),
                    before_change.clone()
                ),
                Err(CommitError::RevisionConflict { .. })
            ));
            assert!(matches!(
                apply_verdict(&mut store, &original, live_revision, before_change.clone()),
                Err(CommitError::InvalidTransition(_))
            ));
            assert_eq!(store.historical_receipts().last(), Some(&before_change));
            assert_eq!(store.projection(), &live_projection);
            assert_eq!(store.incumbent(), ledger.incumbent());
            let saved = store.serialize_snapshot().unwrap();
            assert_eq!(IncumbentLedger::restore_snapshot(&saved).unwrap(), store);
        }
    }

    let mut store = ledger;
    let mut forged = verdict(&first, "failed", false, None);
    forged.projection = AcceptanceProjection::Accepted {
        receipt: forged.receipt.id.clone(),
    };
    assert!(matches!(
        apply_verdict(&mut store, &original, WorkRevision(1), forged),
        Err(CommitError::InvalidChange(_))
    ));

    let second = request("wave-two", '8');
    let challenger = CurrentAcceptanceContext::from(&second);
    let wave_revision = store
        .advance_context(WorkRevision(1), challenger.clone())
        .unwrap();
    let attempt = store.start_wave_two(wave_revision, 1).unwrap();
    let mut drifted = challenger;
    drifted.base = WorkspaceDigest(digest('9'));
    store
        .advance_context(wave_revision, drifted.clone())
        .unwrap();
    let stale = verdict(
        &second,
        "wave-pass-before-base-drift",
        true,
        Some((30, "b")),
    );
    assert!(matches!(
        store.finish_wave_two(&drifted, &attempt, 1, stale.clone(), "Stale rollout".into()),
        Err(CommitError::RevisionConflict { .. })
    ));
    assert_eq!(store.historical_receipts().last(), Some(&stale));
    assert_eq!(store.incumbent().unwrap().incumbent.incumbent_revision, 1);
    assert!(
        !store
            .incumbent()
            .unwrap()
            .incumbent
            .is_eligible_for(&drifted)
    );
    assert!(matches!(
        store.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
}

#[test]
fn work_d3_ac05_non_coding_structured_oracle_and_user_accepted_unverified_surfaces() {
    let mut request = request("report", '7');
    let profile = NonCodingProfile::StructuredDeliverable {
        schema_digest: StructuredDeliverableSchema::default().digest(),
        required_fields: vec!["title".into(), "count".into()],
        require_source_citations: true,
    };
    request.profile = StructuredDeliverableOracle::profile_digest(&profile);
    let source = evidence(&request, "source");
    let payload = json!({"title": "Report", "count": 0});
    let receipt = StructuredDeliverableOracle::evaluate(
        &profile,
        &request,
        &payload,
        std::slice::from_ref(&source),
    )
    .unwrap();
    let verified = project_verification_receipt(&receipt);
    assert!(
        matches!(verified, AcceptanceProjection::Accepted { ref receipt } if receipt.as_str().starts_with("structured-deliverable:"))
    );
    let evidence_bytes = StructuredDeliverableOracle::evidence_bytes(
        &request,
        &payload,
        std::slice::from_ref(&source),
        &[],
    )
    .unwrap();
    receipt
        .evidence
        .verify_bytes(evidence_bytes.as_bytes())
        .unwrap();
    let context = CurrentAcceptanceContext::from(&request);
    let mut ledger = IncumbentLedger::new(context.clone(), WorkRevision::ZERO);
    apply_verdict(
        &mut ledger,
        &context,
        WorkRevision::ZERO,
        ValidatedVerdict {
            request: request.clone(),
            receipt,
            projection: verified.clone(),
            score: None,
        },
    )
    .unwrap();
    let surface = ProjectionSurfaceView::from(ledger.projection());
    assert_eq!(surface.api_status, "accepted");
    assert!(surface.counts_as_accepted && surface.counts_in_pass_pow_k);

    let mut foreign = evidence(&request, "foreign");
    foreign.work = WorkUid::new("foreign-work").unwrap();
    let mut malformed = evidence(&request, "malformed");
    malformed.id.clear();
    for (payload, citations, expected) in [
        (
            json!({"count": 0}),
            vec![],
            vec!["field:title", "source_citations"],
        ),
        (
            json!({"title": " ", "count": 0}),
            vec![foreign, malformed],
            vec!["citation:0", "citation:1", "field:title"],
        ),
    ] {
        let receipt =
            StructuredDeliverableOracle::evaluate(&profile, &request, &payload, &citations)
                .unwrap();
        let VerificationOutcome::Unverifiable { gap } = &receipt.outcome else {
            panic!("expected missing structured checks");
        };
        assert_eq!(gap.missing_checks, expected);
        assert_eq!(
            project_verification_receipt(&receipt),
            AcceptanceProjection::Unverified {
                reason: gap.clone()
            }
        );
    }

    let schema = StructuredDeliverableSchema {
        fields: BTreeMap::from([(
            "count".into(),
            FieldConstraint::IntegerRange { min: 0, max: 100 },
        )]),
    };
    let constrained = NonCodingProfile::StructuredDeliverable {
        schema_digest: schema.digest(),
        required_fields: vec!["count".into()],
        require_source_citations: false,
    };
    request.profile = StructuredDeliverableOracle::profile_digest(&constrained);
    assert!(StructuredDeliverableOracle::evaluate(&constrained, &request, &payload, &[]).is_err());
    let constrained_receipt = StructuredDeliverableOracle::evaluate_with_schema(
        &constrained,
        &request,
        &json!({"count": 101}),
        &[],
        &schema,
    )
    .unwrap();
    assert!(matches!(
        constrained_receipt.outcome,
        VerificationOutcome::Unverifiable { gap } if gap.missing_checks == ["field:count"]
    ));
    assert!(matches!(
        StructuredDeliverableOracle::evaluate_with_schema(
            &constrained,
            &request,
            &payload,
            &[],
            &schema,
        )
        .unwrap()
        .outcome,
        VerificationOutcome::Passed { .. }
    ));

    let mut confirmations = ManualConfirmationLedger::default();
    let original = ManualConfirmationRecord {
        operator: "user".into(),
        work: request.work.clone(),
        candidate: request.candidate.clone(),
        candidate_digest: request.artifacts.clone(),
        decision_id: DecisionId::new("decision").unwrap(),
        decided_at_ms: 100,
        rationale: "Approved the report for use".into(),
    };
    let manual = confirmations.confirm(original.clone()).unwrap();
    assert!(matches!(
        manual, AcceptanceProjection::UserAcceptedUnverified { ref decision }
            if decision == &original.decision_id
    ));
    let surface = ProjectionSurfaceView::from(&manual);
    assert_eq!(surface.api_status, "user_accepted_unverified");
    assert_eq!(surface.tui_badge, "User accepted (unverified)");
    assert_eq!(surface.export_label, "User accepted (unverified)");
    assert!(!surface.counts_as_accepted && !surface.counts_in_pass_pow_k);
    assert_eq!(
        confirmations.projection_for(
            &original.work,
            &original.candidate,
            &original.candidate_digest
        ),
        Some(manual)
    );
    for candidate in ["replacement", "left-branch", "right-branch"] {
        assert_eq!(
            confirmations.projection_for(
                &original.work,
                &revision(candidate),
                &original.candidate_digest
            ),
            None
        );
    }
    assert_eq!(
        confirmations.projection_for(
            &original.work,
            &original.candidate,
            &ArtifactManifestDigest(digest('9'))
        ),
        None
    );
    confirmations.revoke(&original.decision_id).unwrap();
    assert_eq!(
        confirmations.projection_for(
            &original.work,
            &original.candidate,
            &original.candidate_digest
        ),
        None
    );
    assert_eq!(
        confirmations
            .history_for(&original.work, &original.candidate)
            .collect::<Vec<_>>(),
        vec![&original]
    );
}

#[test]
fn work_d3_ac06_composite_rejects_component_inheritance_handles_diverged_and_goldens() {
    let left = request("left", '7');
    let right = request("right", '8');
    let merged = request("merged", '9');
    let base_context = CurrentAcceptanceContext::from(&left);
    let mut left_store = IncumbentLedger::new(base_context.clone(), WorkRevision(4));
    let right_context = CurrentAcceptanceContext::from(&right);
    let mut right_store = IncumbentLedger::new(right_context.clone(), WorkRevision(4));
    let left_pass = verdict(&left, "left-pass", true, None);
    let right_pass = verdict(&right, "right-pass", true, None);
    apply_verdict(
        &mut left_store,
        &base_context,
        WorkRevision(4),
        left_pass.clone(),
    )
    .unwrap();
    apply_verdict(
        &mut right_store,
        &right_context,
        WorkRevision(4),
        right_pass.clone(),
    )
    .unwrap();
    assert!(matches!(
        left_store.projection(),
        AcceptanceProjection::Accepted { .. }
    ));
    assert!(matches!(
        right_store.projection(),
        AcceptanceProjection::Accepted { .. }
    ));

    let composite = CompositeRevision {
        work: merged.work.clone(),
        revision: merged.candidate.clone(),
        component_revisions: vec![left.candidate.clone(), right.candidate.clone()],
        base: merged.base.clone(),
        merged_tree: merged.artifacts.clone(),
        intent: merged.intent,
        spec: merged.spec.clone(),
    };
    let original_digest = compute_composite_digest(&composite);
    let mut reordered = composite.clone();
    reordered.component_revisions.swap(0, 1);
    assert_ne!(compute_composite_digest(&reordered), original_digest);
    for different in [
        CompositeRevision {
            base: WorkspaceDigest(digest('a')),
            ..composite.clone()
        },
        CompositeRevision {
            merged_tree: ArtifactManifestDigest(digest('a')),
            ..composite.clone()
        },
        CompositeRevision {
            intent: IntentRevision(3),
            ..composite.clone()
        },
        CompositeRevision {
            spec: FrozenSpecDigest(digest('a')),
            ..composite.clone()
        },
    ] {
        assert_ne!(compute_composite_digest(&different), original_digest);
    }

    let mut engine =
        CompositeAcceptanceEngine::new(composite, merged.profile.clone(), WorkRevision(4));
    let current = engine.context().clone();
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    assert!(
        engine
            .apply_verdict(&current, WorkRevision(4), left_pass.clone())
            .is_err()
    );
    let mut wrong_tree = merged.clone();
    wrong_tree.artifacts = left.artifacts.clone();
    assert!(
        engine
            .apply_verdict(
                &current,
                WorkRevision(4),
                verdict(&wrong_tree, "wrong-tree-pass", true, None)
            )
            .is_err()
    );
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    engine
        .apply_verdict(
            &current,
            WorkRevision(4),
            verdict(&merged, "merged-fail", false, None),
        )
        .unwrap();
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Rejected { .. }
    ));
    let composite_golden = engine.encode_projection().unwrap();

    let stale = verdict(&merged, "stale-merged-pass", true, None);
    engine
        .advance_workspace_base(WorkRevision(5), WorkspaceDigest(digest('a')))
        .unwrap();
    let drifted = engine.context().clone();
    let unverified = engine.projection().clone();
    assert!(matches!(
        engine.apply_verdict(&drifted, WorkRevision(5), stale.clone()),
        Err(CommitError::RevisionConflict { .. })
    ));
    assert_eq!(engine.historical_receipts().last(), Some(&stale));
    assert_eq!(engine.projection(), &unverified);
    let mut new_base_request = merged.clone();
    new_base_request.base = drifted.base.clone();
    assert!(matches!(
        engine.apply_verdict(
            &drifted,
            WorkRevision(6),
            verdict(&new_base_request, "refrozen-old-tree", true, None)
        ),
        Err(CommitError::InvalidTransition(_))
    ));
    assert_eq!(engine.projection(), &unverified);

    let branch =
        |request: &VerificationRequest, path: &str, proof: &ValidatedVerdict| DivergedCandidate {
            work: request.work.clone(),
            branch_id: request.candidate.as_str().into(),
            revision: request.candidate.clone(),
            artifacts: request.artifacts.clone(),
            base: request.base.clone(),
            conflict_paths: vec![path.into(), "conflict.txt".into()],
            projection: proof.projection.clone(),
        };
    let mut pair = DivergedAcceptancePair::new(
        branch(&left, "left.txt", &left_pass),
        branch(&right, "right.txt", &right_pass),
        &base_context,
        WorkRevision(4),
    )
    .unwrap();
    assert!(matches!(
        pair.branch("left").unwrap().projection,
        AcceptanceProjection::Unverified { .. }
    ));
    assert!(matches!(
        pair.branch("right").unwrap().projection,
        AcceptanceProjection::Unverified { .. }
    ));
    pair.apply_verdict("left", &base_context, WorkRevision(4), left_pass)
        .unwrap();
    assert!(matches!(
        pair.branch("right").unwrap().projection,
        AcceptanceProjection::Unverified { .. }
    ));
    pair.apply_verdict(
        "right",
        &right_context,
        WorkRevision(4),
        verdict(&right, "right-fail", false, None),
    )
    .unwrap();
    let left_branch = pair.branch("left").unwrap();
    let right_branch = pair.branch("right").unwrap();
    assert!(matches!(
        left_branch.projection,
        AcceptanceProjection::Accepted { .. }
    ));
    assert!(matches!(
        right_branch.projection,
        AcceptanceProjection::Rejected { .. }
    ));
    assert_eq!(left_branch.artifacts, left.artifacts);
    assert_eq!(right_branch.artifacts, right.artifacts);
    assert_eq!(left_branch.conflict_paths, ["left.txt", "conflict.txt"]);
    assert_eq!(right_branch.conflict_paths, ["right.txt", "conflict.txt"]);

    let task_golden = encode_task_projection(&left_store).unwrap();
    let diverged_golden = pair.encode_projection().unwrap();
    assert_projection_goldens(&task_golden, &composite_golden, &diverged_golden);
}

fn assert_projection_goldens(task: &str, composite: &str, diverged: &str) {
    const TASK: &str = concat!(
        r#"{"schemaVersion":1,"kind":"task","task":{"context":{"work":"work","candidate":"left","#,
        r#""spec":"1111111111111111111111111111111111111111111111111111111111111111","intent":2,"#,
        r#""base":"3333333333333333333333333333333333333333333333333333333333333333","#,
        r#""profile":"5555555555555555555555555555555555555555555555555555555555555555"},"#,
        r#""workRevision":5,"projection":{"status":"accepted","receipt":"left-pass"}}}"#,
    );
    const COMPOSITE: &str = concat!(
        r#"{"schemaVersion":1,"kind":"composite","composite":{"work":"work","revision":"merged","#,
        r#""componentRevisions":["left","right"],"#,
        r#""base":"3333333333333333333333333333333333333333333333333333333333333333","#,
        r#""mergedTree":"9999999999999999999999999999999999999999999999999999999999999999","intent":2,"#,
        r#""spec":"1111111111111111111111111111111111111111111111111111111111111111"},"#,
        r#""compositeDigest":"2a5c370368c52ff87b01a24eb7c1c3a434924695e3e8f3bd6076f2f343a926e8","#,
        r#""task":{"context":{"work":"work","candidate":"merged","#,
        r#""spec":"1111111111111111111111111111111111111111111111111111111111111111","intent":2,"#,
        r#""base":"3333333333333333333333333333333333333333333333333333333333333333","#,
        r#""profile":"5555555555555555555555555555555555555555555555555555555555555555"},"#,
        r#""workRevision":5,"projection":{"status":"rejected","receipt":"merged-fail"}}}"#,
    );
    const DIVERGED: &str = concat!(
        r#"{"schemaVersion":1,"kind":"diverged","branches":["#,
        r#"{"candidate":{"work":"work","branchId":"left","revision":"left","#,
        r#""artifacts":"7777777777777777777777777777777777777777777777777777777777777777","#,
        r#""base":"3333333333333333333333333333333333333333333333333333333333333333","#,
        r#""conflictPaths":["left.txt","conflict.txt"],"projection":{"status":"accepted","receipt":"left-pass"}},"#,
        r#""spec":"1111111111111111111111111111111111111111111111111111111111111111","intent":2,"#,
        r#""profile":"5555555555555555555555555555555555555555555555555555555555555555","workRevision":5},"#,
        r#"{"candidate":{"work":"work","branchId":"right","revision":"right","#,
        r#""artifacts":"8888888888888888888888888888888888888888888888888888888888888888","#,
        r#""base":"3333333333333333333333333333333333333333333333333333333333333333","#,
        r#""conflictPaths":["right.txt","conflict.txt"],"projection":{"status":"rejected","receipt":"right-fail"}},"#,
        r#""spec":"1111111111111111111111111111111111111111111111111111111111111111","intent":2,"#,
        r#""profile":"5555555555555555555555555555555555555555555555555555555555555555","workRevision":5}]}"#,
    );
    for (wire, kind, golden) in [
        (task, "task", TASK),
        (composite, "composite", COMPOSITE),
        (diverged, "diverged", DIVERGED),
    ] {
        let decoded = kiana_json::parse(wire).unwrap();
        assert_eq!(decoded["schemaVersion"], 1);
        assert_eq!(decoded["kind"], kind);
        assert_eq!(wire, kiana_json::stringify(&decoded));
        assert_eq!(wire, golden, "{kind} projection changed");
    }
}
