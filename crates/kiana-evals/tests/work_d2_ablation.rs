use std::collections::BTreeSet;

use kiana_ai::types::{Usage, UsageCost};
use kiana_evals::work_d2_ablation::{
    AblationArm, AblationReport, AblationSuite, ArmTrialObservation, BillableCall,
    EffectiveThinking, EndpointPricing, EndpointSnapshot, MeasurementSource, PairedTaskSpec,
    PhysicalEndpointId, PromotionDecision, PromotionScope, PromotionThresholds, RateCounts,
    RealSessionFixture, SharedResourceLimits, TaskCategory, build_ablation_report,
    evaluate_promotion, preregistration_digest, run_ablation_trial_on_real_session,
};
use tokio_util::sync::CancellationToken;

fn suite(task_count: usize, measured: bool) -> AblationSuite {
    AblationSuite::new(
        EndpointSnapshot {
            endpoint_id: PhysicalEndpointId("DeepSeek".into()),
            model_id: "eval-model".into(),
            thinking: EffectiveThinking::Off,
            pricing: EndpointPricing {
                input_per_million_usd: 1.0,
                cached_input_per_million_usd: 0.25,
                output_per_million_usd: 2.0,
                thinking_per_million_usd: 4.0,
            },
            empirically_measured: measured,
        },
        SharedResourceLimits {
            tools: BTreeSet::new(),
            permission_profile: "read-only".into(),
            independent_verifier_digest: "a".repeat(64),
            max_tokens: 10_000,
            max_cost_usd: 10.0,
            max_wall_clock_ms: 10_000,
            max_concurrency: 2,
        },
        (0..task_count)
            .map(|index| PairedTaskSpec {
                task_id: format!("task-{index:02}"),
                initial_snapshot_digest: format!("{index:064x}"),
                mutation_schedule_digest: "b".repeat(64),
                category: TaskCategory::ALL[index % TaskCategory::ALL.len()],
                delegatable_subset: index % 2 == 1,
                seeds: vec![7, 42, u64::MAX],
            })
            .collect(),
    )
}

fn thresholds() -> PromotionThresholds {
    PromotionThresholds {
        scope: PromotionScope::FullSuite,
        min_independent_acceptance: 0.9,
        min_pass_at_k_all: 0.9,
        min_cost_gain: 0.2,
        min_latency_gain: 0.2,
        max_false_completion: 0.0,
        max_false_acceptance: 0.0,
        max_false_invalidation: 0.0,
        min_stale_intercept: 0.9,
    }
}

fn observations(suite: &AblationSuite) -> Vec<ArmTrialObservation> {
    let snapshot = suite.endpoint.digest().unwrap();
    let mut observations = Vec::new();
    for task in &suite.tasks {
        for &seed in &task.seeds {
            for arm in AblationArm::ALL {
                let baseline = arm == AblationArm::O0mC1;
                observations.push(ArmTrialObservation {
                    arm,
                    key: task.pairing_key(&suite.endpoint.endpoint_id, seed),
                    limits: suite.limits.clone(),
                    endpoint_snapshot_digest: snapshot.clone(),
                    source: MeasurementSource::Empirical,
                    independent_verification_receipt_digest: Some("c".repeat(64)),
                    cached_input_tokens: Some(10),
                    uncached_input_tokens: 70,
                    thinking_tokens: 5,
                    output_tokens: 15,
                    total_tokens: 100,
                    actual_cost_usd: if baseline { 1.0 } else { 0.5 },
                    wall_clock_ms: if baseline { 100 } else { 60 },
                    peak_concurrency: if arm.uses_adaptive_routing() { 2 } else { 1 },
                    claimed_complete: true,
                    independent_accepted: true,
                    erroneously_accepted: false,
                    stale_evidence_intercepts: 1,
                    stale_evidence_opportunities: 1,
                    unrelated_change_false_invalidations: 0,
                    unrelated_change_events: 1,
                    delegatable_subset: task.delegatable_subset,
                });
            }
        }
    }
    observations
}

