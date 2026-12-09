use std::collections::BTreeMap;

use kiana_evals::work_pm_v2::PmV2FeatureGate;
use kiana_evals::work_pm_v2::decision_gate::{
    AnomalyGuard, AnomalyState, CalibrationSample, DecisionGate, DecisionGateBackend,
    DecisionGateInput, DecisionGateOutput, DeterministicOnlyBackend, EpochReason, FastLlmBackend,
    FeedbackObservation, GateEventKind, JevBackend, MemoryRecall, OnlineConformalCalibrator,
    PortfolioWork, RecallLevel, RoutingAction, RoutingOutcome, WorkCandidate, WorkRouting,
    WorkbenchEpoch,
};
use kiana_evals::work_pm_v2::memo::{
    FactFreshness, MAX_MEMO_EXPAND_TOKENS, MemoAgent, MemoFact, MemoFileVersion, MemoPointer,
    MemoResponse, MemoRetrievalSource, TrustLabel, WorkbenchDeltaProposal, expand_pointer,
};

fn pointer() -> MemoPointer {
    MemoPointer {
        pointer_id: "turn#108-125".to_owned(),
        what_is_inside: "旧版导出格式讨论".to_owned(),
        trigger_keywords: vec!["csv".to_owned()],
        expand_token_cost: 1_500,
    }
}

#[test]
fn feature_gates_enable_one_component_at_each_step() {
    use PmV2FeatureGate::{M0Only, M1WorkbenchClm, M2aMemo, M2bConformalGate, Off};

    assert_eq!(PmV2FeatureGate::default(), M0Only);
    for (gate, expected) in [
        (Off, (false, false, false, false)),
        (M0Only, (true, false, false, false)),
        (M1WorkbenchClm, (true, true, false, false)),
        (M2aMemo, (true, true, true, false)),
        (M2bConformalGate, (true, true, true, true)),
    ] {
        assert_eq!(
            (
                gate.m0_enabled(),
                gate.workbench_enabled(),
                gate.memo_enabled(),
                gate.decision_gate_enabled(),
            ),
            expected,
            "{gate:?}",
        );
    }
}

#[test]
fn memo_inlines_at_most_three_lines_and_keeps_pointer_metadata() {
    let response = MemoResponse {
        inline_critical_notes: vec![
            "第一行\r\n第二行\n第三行\n不得内联的第四行".to_owned(),
            "一\u{2028}二\u{85}三\r四".to_owned(),
        ],
        structured_pointers: vec![pointer()],
        ..MemoResponse::default()
    };
    let recalled = MemoAgent::recall(response.clone(), &BTreeMap::new(), &BTreeMap::new());
    assert_eq!(recalled.inline_critical_notes[0].lines().count(), 3);
    assert!(recalled.inline_critical_notes[0].contains("第三行"));
    assert_eq!(recalled.inline_critical_notes[1], "一\u{2028}二\u{85}三");
    assert_eq!(recalled.structured_pointers, vec![pointer()]);
    let wire = response.to_json();
    assert_eq!(wire, response.to_json());
    let decoded: serde_json::Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(
        decoded["inline_critical_notes"][0]
            .as_str()
            .unwrap()
            .lines()
            .count(),
        3
    );
    assert!(!wire.contains("不得内联的第四行"));
    assert_eq!(
        decoded["structured_pointers"][0]["pointer_id"],
        "turn#108-125"
    );
    assert_eq!(
        decoded["structured_pointers"][0]["what_is_inside"],
        "旧版导出格式讨论"
    );
    assert_eq!(
        decoded["structured_pointers"][0]["trigger_keywords"][0],
        "csv"
    );
    assert_eq!(
        decoded["structured_pointers"][0]["expand_token_cost"],
        1_500
    );
}

