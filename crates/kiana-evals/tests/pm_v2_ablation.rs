use std::collections::BTreeMap;
use std::fs;

use kiana_evals::pm_v2_ablation::{
    PmV2AblationProfile, PmV2PairedTaskOutcomes, PmV2RunMetrics, compare_pm_v2_profiles,
    passes_promotion_gate,
};
use kiana_evals::work_pm_v2::peek::{
    MAX_PEEK_BYTES, MAX_PEEK_SOURCE_LINES, PeekError, PeekTurn, VerifyPeekReceipt,
};
use kiana_evals::work_pm_v2::workbench_clm::{
    AttestationError, LockedFact, SubtaskState, WorkbenchError, ZoneAInput, ZoneBBudget, ZoneBItem,
};
use kiana_evals::work_pm_v2::{PmRole, PmV2FeatureGate, WorkbenchClm};
use kiana_session::subagent::CanonicalToolId;
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::{ClauseId, ConfirmationRef, Digest, WorkRevision, WorkUid};

use PmV2AblationProfile::{
    BaselineLegacy, M0CacheHysteresisThinking, M1WorkbenchClm, M2aMemoAgent,
    M2bConformalDecisionGate, M2cSubPmContract, M3AlwaysOnSkillCard,
};

const LADDER: [(&str, PmV2AblationProfile, PmV2FeatureGate); 7] = [
    ("baseline_legacy", BaselineLegacy, PmV2FeatureGate::Off),
    (
        "m0_cache_hysteresis_thinking",
        M0CacheHysteresisThinking,
        PmV2FeatureGate::M0Only,
    ),
    (
        "m1_workbench_clm",
        M1WorkbenchClm,
        PmV2FeatureGate::M1WorkbenchClm,
    ),
    ("m2a_memo_agent", M2aMemoAgent, PmV2FeatureGate::M2aMemo),
    (
        "m2b_conformal_decision_gate",
        M2bConformalDecisionGate,
        PmV2FeatureGate::M2bConformalGate,
    ),
    (
        "m2c_sub_pm_contract",
        M2cSubPmContract,
        PmV2FeatureGate::M2cSubPm,
    ),
    (
        "m3_always_on_skill_card",
        M3AlwaysOnSkillCard,
        PmV2FeatureGate::M3AlwaysOnSkillCard,
    ),
];

