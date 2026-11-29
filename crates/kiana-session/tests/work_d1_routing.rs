//! 覆盖 WP-D1 路由门禁、宿主复核边界及 O1/O0m 预注册契约。

use kiana_session::work_d0::WorkUid;
use kiana_session::work_d0::extensions::{
    RoutingPolicy, RoutingView, Topology as ExtensionTopology, TopologyProposal,
};
use kiana_session::work_d1::routing::{
    BudgetQuote, Calibration, DegradationReason, DynamicRoutingPolicy, EvalBudget, EvalConstraints,
    EvalThresholds, GraphRoutingSummary, PreregisteredEvalSpec, PrivateTaskId, RoutingDecision,
    choose_topology,
};
use kiana_session::work_d1::{CalibrationId, PlanRevision, Topology, WorkerSlots};

fn routing_inputs() -> (GraphRoutingSummary, BudgetQuote, Calibration) {
    let summary = GraphRoutingSummary {
        plan_revision: PlanRevision(7),
        ready_steps: 2,
        compatible_width: 2,
        coupling_bps: 500,
        serial_critical_path_ms: Some(1_000),
        parallel_critical_path_ms: Some(650),
        has_unknown_path_scope: false,
    };
    let quote = BudgetQuote {
        remaining_tokens: 1_000,
        remaining_cost_micros: 10_000,
        remaining_wall_clock_ms: 825,
        verification_reserve_tokens: 200,
        estimated_pm_overhead_tokens: 100,
        estimated_worker_slot_tokens: 100,
        estimated_overhead_ms: 25,
        permissions_allow_delegation: true,
    };
    let calibration = Calibration {
        id: CalibrationId::new("cal-v1").unwrap(),
        max_coupling_bps: 500,
        min_net_gain_ms: 175,
        coordination_ms: 20,
        isolation_ms: 30,
        merge_ms: 40,
        wait_ms: 10,
        shared_acceptance_ms: 50,
        verified: true,
    };
    (summary, quote, calibration)
}

fn pm_workers(calibration: &Calibration) -> Topology {
    Topology::PmWorkers {
        slots: WorkerSlots::new(2).unwrap(),
        calibration: calibration.id.clone(),
    }
}

fn assert_serial(decision: RoutingDecision, reason: DegradationReason, gain: Option<i64>) {
    assert_eq!(decision.topology, Topology::SingleAgent);
    assert_eq!(decision.reason, reason);
    assert_eq!(decision.net_gain_ms, gain);
    assert_eq!(decision.pm_budget_tokens, 0);
    assert_eq!(decision.worker_budget_tokens, 0);
}

#[test]
fn work_d1_routing_defaults_to_single_agent_and_upgrades_only_when_all_gates_pass() {
    use DegradationReason::*;

    let (summary, quote, calibration) = routing_inputs();
    assert_serial(
        choose_topology(&summary, &quote, None),
        MissingOrUnverifiedCalibration,
        None,
    );
    let calibrated_route = choose_topology(&summary, &quote, Some(&calibration));
    let expected_topology = pm_workers(&calibration);
    assert_eq!(calibrated_route.topology, expected_topology);
    assert_eq!(calibrated_route.net_gain_ms, Some(175));

    let denied = BudgetQuote {
        permissions_allow_delegation: false,
        ..quote
    };
    assert_serial(
        choose_topology(&summary, &denied, Some(&calibration)),
        PermissionsDenied,
        None,
    );
    for (graph, reason, gain) in [
        (
            GraphRoutingSummary {
                has_unknown_path_scope: true,
                ..summary
            },
            UnknownPathScope,
            None,
        ),
        (
            GraphRoutingSummary {
                compatible_width: 1,
                ..summary
            },
            InsufficientCompatibleWidth,
            None,
        ),
        (
            GraphRoutingSummary {
                ready_steps: 1,
                ..summary
            },
            InsufficientCompatibleWidth,
            None,
        ),
        (
            GraphRoutingSummary {
                serial_critical_path_ms: Some(825),
                ..summary
            },
            NonPositiveNetGain,
            Some(0),
        ),
        (
            GraphRoutingSummary {
                serial_critical_path_ms: Some(999),
                ..summary
            },
            NonPositiveNetGain,
            Some(174),
        ),
    ] {
        assert_serial(
            choose_topology(&graph, &quote, Some(&calibration)),
            reason,
            gain,
        );
    }
    let no_minimum = Calibration {
        min_net_gain_ms: 0,
        ..calibration.clone()
    };
    assert_serial(
        choose_topology(
            &GraphRoutingSummary {
                serial_critical_path_ms: Some(825),
                ..summary
            },
            &quote,
            Some(&no_minimum),
        ),
        NonPositiveNetGain,
        Some(0),
    );

    let work = WorkUid::new("routing-test-work").unwrap();
    let router = DynamicRoutingPolicy::new(&work, &summary, &quote, Some(&calibration));
    let policy: &dyn RoutingPolicy = &router;
    let view = RoutingView {
        work: &work,
        ready_steps: summary.ready_steps,
        compatible_width: summary.compatible_width,
        estimated_coupling_bps: summary.coupling_bps,
        budget_remaining_tokens: quote.remaining_tokens,
    };
    let proposal = policy.propose(view);
    assert!(matches!(
        &proposal.topology,
        ExtensionTopology::PmWorkers {
            requested_slots: 2,
            ..
        }
    ));
    assert_eq!(
        policy
            .propose(RoutingView {
                compatible_width: 1,
                ..view
            })
            .topology,
        ExtensionTopology::SingleAgent
    );
    let tight_view = policy.propose(RoutingView {
        budget_remaining_tokens: 500,
        ..view
    });
    assert_eq!(tight_view.topology, ExtensionTopology::SingleAgent);
    assert_eq!(tight_view.rationale, "verification_reserve_protected");

    // 用内存中的拓扑模拟宿主写入。提案本身没有写权限，提交时用当前快照复核。
    let mut persisted = Topology::SingleAgent;
    let mut commit = |proposal: &TopologyProposal, current: &BudgetQuote, cost_micros: u64| {
        let validated = choose_topology(&summary, current, Some(&calibration));
        if let (
            ExtensionTopology::PmWorkers {
                requested_slots, ..
            },
            Topology::PmWorkers { slots, .. },
        ) = (&proposal.topology, &validated.topology)
            && *requested_slots == slots.get()
            && cost_micros <= current.remaining_cost_micros
        {
            persisted = validated.topology;
        }
        persisted.clone()
    };
    assert_eq!(commit(&proposal, &denied, 1), Topology::SingleAgent);
    assert_eq!(
        commit(&proposal, &quote, quote.remaining_cost_micros + 1),
        Topology::SingleAgent
    );
    assert_eq!(commit(&proposal, &quote, 1), expected_topology);
}