#[tokio::test(flavor = "current_thread")]
async fn work_d2_four_arms_run_through_real_session_path_with_complete_pairing() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut suite = suite(1, false);
            suite.k = 1;
            suite.tasks[0].delegatable_subset = true;
            suite.tasks[0].seeds = vec![42];
            let key = suite.tasks[0].pairing_key(&suite.endpoint.endpoint_id, 42);
            let workspace = tempfile::tempdir().unwrap();
            let agent_dir = tempfile::tempdir().unwrap();
            let cancel = CancellationToken::new();
            let mut trials = Vec::new();
            // 覆盖四臂实际 WP-D2 编译策略（C1/C2/C3）与 WP-D1 O1 路由及会话传输配对。
            for arm in AblationArm::ALL {
                let trial = run_ablation_trial_on_real_session(
                    &suite,
                    arm,
                    &key,
                    RealSessionFixture {
                        workspace: workspace.path(),
                        agent_dir: agent_dir.path(),
                        prompt: "Return the fixture answer.",
                        scripted_reply: "COMPLETE\nfixture answer",
                        expected_answer: "COMPLETE\nfixture answer",
                    },
                    &cancel,
                )
                .await
                .unwrap();
                assert_eq!(trial.provider_calls, 1);
                assert_eq!(trial.answer, "COMPLETE\nfixture answer");
                assert_eq!(trial.observation.arm, arm);
                assert_eq!(trial.compiled_strategy, arm.strategy());
                if arm.uses_adaptive_routing() {
                    assert!(matches!(
                        trial.routing_topology,
                        kiana_session::work_d1::Topology::PmWorkers { .. }
                    ));
                } else {
                    assert_eq!(
                        trial.routing_topology,
                        kiana_session::work_d1::Topology::SingleAgent
                    );
                }
                assert!(trial.observation.independent_accepted);
                assert!(trial.observation.total_tokens > 0);
                assert_eq!(trial.observation.source, MeasurementSource::Faux);
                trials.push(trial.observation);
            }
            let report = build_ablation_report(suite, thresholds(), None, trials);
            assert!(report.incomplete_pairs.is_empty());
            assert!(!report.suite_ineligibility_reasons.is_empty());
            assert!(
                report
                    .metrics
                    .values()
                    .all(|metrics| metrics.full.pass_at_k_all == 1.0)
            );
            assert!(
                report
                    .decisions
                    .values()
                    .all(|decision| matches!(decision, PromotionDecision::KeepBaseline { .. }))
            );
        })
        .await;
}