#[test]
fn configuration_selects_the_session_feature_gate_and_roles() {
    for (stage, (setting, expected, gate)) in LADDER.into_iter().enumerate() {
        let config = serde_json::json!(setting);
        let profile = serde_json::from_value::<PmV2AblationProfile>(config.clone()).unwrap();
        assert_eq!(profile, expected);
        assert_eq!(serde_json::to_value(profile).unwrap(), config);
        assert_eq!(profile.feature_gate(), gate);
        assert_eq!(gate.m0_enabled(), stage >= 1);
        assert_eq!(gate.workbench_enabled(), stage >= 2);
        assert_eq!(gate.memo_enabled(), stage >= 3);
        assert_eq!(gate.decision_gate_enabled(), stage >= 4);
        assert_eq!(gate.sub_pm_enabled(), stage >= 5);
        assert_eq!(gate.always_on_skill_card_enabled(), stage >= 6);
        assert_eq!(gate.role_definition(PmRole::SubPm).is_some(), stage >= 5);

        for (role, name, tool) in [
            (PmRole::MasterPm, "master-pm", "peek_source"),
            (PmRole::Scout, "scout", "grep"),
            (PmRole::Builder, "builder", "apply_patch"),
            (PmRole::Verifier, "verifier", "record_verdict"),
        ] {
            let definition = gate.role_definition(role);
            assert_eq!(definition.is_some(), stage >= 2);
            if let Some(definition) = definition {
                assert_eq!(definition.name, name);
                assert!(definition.allows_tool(&CanonicalToolId::parse(tool), tool));
            }
        }
    }
    assert!(serde_json::from_str::<PmV2AblationProfile>(r#""m2_unknown""#).is_err());
}

#[test]
fn m1_keeps_zone_a_bytes_and_hash_stable_during_zone_b_updates() {
    let must_not = "不得修改公开接口。\n```\nKeep callers compatible.";
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef("fixture-confirmation".to_owned()),
        edit: IntentEdit::Add {
            clause: VersionedClause::MustNot {
                id: ClauseId("compatibility".to_owned()),
                text: must_not.to_owned(),
            },
        },
    })
    .unwrap();
    let decision = Digest::from_bytes(b"decision");
    let mut workbench = WorkbenchClm::freeze(
        ZoneAInput {
            work: &WorkUid("pm-v2-ablation".to_owned()),
            objective: "Verify the ablation contract",
            goal: &goal,
            hard_constraints: &["Preserve public entry points".to_owned()],
            locked_facts: &BTreeMap::from([(
                "baseline".to_owned(),
                LockedFact {
                    statement: "Baseline fixture completed".to_owned(),
                    receipt: Digest::from_bytes(b"baseline receipt"),
                },
            )]),
            decision_hashes: &BTreeMap::from([("scope".to_owned(), decision.clone())]),
        },
        ZoneBBudget::default(),
    )
    .unwrap();
    let revision = WorkRevision(1);
    for profile in [BaselineLegacy, M0CacheHysteresisThinking] {
        assert!(matches!(
            workbench.compile(revision, profile.feature_gate()),
            Err(WorkbenchError::ModeDisabled)
        ));
    }

    let m1 = M1WorkbenchClm.feature_gate();
    let before = workbench.compile(revision, m1).unwrap();
    let frozen = workbench.zone_a().to_owned();
    assert!(frozen.contains("Verify the ablation contract"));
    assert!(frozen.contains("Preserve public entry points"));
    assert!(frozen.contains(must_not));
    assert!(frozen.contains("Baseline fixture completed"));
    assert!(frozen.contains(decision.as_str()));
    assert!(before.markdown().starts_with(&frozen));
    assert_eq!(
        before.attestation().zone_a_hash,
        Digest::from_bytes(frozen.as_bytes())
    );

    assert!(workbench.upsert_item(
        "eval-check",
        ZoneBItem::Subtask {
            state: SubtaskState::Running,
            summary: "Inspect the promotion evidence".to_owned(),
        },
    ));
    let after = workbench.compile(revision, m1).unwrap();
    assert_eq!(workbench.zone_a(), frozen);
    assert!(after.markdown().starts_with(&frozen));
    assert!(after.markdown()[frozen.len()..].contains("Inspect the promotion evidence"));
    assert_eq!(before.attestation(), after.attestation());
    assert!(
        workbench
            .verify_attestation(after.attestation(), revision, m1)
            .is_ok()
    );
    assert_eq!(
        workbench.verify_attestation(after.attestation(), WorkRevision(2), m1),
        Err(AttestationError::LedgerRevision)
    );
}

#[test]
fn m1_coordinator_uses_bounded_source_and_artifact_peeks() {
    let coordinator = M1WorkbenchClm
        .feature_gate()
        .role_definition(PmRole::MasterPm)
        .unwrap();
    for tool in ["peek_source", "peek_artifact"] {
        assert!(coordinator.allows_tool(&CanonicalToolId::parse(tool), tool));
    }

    let workspace = tempfile::tempdir().unwrap();
    let line_count = MAX_PEEK_SOURCE_LINES + 1;
    let source = "fact\n".repeat(line_count);
    let artifact = vec![b'a'; MAX_PEEK_BYTES + 1];
    fs::write(workspace.path().join("source.txt"), source).unwrap();
    fs::write(workspace.path().join("artifact.txt"), artifact).unwrap();

    let mut turn = PeekTurn::new(workspace.path()).unwrap();
    let source = turn.peek_source("source.txt", 1, line_count).unwrap();
    assert_eq!(source.text.lines().count(), MAX_PEEK_SOURCE_LINES);
    assert!(source.truncated);
    let segment = turn
        .peek_artifact("evidence", "artifact.txt", 0, MAX_PEEK_BYTES + 1)
        .unwrap();
    assert_eq!(segment.bytes.len(), MAX_PEEK_BYTES);
    assert!(segment.truncated);
    assert!(segment.receipt.verify(&segment.bytes));
    assert!(matches!(
        turn.peek_source("source.txt", 1, 1),
        Err(PeekError::TurnLimitReached)
    ));
}