#[test]
fn work_d1_routing_caps_active_workers_at_two_and_counts_pm_against_budget() {
    use DegradationReason::*;

    let (mut summary, mut quote, calibration) = routing_inputs();
    summary.ready_steps = usize::MAX;
    summary.compatible_width = usize::MAX;
    quote.remaining_tokens = 351;
    quote.verification_reserve_tokens = 50;
    let decision = choose_topology(&summary, &quote, Some(&calibration));
    assert_eq!(decision.topology, pm_workers(&calibration));
    assert_eq!(decision.pm_budget_tokens, 100);
    assert_eq!(decision.worker_budget_tokens, 200);

    for (remaining_tokens, reserve, reason) in [
        (350, 50, VerificationReserveProtected),
        (351, 352, VerificationReserveProtected),
        (300, 0, InsufficientBudget),
        (299, 0, InsufficientBudget),
    ] {
        let tight = BudgetQuote {
            remaining_tokens,
            verification_reserve_tokens: reserve,
            ..quote
        };
        assert_serial(
            choose_topology(&summary, &tight, Some(&calibration)),
            reason,
            Some(175),
        );
    }
    let impossible = BudgetQuote {
        remaining_tokens: u64::MAX,
        estimated_worker_slot_tokens: u64::MAX,
        ..quote
    };
    assert_serial(
        choose_topology(&summary, &impossible, Some(&calibration)),
        InsufficientBudget,
        Some(175),
    );
}

#[test]
fn work_d1_routing_degrades_with_stable_reason_on_missing_calibration_coupling_budget_or_unknown_estimate()
 {
    use DegradationReason::*;

    let (summary, quote, calibration) = routing_inputs();
    let unverified = Calibration {
        verified: false,
        ..calibration.clone()
    };
    assert_serial(
        choose_topology(&summary, &quote, Some(&unverified)),
        MissingOrUnverifiedCalibration,
        None,
    );
    for (graph, reason) in [
        (
            GraphRoutingSummary {
                coupling_bps: 501,
                ..summary
            },
            CouplingAboveThreshold,
        ),
        (
            GraphRoutingSummary {
                serial_critical_path_ms: None,
                ..summary
            },
            UnknownEstimate,
        ),
        (
            GraphRoutingSummary {
                parallel_critical_path_ms: None,
                ..summary
            },
            UnknownEstimate,
        ),
        (
            GraphRoutingSummary {
                serial_critical_path_ms: Some(u64::MAX),
                ..summary
            },
            UnknownEstimate,
        ),
    ] {
        assert_serial(
            choose_topology(&graph, &quote, Some(&calibration)),
            reason,
            None,
        );
    }
    for tight in [
        BudgetQuote {
            remaining_cost_micros: 0,
            ..quote
        },
        BudgetQuote {
            remaining_wall_clock_ms: 824,
            ..quote
        },
    ] {
        assert_serial(
            choose_topology(&summary, &tight, Some(&calibration)),
            InsufficientBudget,
            Some(175),
        );
    }
    let huge_overheads = Calibration {
        coordination_ms: u64::MAX,
        isolation_ms: u64::MAX,
        ..calibration
    };
    assert_serial(
        choose_topology(&summary, &quote, Some(&huge_overheads)),
        NonPositiveNetGain,
        None,
    );

    for (reason, wire) in [
        (DefaultSerial, "default_serial"),
        (InsufficientCompatibleWidth, "insufficient_compatible_width"),
        (UnknownPathScope, "unknown_path_scope"),
        (CouplingAboveThreshold, "coupling_above_threshold"),
        (
            MissingOrUnverifiedCalibration,
            "missing_or_unverified_calibration",
        ),
        (UnknownEstimate, "unknown_estimate"),
        (NonPositiveNetGain, "non_positive_net_gain"),
        (InsufficientBudget, "insufficient_budget"),
        (
            VerificationReserveProtected,
            "verification_reserve_protected",
        ),
        (PermissionsDenied, "permissions_denied"),
    ] {
        let value = serde_json::to_value(reason).unwrap();
        assert_eq!(value, wire);
        assert_eq!(wire, reason.as_str());
        assert_eq!(
            serde_json::from_value::<DegradationReason>(value).unwrap(),
            reason
        );
    }
}