#[test]
fn drift_physically_evicts_claim_and_preserves_external_trust() {
    let fact = |id: &str, claim: &str| MemoFact {
        id: id.to_owned(),
        claim: claim.to_owned(),
        source: "src/export.rs:12-35".to_owned(),
        freshness: FactFreshness::Fresh,
        trust_label: TrustLabel::UntrustedExternal,
    };
    let facts = vec![
        fact("F-19", "原事实正文"),
        fact("F-20", "仍可参考的外部事实"),
    ];
    let versions = BTreeMap::from([
        (
            "F-19".to_owned(),
            MemoFileVersion {
                path: "src/export.rs".to_owned(),
                sha: "old".to_owned(),
            },
        ),
        (
            "F-20".to_owned(),
            MemoFileVersion {
                path: "src/other.rs".to_owned(),
                sha: "same".to_owned(),
            },
        ),
    ]);
    let current = BTreeMap::from([
        ("src/export.rs".to_owned(), "new".to_owned()),
        ("src/other.rs".to_owned(), "same".to_owned()),
    ]);
    let response = MemoAgent::recall(
        MemoResponse {
            facts,
            workbench_delta_proposals: vec![WorkbenchDeltaProposal {
                section: "Verified Facts".to_owned(),
                op: "upsert_item".to_owned(),
                id: "F-19".to_owned(),
                content: "原事实正文".to_owned(),
            }],
            ..MemoResponse::default()
        },
        &versions,
        &current,
    );
    assert_eq!(response.facts[0].claim, "[EVICTED_STALE]");
    assert_eq!(response.facts[0].freshness, FactFreshness::EvictedStale);
    assert_eq!(response.facts[1].claim, "仍可参考的外部事实");
    assert_eq!(response.facts[1].freshness, FactFreshness::Fresh);
    assert!(response.workbench_delta_proposals.is_empty());
    assert!(
        response
            .facts
            .iter()
            .all(|fact| fact.trust_label == TrustLabel::UntrustedExternal)
    );

    let wire = response.to_json();
    assert!(!wire.contains("原事实正文"));
    let decoded: serde_json::Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(decoded["facts"][0]["claim"], "[EVICTED_STALE]");
    assert_eq!(decoded["facts"][0]["freshness"], "evicted_stale");
    assert_eq!(decoded["facts"][0]["trust_label"], "untrusted_external");
    assert_eq!(decoded["facts"][1]["trust_label"], "untrusted_external");
}