#[test]
fn work_d2_metrics_compute_pass_pow_k_false_completion_false_accept_and_unknown_cache() {
    let suite = suite(2, false);
    let mut trials = observations(&suite);
    let candidate = AblationArm::O0mC2ReFold;
    let trial = trials
        .iter_mut()
        .find(|trial| trial.arm == candidate && trial.delegatable_subset)
        .unwrap();
    trial.independent_accepted = false;
    trial.erroneously_accepted = true;
    let usage = |cost| Usage {
        input: 23,
        output: 5,
        cache_read: 2,
        cache_write: 1,
        reasoning: Some(1),
        total_tokens: 31,
        cost: UsageCost {
            total: cost,
            ..Default::default()
        },
        ..Default::default()
    };
    trial
        .record_billable_calls(
            &[BillableCall {
                usage: &usage(0.125),
                cached_input_reported: true,
            }],
            &[BillableCall {
                usage: &usage(0.25),
                cached_input_reported: false,
            }],
            &[BillableCall {
                usage: &usage(0.125),
                cached_input_reported: true,
            }],
        )
        .unwrap();
    assert_eq!(trial.actual_cost_usd, 0.5);
    assert_eq!(trial.thinking_tokens, 3);
    assert_eq!(trial.uncached_input_tokens, 72);
    assert_eq!(trial.output_tokens, 12);
    assert_eq!(trial.total_tokens, 93);
    assert_eq!(trial.cached_input_tokens, None);
    trial.stale_evidence_intercepts = 0;
    trial.unrelated_change_false_invalidations = 1;
    let report = build_ablation_report(suite, thresholds(), None, trials);
    assert!(report.incomplete_pairs.is_empty());
    let candidate = &report.metrics[&candidate];
    assert_eq!(
        candidate.full.independent_acceptance,
        RateCounts {
            numerator: 5,
            denominator: 6
        }
    );
    assert_eq!(candidate.full.independent_acceptance_rate, 5.0 / 6.0);
    assert_eq!(candidate.full.pass_at_k_all, 0.5);
    assert_eq!(candidate.full.actual_cost_usd, 3.0);
    assert_eq!(candidate.full.cost_per_passed_task_usd, Some(0.6));
    assert_eq!(candidate.full.false_completion_rate, Some(1.0 / 6.0));
    assert_eq!(candidate.full.false_acceptance_rate, Some(1.0 / 6.0));
    assert_eq!(candidate.full.stale_intercept_rate, Some(5.0 / 6.0));
    assert_eq!(candidate.full.false_invalidation_rate, Some(1.0 / 6.0));
    assert_eq!(candidate.full.cached_input_tokens, None);
    assert_eq!(candidate.full.cache_hit_ratio, None);
    assert_eq!(candidate.full.unknown_cache_trials, 1);
    assert_eq!(candidate.delegatable_subset.pass_at_k_all, 0.0);
    assert_eq!(
        candidate.delegatable_subset.false_completion_rate,
        Some(1.0 / 3.0)
    );
    assert_eq!(
        report.metrics[&AblationArm::O0mC1].full.cache_hit_ratio,
        Some(0.125)
    );

    let full = &report.comparisons[0].uncertainty.full;
    assert_eq!(full.paired_tasks, 2);
    assert_eq!(full.mean_trial_cost_delta_usd.unwrap().estimate, -0.5);
    assert_eq!(
        full.independent_acceptance_delta.unwrap().estimate,
        -1.0 / 6.0
    );
    assert_eq!(full.pass_at_k_all_delta.unwrap().estimate, -0.5);
    assert!(
        report.comparisons[0]
            .uncertainty
            .delegatable_subset
            .pass_at_k_all_delta
            .is_none()
    );
}

fn assert_kept(decision: PromotionDecision, expected: &str) {
    let PromotionDecision::KeepBaseline { reasons } = decision else {
        panic!("Unexpected promotion: {decision:?}");
    };
    assert!(
        reasons.iter().any(|reason| reason.contains(expected)),
        "{reasons:?}"
    );
}