#[test]
fn work_d1_routing_preregistration_validates_o1_o0m_budget_matched_spec() {
    let (_, _, calibration) = routing_inputs();
    let shared = EvalConstraints {
        budget: EvalBudget {
            tokens: 40_000,
            cost_micros: 200_000,
            wall_clock_ms: 60_000,
            verification_reserve_tokens: 4_000,
        },
        verifier_id: "independent-verifier-v1".into(),
        endpoint_id: "physical-endpoint-config-v1".into(),
    };
    let thresholds = EvalThresholds {
        max_fallback_bps: 2_000,
        min_net_gain_ms: 175,
    };
    let make_spec = |count, k| {
        PreregisteredEvalSpec::new(
            (1..=count)
                .map(|i| PrivateTaskId(format!("private-fixture-{i:02}")))
                .collect(),
            k,
            shared.clone(),
            pm_workers(&calibration),
            Topology::SingleAgent,
            thresholds.clone(),
        )
    };
    let spec = make_spec(20, 3).unwrap();
    spec.validate().unwrap();
    assert_eq!(spec.tasks().len(), 20);
    assert_eq!(spec.k(), 3);
    assert_eq!(spec.shared(), &shared);
    assert_eq!(spec.o1(), &pm_workers(&calibration));
    assert_eq!(spec.o0m(), &Topology::SingleAgent);
    assert_eq!(spec.thresholds(), &thresholds);
    assert!(make_spec(30, 3).is_ok());
    assert!(make_spec(19, 3).is_err());
    assert!(make_spec(31, 3).is_err());
    assert!(make_spec(20, 2).is_err());
    assert!(make_spec(20, 4).is_err());

    let wire = serde_json::to_value(&spec).unwrap();
    let digest = spec.digest().unwrap();
    assert_eq!(
        digest,
        kiana_session::work_d0::Digest::from_bytes(kiana_json::stringify(&wire).as_bytes())
    );
    let reload = |value| serde_json::from_value::<PreregisteredEvalSpec>(value).unwrap();
    assert_eq!(reload(wire.clone()).digest().unwrap(), digest);

    for (pointer, value) in [
        ("/tasks/1", wire["tasks"][0].clone()),
        ("/tasks/1", serde_json::json!(" ")),
        ("/shared/verifierId", serde_json::json!("")),
        ("/shared/endpointId", serde_json::json!("")),
        (
            "/shared/budget/verificationReserveTokens",
            serde_json::json!("40000"),
        ),
        ("/o1", wire["o0m"].clone()),
        ("/o1/slots", serde_json::json!(3)),
        ("/o0m", wire["o1"].clone()),
        ("/thresholds/maxFallbackBps", serde_json::json!(10_001)),
        ("/thresholds/minNetGainMs", serde_json::json!("0")),
    ] {
        let mut invalid = wire.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        let invalid = reload(invalid);
        assert!(invalid.validate().is_err(), "{pointer}");
        assert!(invalid.digest().is_err(), "{pointer}");
    }

    let mut changed = wire;
    changed["tasks"].as_array_mut().unwrap().swap(0, 1);
    assert_ne!(reload(changed.clone()).digest().unwrap(), digest);
    changed["shared"]["budget"]["tokens"] = serde_json::json!("9007199254740992");
    let large_budget_digest = reload(changed.clone()).digest().unwrap();
    changed["shared"]["budget"]["tokens"] = serde_json::json!("9007199254740993");
    assert_ne!(reload(changed).digest().unwrap(), large_budget_digest);
}