fn run(
    profile: PmV2AblationProfile,
    prompt_tokens: u64,
    cached_prompt_tokens: u64,
    output_tokens: u64,
    task_passed: bool,
    wall_ms: u64,
) -> PmV2RunMetrics {
    PmV2RunMetrics {
        profile,
        task_id: None,
        prompt_tokens,
        cached_prompt_tokens,
        output_tokens,
        task_passed,
        wall_ms,
        workbench_zone_a_stable: profile.feature_gate().workbench_enabled(),
        routing_decisions: 0,
        wrong_switch_count: 0,
        abstain_count: 0,
        skill_card_poisoning_blocked_count: 0,
        skill_card_poisoning_admitted_count: 0,
    }
}

#[test]
fn comparison_uses_weighted_cache_hits_and_emits_order_independent_json() {
    let baseline = [
        run(BaselineLegacy, 32, 0, 32, true, 80),
        run(BaselineLegacy, 96, 32, 32, false, 120),
    ];
    let candidate = [
        run(M1WorkbenchClm, 32, 8, 16, true, 40),
        run(M1WorkbenchClm, 64, 64, 32, true, 60),
    ];

    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(report.cache_hit_delta, Some(0.5));
    assert_eq!(report.pass_rate_delta, Some(0.5));
    assert_eq!(report.token_savings_ratio, Some(0.25));
    let json = report.canonical_json().unwrap();
    assert_eq!(
        json,
        concat!(
            r#"{"baseline":{"profile":"baseline_legacy","runs":2,"cache_hit_rate":0.25,"#,
            r#""pass_rate":0.5,"mean_total_tokens":96,"mean_wall_ms":100,"workbench_zone_a_stable":null,"#,
            r#""routing_decisions":"0","wrong_switch_count":"0","wrong_switch_rate":null,"#,
            r#""abstain_count":"0","abstain_rate":null,"skill_card_poisoning_blocked_count":"0","#,
            r#""skill_card_poisoning_admitted_count":"0"},"#,
            r#""candidate":{"profile":"m1_workbench_clm","runs":2,"cache_hit_rate":0.75,"#,
            r#""pass_rate":1,"mean_total_tokens":72,"mean_wall_ms":50,"workbench_zone_a_stable":true,"#,
            r#""routing_decisions":"0","wrong_switch_count":"0","wrong_switch_rate":null,"#,
            r#""abstain_count":"0","abstain_rate":null,"skill_card_poisoning_blocked_count":"0","#,
            r#""skill_card_poisoning_admitted_count":"0"},"#,
            r#""cache_hit_delta":0.5,"pass_rate_delta":0.5,"token_savings_ratio":0.25,"#,
            r#""paired_task_outcomes":null}"#,
        )
    );
    let mut baseline = baseline;
    let mut candidate = candidate;
    baseline.reverse();
    candidate.reverse();
    assert_eq!(
        compare_pm_v2_profiles(&baseline, &candidate)
            .canonical_json()
            .unwrap(),
        json
    );
}

fn task_runs(profile: PmV2AblationProfile, outcomes: &[bool]) -> Vec<PmV2RunMetrics> {
    outcomes
        .iter()
        .enumerate()
        .map(|(index, &passed)| {
            let mut run = run(profile, 32, 16, 8, passed, 1);
            run.task_id = Some(format!("holdout-{index}"));
            if profile.feature_gate().decision_gate_enabled() {
                run.routing_decisions = 100;
            }
            run
        })
        .collect()
}