#[test]
fn work_d2_promotion_gate_blocks_on_missing_evidence_unmeasured_endpoint_or_risk_breach() {
    let fixture_suite = suite(20, true);
    let thresholds = thresholds();
    let frozen = preregistration_digest(&fixture_suite, &thresholds).unwrap();
    let trials = observations(&fixture_suite);
    let arm = AblationArm::O0mC2ReFold;
    let evaluate = |suite: &AblationSuite,
                    thresholds: &PromotionThresholds,
                    digest: Option<&str>,
                    trials: &[ArmTrialObservation]| {
        evaluate_promotion(suite, thresholds, digest, trials, arm)
    };
    assert!(matches!(
        evaluate(&fixture_suite, &thresholds, Some(&frozen), trials.as_slice()),
        PromotionDecision::Promote { candidate_arm, .. } if candidate_arm == arm
    ));
    assert_kept(
        evaluate(&fixture_suite, &thresholds, None, &trials),
        "registration digest",
    );
    let mut changed = thresholds.clone();
    changed.scope = PromotionScope::DelegatableSubset;
    assert_kept(
        evaluate(&fixture_suite, &changed, Some(&frozen), &trials),
        "registration digest",
    );
    let unmeasured = suite(20, false);
    let frozen_unmeasured = preregistration_digest(&unmeasured, &thresholds).unwrap();
    assert_kept(
        evaluate(
            &unmeasured,
            &thresholds,
            Some(&frozen_unmeasured),
            &observations(&unmeasured),
        ),
        "no empirical measurement",
    );
    let small = suite(8, true);
    let frozen_small = preregistration_digest(&small, &thresholds).unwrap();
    assert_kept(
        evaluate(
            &small,
            &thresholds,
            Some(&frozen_small),
            &observations(&small),
        ),
        "20 to 30 tasks",
    );

    let index = trials.iter().position(|trial| trial.arm == arm).unwrap();
    let mut bad = trials.clone();
    bad[index].source = MeasurementSource::Faux;
    assert_kept(
        evaluate(&fixture_suite, &thresholds, Some(&frozen), &bad),
        "verification evidence",
    );
    bad.clone_from(&trials);
    bad[index].independent_verification_receipt_digest = None;
    assert_kept(
        evaluate(&fixture_suite, &thresholds, Some(&frozen), &bad),
        "verification evidence",
    );
    bad.clone_from(&trials);
    bad[index].cached_input_tokens = None;
    assert_kept(
        evaluate(&fixture_suite, &thresholds, Some(&frozen), &bad),
        "Missing cache",
    );
    bad.clone_from(&trials);
    bad[index].unrelated_change_false_invalidations = 1;
    bad[index].independent_accepted = false;
    bad[index].erroneously_accepted = true;
    let decision = evaluate(&fixture_suite, &thresholds, Some(&frozen), &bad);
    assert_kept(decision.clone(), "False completion");
    assert_kept(decision.clone(), "False acceptance");
    assert_kept(decision, "False invalidation");

    bad.clone_from(&trials);
    bad[index].limits.max_tokens += 1;
    bad[index + 1].key.mutation_schedule_digest = "d".repeat(64);
    bad.push(trials[index + 2].clone());
    let report = build_ablation_report(
        fixture_suite.clone(),
        thresholds.clone(),
        Some(frozen.clone()),
        bad,
    );
    for reason in [
        "Resource limits mismatch",
        "Missing trial",
        "Unexpected pairing key",
        "Duplicate trial",
    ] {
        assert!(
            report
                .incomplete_pairs
                .iter()
                .any(|pair| pair.reason == reason),
            "{reason}"
        );
    }
    assert_kept(report.decisions[&arm].clone(), "pairing is incomplete");

    let mut slow = trials;
    for trial in slow.iter_mut().filter(|trial| trial.arm == arm) {
        trial.actual_cost_usd = 1.0;
        trial.wall_clock_ms = 101;
        trial.independent_accepted = false;
        trial.stale_evidence_intercepts = 0;
    }
    let decision = evaluate(&fixture_suite, &thresholds, Some(&frozen), &slow);
    for reason in [
        "Cost gain",
        "Latency gain",
        "Independent acceptance",
        "Pass^k",
        "Stale intercept",
    ] {
        assert_kept(decision.clone(), reason);
    }
}

#[test]
fn work_d2_report_canonical_json_is_byte_stable_and_recomputable() {
    let mut suite = suite(20, true);
    let thresholds = thresholds();
    let mut trials = observations(&suite);
    let frozen = preregistration_digest(&suite, &thresholds).unwrap();
    let report = build_ablation_report(
        suite.clone(),
        thresholds.clone(),
        Some(frozen.clone()),
        trials.clone(),
    );
    let canonical = report.canonical_json().unwrap();
    let names = ["O0m+C1", "O0m+C2_ReFold", "O0m+C3_SCH", "O1_Adaptive+C2"];
    for (arm, name) in AblationArm::ALL.into_iter().zip(names) {
        assert_eq!(serde_json::to_value(arm).unwrap(), name);
        assert!(canonical.contains(&format!("\"{name}\"")));
    }
    suite.tasks.reverse();
    for task in &mut suite.tasks {
        task.seeds.reverse();
    }
    trials.reverse();
    assert_eq!(preregistration_digest(&suite, &thresholds).unwrap(), frozen);
    let shuffled = build_ablation_report(suite, thresholds, Some(frozen), trials);
    assert_eq!(shuffled.canonical_json().unwrap(), canonical);

    let decoded: AblationReport =
        serde_json::from_value(kiana_json::parse(&canonical).unwrap()).unwrap();
    assert_eq!(decoded, report);
    assert!(
        decoded
            .observations
            .iter()
            .any(|trial| trial.key.seed == u64::MAX)
    );
    let recomputed = build_ablation_report(
        decoded.suite,
        decoded.thresholds,
        decoded.registered_digest,
        decoded.observations,
    );
    assert_eq!(recomputed.canonical_json().unwrap(), canonical);
}
