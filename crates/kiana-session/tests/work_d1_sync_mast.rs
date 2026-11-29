use std::collections::{BTreeMap, BTreeSet};

use kiana_ai::providers::faux::{RegisterFauxProviderOptions, create_faux_core};
use kiana_session::work_d0::extensions::{CommittedWorkEvent, FailureProbe, FailureSignal};
use kiana_session::work_d0::{
    CommitReceipt, Digest, JournalSeq, WorkRevision, WorkUid, canonical_json_digest,
    canonical_json_string,
};
use kiana_session::work_d1::sync_mast::{
    BoundedBlocked, MastProbe, SyncPlan, SyncPlanError, WaitFor, WorkflowView, analyze_sync_plan,
    find_wait_cycle,
};
use kiana_session::work_d1::{ArtifactId, Generation, PlanRevision, StepId};
use serde_json::{Value, json};

const CURRENT: Generation = Generation(2);

fn step(id: &str) -> StepId {
    StepId(id.into())
}

fn milestone(producer: &str, generation: Generation) -> WaitFor {
    WaitFor::Milestone {
        producer: step(producer),
        generation,
    }
}

fn artifact_wait(id: &ArtifactId, generation: Generation, digest: Option<Digest>) -> WaitFor {
    WaitFor::ArtifactState {
        artifact: id.clone(),
        generation,
        digest,
    }
}

#[test]
fn work_d1_sync_plan_cycle_is_canonical_across_insertion_orders() {
    let artifact = ArtifactId("b-output".into());
    let mut waits = vec![
        (
            step("0-entry"),
            vec![
                milestone("b", CURRENT),
                milestone("d", CURRENT),
                WaitFor::External {
                    key: "gate".into(),
                    deadline_ms: 100,
                },
            ],
        ),
        (
            step("a"),
            vec![
                artifact_wait(&artifact, CURRENT, None),
                milestone("d", CURRENT),
            ],
        ),
        (step("b"), vec![milestone("c", CURRENT)]),
        (step("c"), vec![milestone("a", CURRENT)]),
        (step("d"), vec![milestone("d", CURRENT)]),
    ];
    let mut known_steps = ["0-entry", "a", "b", "c", "d"].map(step);
    let expected = canonical_json_string(&json!(["a", "b", "c"]));

    for _ in 0..3 {
        let plan = SyncPlan {
            revision: PlanRevision(7),
            waits: waits.iter().cloned().collect(),
        };
        let view = WorkflowView {
            current_generation: CURRENT,
            artifact_producers: BTreeMap::from([(artifact.clone(), step("b"))]),
            known_steps: known_steps.iter().cloned().collect(),
            ..WorkflowView::default()
        };
        let cycle = find_wait_cycle(&plan, &view).unwrap();
        assert_eq!(
            canonical_json_string(&json!(cycle)).as_bytes(),
            expected.as_bytes()
        );

        waits.reverse();
        waits.rotate_left(1);
        known_steps.reverse();
        for (_, waits) in &mut waits {
            waits.reverse();
            waits.rotate_left(1);
        }
    }
}

#[test]
fn work_d1_sync_plan_satisfied_waits_and_external_waits_produce_no_false_cycle_and_missing_producer_errors()
 {
    let owner = step("owner");
    let artifact = ArtifactId("output".into());
    let digest = Digest::from_bytes(b"output contents");
    let mut view = WorkflowView {
        current_generation: CURRENT,
        completed_milestones: BTreeSet::from([(owner.clone(), CURRENT)]),
        artifacts: BTreeMap::from([((artifact.clone(), CURRENT), digest.clone())]),
        artifact_producers: BTreeMap::from([(artifact.clone(), owner.clone())]),
        known_steps: BTreeSet::from([owner.clone()]),
    };
    let mut plan = SyncPlan {
        revision: PlanRevision(1),
        waits: BTreeMap::from([(
            owner.clone(),
            vec![
                milestone("owner", CURRENT),
                milestone("owner", Generation(1)),
                artifact_wait(&artifact, CURRENT, Some(digest.clone())),
                artifact_wait(&artifact, CURRENT, None),
                artifact_wait(&artifact, Generation(3), Some(digest.clone())),
                WaitFor::External {
                    key: owner.0.clone(),
                    deadline_ms: 1_000,
                },
            ],
        )]),
    };

    let result = analyze_sync_plan(&plan, &view).unwrap();
    assert_eq!(result.cycle, None);
    assert_eq!(find_wait_cycle(&plan, &view), None);
    assert_eq!(
        result.bounded_blocked,
        BTreeMap::from([(
            owner.clone(),
            BTreeSet::from([BoundedBlocked {
                key: owner.0.clone(),
                deadline_ms: 1_000,
            }]),
        )])
    );

    let unmet = artifact_wait(
        &artifact,
        CURRENT,
        Some(Digest::from_bytes(b"different contents")),
    );
    plan.waits.get_mut(&owner).unwrap().push(unmet);
    assert_eq!(find_wait_cycle(&plan, &view), Some(vec![owner.clone()]));
    plan.waits.get_mut(&owner).unwrap().pop();

    let satisfied_artifact = artifact_wait(&artifact, CURRENT, None);
    view.artifact_producers.remove(&artifact);
    assert_eq!(
        analyze_sync_plan(&plan, &view),
        Err(SyncPlanError::MissingProducer {
            waiter: owner.clone(),
            wait: satisfied_artifact,
        })
    );
    view.artifact_producers.insert(artifact, owner.clone());

    let missing_milestone = milestone("unknown", CURRENT);
    view.completed_milestones.insert((step("unknown"), CURRENT));
    plan.waits
        .get_mut(&owner)
        .unwrap()
        .push(missing_milestone.clone());
    assert_eq!(
        analyze_sync_plan(&plan, &view),
        Err(SyncPlanError::MissingProducer {
            waiter: owner,
            wait: missing_milestone,
        })
    );
}