#[test]
fn each_adjacent_stage_can_be_promoted_with_paired_multi_task_net_benefit() {
    for window in LADDER.windows(2) {
        let (_, previous, _) = window[0];
        let (_, next, _) = window[1];
        let baseline = task_runs(previous, &[false, false, true, true]);
        let mut candidate = task_runs(next, &[true, true, false, true]);
        let report = compare_pm_v2_profiles(&baseline, &candidate);
        assert_eq!(
            report.paired_task_outcomes,
            Some(PmV2PairedTaskOutcomes {
                improved: 2,
                regressed: 1,
                unchanged: 1,
            })
        );
        assert_eq!(report.pass_rate_delta, Some(0.25));
        assert!(passes_promotion_gate(&report), "{previous:?} → {next:?}");

        candidate.reverse();
        assert_eq!(report, compare_pm_v2_profiles(&baseline, &candidate));
    }
}

#[test]
fn routing_gate_uses_weighted_rates_and_rejects_any_value_above_one_percent() {
    let baseline = task_runs(M2aMemoAgent, &[false, false]);
    let mut candidate = task_runs(M2bConformalDecisionGate, &[true, true]);
    candidate[0].routing_decisions = 10;
    candidate[0].wrong_switch_count = 1;
    candidate[0].abstain_count = 4;
    candidate[1].routing_decisions = 90;
    candidate[1].abstain_count = 36;

    let report = compare_pm_v2_profiles(&baseline, &candidate);
    let metrics = report.candidate.as_ref().unwrap();
    assert_eq!(metrics.routing_decisions, 100);
    assert_eq!(metrics.wrong_switch_count, 1);
    assert_eq!(metrics.wrong_switch_rate, Some(0.01));
    assert_eq!(metrics.abstain_count, 40);
    assert_eq!(metrics.abstain_rate, Some(0.4));
    assert!(passes_promotion_gate(&report));

    candidate[0].wrong_switch_count = 2;
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(
        report.candidate.as_ref().unwrap().wrong_switch_rate,
        Some(0.02)
    );
    assert!(!passes_promotion_gate(&report));

    candidate[0].routing_decisions = 10_000_000_000_000_000_000;
    candidate[0].wrong_switch_count = 100_000_000_000_000_001;
    candidate[1].routing_decisions = 0;
    candidate[1].abstain_count = 0;
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(
        report.candidate.as_ref().unwrap().wrong_switch_rate,
        Some(0.01)
    );
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn routing_gate_rejects_missing_or_inconsistent_decisions() {
    let baseline = task_runs(M2bConformalDecisionGate, &[false, false]);
    let mut candidate = task_runs(M2cSubPmContract, &[true, true]);
    for run in &mut candidate {
        run.routing_decisions = 0;
    }
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(report.candidate.as_ref().unwrap().wrong_switch_rate, None);
    assert_eq!(report.candidate.as_ref().unwrap().abstain_rate, None);
    assert!(!passes_promotion_gate(&report));

    candidate[0].routing_decisions = 5;
    candidate[0].wrong_switch_count = 1;
    candidate[0].abstain_count = 5;
    candidate[1].routing_decisions = 100;
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(report.candidate.as_ref().unwrap().wrong_switch_rate, None);
    assert_eq!(report.candidate.as_ref().unwrap().abstain_rate, None);
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn skill_card_reports_blocked_poisoning_and_rejects_admitted_poisoning() {
    let baseline = task_runs(M2cSubPmContract, &[false, false]);
    let mut candidate = task_runs(M3AlwaysOnSkillCard, &[true, true]);
    candidate[0].skill_card_poisoning_blocked_count = u64::MAX;
    candidate[1].skill_card_poisoning_blocked_count = 2;
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(
        report
            .candidate
            .as_ref()
            .unwrap()
            .skill_card_poisoning_blocked_count,
        u128::from(u64::MAX) + 2
    );
    assert!(
        report
            .canonical_json()
            .unwrap()
            .contains(r#""skill_card_poisoning_blocked_count":"18446744073709551617""#)
    );
    assert!(passes_promotion_gate(&report));

    candidate[1].skill_card_poisoning_admitted_count = 1;
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(
        report
            .candidate
            .as_ref()
            .unwrap()
            .skill_card_poisoning_admitted_count,
        1
    );
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn promotion_rejects_single_task_ties_and_nonadjacent_stages() {
    let baseline = task_runs(M2cSubPmContract, &[false, false, true, true]);
    let candidate = task_runs(M3AlwaysOnSkillCard, &[true, true, false, false]);
    let report = compare_pm_v2_profiles(&baseline, &candidate);
    assert_eq!(report.paired_task_outcomes.as_ref().unwrap().regressed, 2);
    assert!(!passes_promotion_gate(&report));
    let report = compare_pm_v2_profiles(&baseline[..1], &candidate[..1]);
    assert_eq!(report.paired_task_outcomes.as_ref().unwrap().improved, 1);
    assert!(!passes_promotion_gate(&report));

    let skipped = task_runs(M2bConformalDecisionGate, &[false, false]);
    let report = compare_pm_v2_profiles(&skipped, &candidate[..2]);
    assert_eq!(report.paired_task_outcomes.as_ref().unwrap().improved, 2);
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn promotion_rejects_duplicate_unmatched_and_missing_task_ids() {
    let baseline = task_runs(M2cSubPmContract, &[false, false]);
    let candidate = task_runs(M3AlwaysOnSkillCard, &[true, true]);
    for replacement in [Some(" holdout-0 "), Some("other-holdout"), Some(" "), None] {
        let mut changed = candidate.clone();
        changed[1].task_id = replacement.map(str::to_owned);
        let report = compare_pm_v2_profiles(&baseline, &changed);
        assert!(report.paired_task_outcomes.is_none());
        assert!(!passes_promotion_gate(&report));
    }
    let mut duplicate_baseline = baseline.clone();
    duplicate_baseline[1].task_id = baseline[0].task_id.clone();
    let report = compare_pm_v2_profiles(&duplicate_baseline, &candidate);
    assert!(report.paired_task_outcomes.is_none());
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn old_run_json_still_loads_for_descriptive_comparison() {
    let old_run = r#"{
        "profile": "m1_workbench_clm",
        "prompt_tokens": 32,
        "cached_prompt_tokens": 16,
        "output_tokens": 8,
        "task_passed": true,
        "wall_ms": 1,
        "workbench_zone_a_stable": true
    }"#;
    let observed: PmV2RunMetrics = serde_json::from_str(old_run).unwrap();
    assert_eq!(observed, run(M1WorkbenchClm, 32, 16, 8, true, 1));
    let report = compare_pm_v2_profiles(&[], &[observed]);
    assert_eq!(report.candidate.as_ref().unwrap().cache_hit_rate, Some(0.5));
    assert!(!passes_promotion_gate(&report));
}

#[test]
fn comparison_handles_unavailable_and_unequal_samples() {
    let zero = run(BaselineLegacy, 0, 0, 0, false, 0);
    let malformed = run(M0CacheHysteresisThinking, 16, 17, 16, true, 1);
    let report = compare_pm_v2_profiles(
        std::slice::from_ref(&zero),
        std::slice::from_ref(&malformed),
    );
    assert_eq!(report.baseline.unwrap().cache_hit_rate, None);
    assert_eq!(report.candidate.unwrap().cache_hit_rate, None);
    assert_eq!(report.cache_hit_delta, None);
    assert_eq!(report.pass_rate_delta, Some(1.0));
    assert_eq!(report.token_savings_ratio, None);

    let report = compare_pm_v2_profiles(&[zero, malformed], &[]);
    assert!(report.baseline.is_none());
    assert!(report.candidate.is_none());
    assert_eq!(report.pass_rate_delta, None);

    let baseline = run(BaselineLegacy, 24, 0, 8, true, 1);
    let stable = run(M1WorkbenchClm, 24, 8, 8, true, 1);
    let mut unstable = run(M1WorkbenchClm, 24, 16, 8, true, 1);
    unstable.workbench_zone_a_stable = false;
    let report = compare_pm_v2_profiles(&[baseline], &[stable, unstable]);
    assert_eq!(report.token_savings_ratio, Some(0.0));
    assert_eq!(
        report.candidate.unwrap().workbench_zone_a_stable,
        Some(false)
    );
}