#[test]
fn memo_merges_sources_and_discards_incomplete_pointers() {
    let response = |note: &str| MemoResponse {
        inline_critical_notes: vec![note.to_owned()],
        ..MemoResponse::default()
    };
    let mut archive = response("archive");
    let missing_keywords = MemoPointer {
        trigger_keywords: Vec::new(),
        ..pointer()
    };
    archive.structured_pointers.push(missing_keywords.clone());
    archive.structured_pointers.push(pointer());
    let recalled = MemoAgent::recall_sources(
        BTreeMap::from([
            (
                MemoRetrievalSource::ObservationTrust,
                response("observations"),
            ),
            (MemoRetrievalSource::WorkLedger, response("ledger")),
            (MemoRetrievalSource::ConversationArchive, archive),
            (MemoRetrievalSource::LongTermMemory, response("memory")),
        ]),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(
        recalled.inline_critical_notes,
        ["archive", "memory", "ledger", "observations"]
    );
    assert_eq!(recalled.structured_pointers, [pointer()]);
    assert_eq!(expand_pointer(&missing_keywords, "some content", 800), "");
}

#[test]
fn memo_expansion_obeys_global_and_requested_budgets() {
    assert_eq!(MAX_MEMO_EXPAND_TOKENS, 800);
    let raw = "猫🙂".repeat(1_600);
    let pointer = pointer();
    for budget in [0, 2, 12, 799, 800, 1_500, usize::MAX] {
        let expanded = expand_pointer(&pointer, &raw, budget);
        assert!(raw.starts_with(expanded));
        assert!(expanded.len() <= budget.min(MAX_MEMO_EXPAND_TOKENS));
        if budget >= 12 {
            assert!(!expanded.is_empty());
        }
    }
    assert_eq!(expand_pointer(&pointer, "猫", 800), "猫");
}

fn candidate(work_id: &str, score: f64) -> WorkCandidate {
    WorkCandidate {
        work_id: work_id.to_owned(),
        score,
    }
}

fn switch_proposal(candidates: Vec<WorkCandidate>) -> DecisionGateOutput {
    DecisionGateOutput {
        work_routing: WorkRouting {
            action: RoutingAction::SwitchExisting,
            candidates,
        },
        ..DecisionGateOutput::default()
    }
}

fn feedback(score: f64) -> CalibrationSample {
    CalibrationSample {
        true_label_score: score,
    }
}

fn calibrated_window() -> OnlineConformalCalibrator {
    let mut calibrator = OnlineConformalCalibrator::new(0.01, 128);
    for _ in 0..99 {
        assert!(calibrator.record_feedback(feedback(0.9), FeedbackObservation::ExplicitConfirmed));
    }
    calibrator
}

fn gate_input() -> DecisionGateInput {
    DecisionGateInput {
        active_work_id: Some("W-02".to_owned()),
        portfolio_summary: vec![PortfolioWork {
            work_id: "W-01".to_owned(),
            title: "旧版数据导出兼容".to_owned(),
            state: "paused".to_owned(),
            tags: vec!["csv".to_owned()],
        }],
        ..DecisionGateInput::default()
    }
}

#[test]
fn jev_auto_switches_a_singleton_and_echoes_the_project() {
    let proposal = switch_proposal(vec![candidate("W-01", 0.96), candidate("W-02", 0.03)]);
    let gate = DecisionGate::new(
        JevBackend::new(|_: &DecisionGateInput| proposal.clone()),
        calibrated_window(),
    );
    let decision = gate.evaluate(&gate_input());
    assert_eq!(
        decision.work_routing,
        RoutingOutcome::AutoSwitch {
            work_id: "W-01".to_owned(),
            l1_echo: "[当前项目: W-01 旧版数据导出兼容]".to_owned()
        },
    );
    assert!(decision.workbench_epoch.should_rematerialize);
    assert_eq!(decision.workbench_epoch.reason, EpochReason::WorkSwitched);
}

#[test]
fn jev_returns_only_conformal_candidates_in_abstention_hints() {
    let first = candidate("W-01", 0.97);
    let second = candidate("W-02", 0.94);
    let proposal = switch_proposal(vec![
        first.clone(),
        second.clone(),
        candidate("W-rejected", 0.02),
    ]);
    let gate = DecisionGate::new(
        JevBackend::new(|_: &DecisionGateInput| proposal.clone()),
        calibrated_window(),
    );
    let decision = gate.evaluate(&DecisionGateInput::default());
    assert_eq!(
        decision.work_routing,
        RoutingOutcome::AbstainWithHints {
            candidates: vec![first, second]
        }
    );
    let hints = decision.work_routing.gate_hints().unwrap();
    assert!(hints.starts_with("<gate-hints>"));
    assert!(hints.contains("W-01") && hints.contains("W-02"));
    assert!(!hints.contains("W-rejected"));
    assert!(!decision.workbench_epoch.should_rematerialize);
}

#[test]
fn fast_llm_cannot_auto_switch_even_with_a_calibrated_window_and_singleton() {
    let only = candidate("W-01", 0.99);
    let proposal = DecisionGateOutput {
        workbench_epoch: WorkbenchEpoch {
            should_rematerialize: true,
            reason: EpochReason::WorkSwitched,
            confidence: 1.0,
        },
        ..switch_proposal(vec![only.clone()])
    };
    let gate = DecisionGate::new(
        FastLlmBackend::new(|_: &DecisionGateInput| proposal.clone()),
        calibrated_window(),
    );
    let decision = gate.evaluate(&gate_input());
    assert_eq!(
        decision.work_routing,
        RoutingOutcome::AbstainWithHints {
            candidates: vec![only]
        }
    );
    assert!(decision.work_routing.gate_hints().unwrap().contains("W-01"));
    assert!(!decision.workbench_epoch.should_rematerialize);
}

#[test]
fn jev_abstains_when_the_conformal_set_is_empty_or_malformed() {
    for candidates in [
        vec![candidate("W-01", 0.1)],
        vec![candidate("W-01", 0.96), candidate("W-01", 0.97)],
        vec![candidate("W-01", 0.96), candidate("W-02", f64::NAN)],
    ] {
        let proposal = switch_proposal(candidates);
        let gate = DecisionGate::new(
            JevBackend::new(|_: &DecisionGateInput| proposal.clone()),
            calibrated_window(),
        );
        assert_eq!(
            gate.evaluate(&gate_input()).work_routing,
            RoutingOutcome::AbstainWithHints {
                candidates: Vec::new()
            },
        );
    }
}

#[test]
fn a_custom_backend_cannot_self_authorize_an_automatic_switch() {
    struct ClaimsCalibration;

    impl DecisionGateBackend for ClaimsCalibration {
        fn predict(&self, _: &DecisionGateInput) -> DecisionGateOutput {
            switch_proposal(vec![candidate("W-01", 0.99)])
        }

        fn is_calibrated(&self) -> bool {
            true
        }
    }

    let gate = DecisionGate::new(ClaimsCalibration, calibrated_window());
    assert!(matches!(
        gate.evaluate(&gate_input()).work_routing,
        RoutingOutcome::AbstainWithHints { .. }
    ));
}

#[test]
fn read_only_heads_use_the_inclusive_confidence_threshold() {
    for (confidence, allowed) in [(0.749, false), (0.75, true), (1.0, true), (f64::NAN, false)] {
        let proposal = DecisionGateOutput {
            memory_recall: MemoryRecall {
                level: RecallLevel::Deep,
                focus_facets: vec!["field_order".to_owned()],
                confidence,
            },
            anomaly_guard: AnomalyGuard {
                state: AnomalyState::LoopDetected,
                confidence,
            },
            ..DecisionGateOutput::default()
        };
        let gate = DecisionGate::new(
            FastLlmBackend::new(|_: &DecisionGateInput| proposal.clone()),
            OnlineConformalCalibrator::default(),
        );
        let decision = gate.evaluate(&gate_input());
        assert_eq!(decision.memory_recall.is_some(), allowed);
        assert_eq!(decision.anomaly_guard.is_some(), allowed);
        assert_eq!(decision.work_routing, RoutingOutcome::Stay);
    }
}

#[test]
fn silence_cannot_warm_or_update_the_calibration_window() {
    let mut calibrator = OnlineConformalCalibrator::new(0.01, 128);
    let proposal = switch_proposal(vec![candidate("W-01", 0.99)]);
    for _ in 0..120 {
        assert!(!calibrator.record_feedback(feedback(1.0), FeedbackObservation::CensoredSilence));
    }
    assert_eq!(calibrator.sample_count(), 0);
    for _ in 0..98 {
        calibrator.record_feedback(feedback(0.99), FeedbackObservation::ExplicitConfirmed);
    }
    let cold_gate = DecisionGate::new(
        JevBackend::new(|_: &DecisionGateInput| proposal.clone()),
        calibrator,
    );
    assert!(matches!(
        cold_gate.evaluate(&gate_input()).work_routing,
        RoutingOutcome::AbstainWithHints { .. }
    ));

    let mut calibrator = calibrated_window();
    let candidates = [candidate("W-01", 0.95), candidate("W-02", 0.4)];
    assert_eq!(
        calibrator.conformal_prediction_set(&candidates),
        vec![candidates[0].clone()]
    );
    assert!(!calibrator.record_feedback(feedback(0.1), FeedbackObservation::CensoredSilence));
    assert_eq!(calibrator.sample_count(), 99);
    assert_eq!(
        calibrator.conformal_prediction_set(&candidates),
        vec![candidates[0].clone()]
    );
    assert!(calibrator.record_feedback(feedback(0.1), FeedbackObservation::ExplicitCorrected));
    assert_eq!(calibrator.sample_count(), 100);
    assert_eq!(calibrator.conformal_prediction_set(&candidates), candidates);
}

#[test]
fn deterministic_baseline_recognizes_explicit_work_commands_only() {
    let gate = DecisionGate::new(DeterministicOnlyBackend::default(), calibrated_window());
    for text in ["切换到 W-01", "/workbench", "举例：/work use W-01"] {
        let input = DecisionGateInput {
            incoming_text: text.to_owned(),
            ..DecisionGateInput::default()
        };
        assert_eq!(gate.evaluate(&input).work_routing, RoutingOutcome::Stay);
    }
    let input = DecisionGateInput {
        incoming_text: "/work use W-01".to_owned(),
        ..DecisionGateInput::default()
    };
    assert_eq!(
        gate.evaluate(&input).work_routing,
        RoutingOutcome::ExplicitWorkCommand {
            command: "/work use W-01".to_owned()
        }
    );
    let event = DecisionGateInput {
        event_kind: GateEventKind::TimerTick,
        ..input
    };
    assert_eq!(gate.evaluate(&event).work_routing, RoutingOutcome::Stay);
}