fn event(
    work: &WorkUid,
    seq: u64,
    kind: &str,
    step_id: Option<&str>,
    detail: Value,
) -> CommittedWorkEvent {
    let receipt = CommitReceipt {
        work_uid: work.clone(),
        revision: WorkRevision(seq),
        journal_seq: JournalSeq(seq),
        active_run: None,
        event_digest: canonical_json_digest(&json!([work, seq.to_string(), kind, step_id, detail])),
    };
    CommittedWorkEvent::from_receipt(
        &receipt,
        kind.into(),
        step_id.map(step),
        canonical_json_string(&detail),
    )
}

fn replay(probe: &dyn FailureProbe, events: &[CommittedWorkEvent]) -> Vec<FailureSignal> {
    events
        .iter()
        .flat_map(|event| {
            let signals = probe.inspect(event);
            assert_eq!(probe.inspect(event), signals);
            signals
        })
        .collect()
}

#[test]
fn work_d1_mast_detects_all_three_failure_classes_with_zero_false_positives_and_zero_provider_calls()
 {
    let provider = create_faux_core(RegisterFauxProviderOptions {
        api: Some("work-d1-mast-faux".into()),
        ..Default::default()
    });
    let calls_before = provider.state().call_count();
    let work = WorkUid("work-with-mast-fixtures".into());
    let probe = || MastProbe::new(work.clone(), 3_usize.try_into().unwrap());
    let committed = |seq, kind, detail| event(&work, seq, kind, Some("build"), detail);
    let digest = Digest::from_bytes(b"output contents");
    let failure = json!({"generation": 1, "failureDigest": Digest::from_bytes(b"build failed")});
    let handoff = json!({
        "artifactDigest": digest,
        "schema": "build-output/v1",
        "target": "verify",
        "generation": 1,
        "currentGeneration": 1,
    });
    let verification = json!({"generation": 1, "evidenceDigest": digest});
    let completion = |generation, steps, verifications| {
        json!({
            "generation": generation,
            "remainingRequiredSteps": steps,
            "remainingRequiredVerifications": verifications,
        })
    };
    let state_hash = json!({"generation": 2, "stateHash": Digest::from_bytes(b"idle state")});
    let without = |field| {
        let mut detail = handoff.clone();
        detail.as_object_mut().unwrap().remove(field);
        detail
    };
    let mut stale_handoff = handoff.clone();
    stale_handoff["generation"] = json!(0);
    let mut unverified_claim = completion(1, 0, 0);
    unverified_claim["evidenceDigest"] = json!(digest);

    let failures = [
        committed(1, "stepFailed", failure.clone()),
        committed(2, "stepFailed", failure.clone()),
        committed(3, "stepFailed", failure.clone()),
        committed(4, "handoff", without("artifactDigest")),
        committed(5, "handoff", without("schema")),
        committed(6, "handoff", without("target")),
        committed(7, "handoff", stale_handoff),
        committed(8, "completionClaim", unverified_claim),
        committed(9, "verificationPassed", verification.clone()),
        committed(10, "completionClaim", completion(1, 1, 0)),
        committed(11, "completionClaim", completion(1, 0, 1)),
        committed(12, "completionClaim", completion(1, 0, 0)),
        committed(13, "workObserved", state_hash.clone()),
        committed(14, "stepObserved", state_hash.clone()),
        committed(15, "workObserved", state_hash.clone()),
        committed(16, "workObserved", state_hash.clone()),
        committed(17, "completionClaim", completion(2, 0, 0)),
    ];
    let signals = replay(&probe(), &failures);
    let expected = [
        (3, "mast_no_progress_repetition"),
        (4, "mast_unusable_handoff"),
        (5, "mast_unusable_handoff"),
        (6, "mast_unusable_handoff"),
        (7, "mast_unusable_handoff"),
        (8, "mast_premature_completion"),
        (10, "mast_premature_completion"),
        (11, "mast_premature_completion"),
        (15, "mast_no_progress_repetition"),
        (16, "mast_no_progress_repetition"),
        (17, "mast_premature_completion"),
    ];
    assert_eq!(
        signals
            .iter()
            .map(|signal| (signal.evidence_seq.0, signal.code.as_str()))
            .collect::<Vec<_>>(),
        expected,
    );
    assert_eq!(signals, replay(&probe(), &failures));
    for signal in signals {
        assert_eq!(
            signal.trigger_key,
            canonical_json_digest(&json!([
                work,
                signal.evidence_seq.0.to_string(),
                signal.code
            ])),
        );
    }

    let mut progress = state_hash.clone();
    progress["progress"] = json!(true);
    let normal = [
        committed(1, "stepFailed", failure.clone()),
        committed(2, "stepFailed", failure.clone()),
        committed(3, "stepSucceeded", failure.clone()),
        committed(4, "stepFailed", failure),
        committed(5, "handoff", handoff),
        committed(6, "verificationPassed", verification),
        committed(7, "completionClaim", completion(1, 0, 0)),
        committed(8, "workObserved", state_hash.clone()),
        committed(9, "stepObserved", state_hash.clone()),
        committed(10, "workObserved", progress),
        committed(11, "workObserved", state_hash),
    ];
    assert!(replay(&probe(), &normal).is_empty());
    assert_eq!(provider.state().call_count() - calls_before, 0);
}
