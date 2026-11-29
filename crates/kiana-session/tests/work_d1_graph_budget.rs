use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::extensions::BudgetError;
use kiana_session::work_d1::graph::{
    BudgetLimits, GraphValidationError, PlanGraph, PlanStep, SerialDispatchError,
    SerialDispatchGate, SerialStep, StepBudgetEstimate, execute_serial_step, validate_plan_graph,
};
use kiana_session::work_d1::{
    ArtifactId, AttemptKey, AttemptNo, Generation, PathScope, PlanRevision, StepId, Topology,
};
use tokio_util::sync::CancellationToken;

fn id(name: &str) -> StepId {
    StepId(name.into())
}

fn scope(path: &str) -> PathScope {
    PathScope::from_paths([path]).unwrap()
}

fn plan<const N: usize>(steps: [(&str, PlanStep); N]) -> PlanGraph {
    PlanGraph {
        revision: PlanRevision(7),
        steps: steps
            .into_iter()
            .map(|(name, step)| (id(name), step))
            .collect(),
        resolved_external_deps: BTreeSet::new(),
    }
}

fn step() -> PlanStep {
    PlanStep {
        deps: BTreeSet::new(),
        external_deps: BTreeSet::new(),
        produces: BTreeSet::new(),
        reads: PathScope::Empty,
        writes: PathScope::Empty,
        policy_ref: None,
        estimated_cost: Some(StepBudgetEstimate {
            tokens: Some(40),
            cost_micros: Some(25),
            wall_clock_ms: Some(5_000),
        }),
    }
}

#[test]
fn work_d1_graph_rejects_dangling_edge_cycle_multi_producer_and_bad_scope() {
    assert_eq!(
        validate_plan_graph(plan([])),
        Err(GraphValidationError::EmptyGraph)
    );
    assert_eq!(
        validate_plan_graph(plan([("  ", step())])),
        Err(GraphValidationError::EmptyStepId)
    );

    let depends = |name| PlanStep {
        deps: BTreeSet::from([id(name)]),
        ..step()
    };
    assert_eq!(
        validate_plan_graph(plan([("a", depends("missing"))])),
        Err(GraphValidationError::DanglingDependency {
            step: id("a"),
            dependency: id("missing"),
        })
    );
    assert_eq!(
        validate_plan_graph(plan([("a", depends("a"))])),
        Err(GraphValidationError::SelfDependency(id("a")))
    );
    for steps in [
        [("b", depends("a")), ("a", depends("b")), ("c", step())],
        [("c", step()), ("a", depends("b")), ("b", depends("a"))],
    ] {
        assert_eq!(
            validate_plan_graph(plan(steps)),
            Err(GraphValidationError::Cycle(vec![id("a"), id("b")]))
        );
    }

    let artifact = ArtifactId::new("report").unwrap();
    let producer = PlanStep {
        produces: BTreeSet::from([artifact.clone()]),
        ..step()
    };
    assert_eq!(
        validate_plan_graph(plan([("b", producer.clone()), ("a", producer)])),
        Err(GraphValidationError::MultipleProducers {
            artifact: artifact.clone(),
            first: id("a"),
            second: id("b"),
        })
    );

    for path in [
        "../escape",
        "src/../escape",
        "src/\0file",
        "src//file",
        "src/",
        "",
        "src/./file",
        "/src",
        "C:/src",
    ] {
        let bad = PathScope::Paths {
            entries: BTreeSet::from([path.into()]),
        };
        for (access, step) in [
            (
                "read",
                PlanStep {
                    reads: bad.clone(),
                    ..step()
                },
            ),
            (
                "write",
                PlanStep {
                    writes: bad,
                    ..step()
                },
            ),
        ] {
            assert!(
                matches!(
                    validate_plan_graph(plan([("a", step)])),
                    Err(GraphValidationError::InvalidPathScope { step, access: actual, .. })
                        if step == id("a") && actual == access
                ),
                "path: {path:?}"
            );
        }
    }

    let mut external = plan([(
        "a",
        PlanStep {
            external_deps: BTreeSet::from([artifact.clone()]),
            ..step()
        },
    )]);
    assert_eq!(
        validate_plan_graph(external.clone()),
        Err(GraphValidationError::UnresolvedExternalDependency {
            step: id("a"),
            artifact: artifact.clone(),
        })
    );
    external.resolved_external_deps.insert(artifact);
    assert!(validate_plan_graph(external).is_ok());
}

#[test]
fn work_d1_graph_compatible_width_allows_read_read_and_blocks_write_or_unknown_overlap() {
    let graph = validate_plan_graph(plan([
        (
            "f",
            PlanStep {
                deps: BTreeSet::from([id("b")]),
                ..step()
            },
        ),
        (
            "e",
            PlanStep {
                reads: PathScope::Unknown,
                ..step()
            },
        ),
        (
            "d",
            PlanStep {
                writes: scope("src/secondary"),
                ..step()
            },
        ),
        (
            "c",
            PlanStep {
                writes: scope("src"),
                ..step()
            },
        ),
        (
            "b",
            PlanStep {
                reads: scope("src/main"),
                ..step()
            },
        ),
        (
            "a",
            PlanStep {
                reads: scope("src/main"),
                ..step()
            },
        ),
        (
            "g",
            PlanStep {
                writes: scope("src-old"),
                ..step()
            },
        ),
    ]))
    .unwrap();
    let names = |names: &[&str]| names.iter().map(|name| id(name)).collect::<Vec<_>>();
    assert_eq!(graph.revision(), PlanRevision(7));
    assert_eq!(
        graph.topological_order(),
        names(&["a", "b", "c", "d", "e", "f", "g"])
    );

    let report = graph.compatible_ready_width(&BTreeSet::new());
    assert_eq!(report.ready_steps, names(&["a", "b", "c", "d", "e", "g"]));
    assert_eq!(report.compatible_steps, names(&["a", "b", "d", "g"]));
    assert_eq!(report.width, 4);
    assert_eq!(
        report.conflict_pairs,
        [
            ("a", "c"),
            ("a", "e"),
            ("b", "c"),
            ("b", "e"),
            ("c", "d"),
            ("c", "e"),
            ("d", "e"),
            ("e", "g")
        ]
        .map(|(left, right)| (id(left), id(right)))
    );
    assert_eq!(report.coupling_bps, 5_334);

    let report = graph.compatible_ready_width(&BTreeSet::from([id("a"), id("b")]));
    assert_eq!(report.ready_steps, names(&["c", "d", "e", "f", "g"]));
    assert!(report.conflict_pairs.contains(&(id("e"), id("f"))));
    let report = graph.compatible_ready_width(&BTreeSet::from_iter(names(&[
        "a", "b", "c", "d", "e", "f", "g",
    ])));
    assert_eq!(report.width, 0);
    assert_eq!(report.coupling_bps, 0);
}

fn attempt(run: &str, number: u32) -> AttemptKey {
    AttemptKey {
        run: RunId(run.into()),
        step: id("a"),
        attempt: AttemptNo(number),
        generation: Generation(3),
    }
}

fn limits() -> BudgetLimits {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    BudgetLimits {
        tokens: 100,
        cost_micros: 50,
        deadline_at_ms: u64::try_from(now.as_millis()).unwrap() + 60_000,
        max_concurrency: 2,
        verification_reserve_tokens: 20,
    }
}

#[tokio::test]
async fn work_d1_graph_blocks_execution_without_persisted_attempt_and_budget_reservation() {
    let temp = tempfile::tempdir().unwrap();
    let blocked_root = temp.path().join("file");
    std::fs::write(&blocked_root, b"not a directory").unwrap();
    let bad_gate = SerialDispatchGate::new(blocked_root, "work");
    let gate = SerialDispatchGate::new(temp.path(), "work");
    let graph = validate_plan_graph(plan([("a", step())])).unwrap();
    let completed = BTreeSet::new();
    let attempt = attempt("safe-point", 1);
    let limits = limits();
    let cancellation = CancellationToken::new();
    let request = |limits| SerialStep {
        graph: &graph,
        completed: &completed,
        attempt: &attempt,
        effect_key: "effect-a",
        limits,
    };

    let result = execute_serial_step::<()>(&bad_gate, request(limits), &cancellation, async |_| {
        panic!("execution started despite a persistence failure")
    })
    .await;
    assert!(matches!(result, Err(SerialDispatchError::Persistence(_))));

    let result = execute_serial_step::<()>(
        &gate,
        request(BudgetLimits {
            tokens: 1,
            ..limits
        }),
        &cancellation,
        async |_| panic!("execution started despite a reservation failure"),
    )
    .await;
    assert_eq!(result, Err(BudgetError::InsufficientTokens.into()));
    assert_eq!(gate.persisted_dispatch(&attempt).await.unwrap(), None);

    let result = execute_serial_step(&gate, request(limits), &cancellation, async |budget| {
        let persisted = gate.persisted_dispatch(&attempt).await.unwrap().unwrap();
        assert_eq!(budget.dispatch(), &persisted);
        assert!(persisted.active);
        assert_eq!(persisted.plan_revision, graph.revision());
        assert_eq!(persisted.attempt, attempt);
        assert_eq!(persisted.topology, Topology::SingleAgent);
        assert_eq!(persisted.effect_key, "effect-a");
        assert_eq!(persisted.reservation.tokens, 40);
        assert_eq!(persisted.reservation.cost_micros, 25);
        assert_eq!(persisted.reservation.wall_clock_ms, 5_000);
        assert!(persisted.reservation.deadline_at_ms <= limits.deadline_at_ms);
        assert!(!persisted.reservation.id.as_str().is_empty());
        Ok(persisted)
    })
    .await
    .unwrap();

    drop(gate);
    let reopened = SerialDispatchGate::new(temp.path(), "work");
    let persisted = reopened
        .persisted_dispatch(&attempt)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.reservation, result.reservation);
    assert!(!persisted.active);
    let replay = execute_serial_step::<()>(&reopened, request(limits), &cancellation, async |_| {
        panic!("execution started for a persisted attempt")
    })
    .await;
    assert_eq!(replay, Err(SerialDispatchError::AttemptAlreadyPersisted));
}

#[tokio::test]
async fn work_d1_budget_enforces_tokens_cost_deadline_concurrency_and_verification_reserve() {
    let temp = tempfile::tempdir().unwrap();
    let gate = SerialDispatchGate::new(temp.path(), "work");
    let graph = validate_plan_graph(plan([("a", step())])).unwrap();
    let limits = limits();
    let completed = BTreeSet::new();
    let cancellation = CancellationToken::new();

    for (name, limits, expected) in [
        (
            "tokens",
            BudgetLimits {
                tokens: 39,
                ..limits
            },
            BudgetError::InsufficientTokens.into(),
        ),
        (
            "cost",
            BudgetLimits {
                cost_micros: 24,
                ..limits
            },
            BudgetError::InsufficientCost.into(),
        ),
        (
            "expired",
            BudgetLimits {
                deadline_at_ms: 1,
                ..limits
            },
            BudgetError::DeadlineExceeded.into(),
        ),
        (
            "duration",
            BudgetLimits {
                deadline_at_ms: limits.deadline_at_ms - 59_000,
                ..limits
            },
            BudgetError::DeadlineExceeded.into(),
        ),
        (
            "concurrency",
            BudgetLimits {
                max_concurrency: 0,
                ..limits
            },
            SerialDispatchError::ConcurrencyExceeded,
        ),
        (
            "reserve",
            BudgetLimits {
                tokens: 59,
                ..limits
            },
            BudgetError::VerificationReserveProtected.into(),
        ),
    ] {
        let attempt = attempt(name, 1);
        let request = SerialStep {
            graph: &graph,
            completed: &completed,
            attempt: &attempt,
            effect_key: name,
            limits,
        };
        let result = execute_serial_step::<()>(&gate, request, &cancellation, async |_| {
            panic!("execution started for a rejected reservation")
        })
        .await;
        assert_eq!(result, Err(expected));
        assert_eq!(gate.persisted_dispatch(&attempt).await.unwrap(), None);
    }

    for estimated_cost in [
        None,
        Some(StepBudgetEstimate {
            cost_micros: None,
            ..step().estimated_cost.unwrap()
        }),
    ] {
        let graph = validate_plan_graph(plan([(
            "a",
            PlanStep {
                estimated_cost,
                ..step()
            },
        )]))
        .unwrap();
        let unknown = attempt("unknown", 1);
        let request = SerialStep {
            graph: &graph,
            completed: &completed,
            attempt: &unknown,
            effect_key: "unknown",
            limits,
        };
        let result = execute_serial_step::<()>(&gate, request, &cancellation, async |_| {
            panic!("execution started with unknown metrics")
        })
        .await;
        assert_eq!(result, Err(SerialDispatchError::UnknownBudgetMetrics));
        assert_eq!(gate.persisted_dispatch(&unknown).await.unwrap(), None);
    }

    let first = attempt("run", 1);
    let second = attempt("run", 2);
    let third = attempt("run", 3);
    let request = |attempt| SerialStep {
        graph: &graph,
        completed: &completed,
        attempt,
        effect_key: "run",
        limits,
    };
    execute_serial_step(&gate, request(&first), &cancellation, async |budget| {
        let overlap =
            execute_serial_step::<()>(&gate, request(&second), &cancellation, async |_| {
                panic!("execution started while another serial attempt was active")
            })
            .await;
        assert_eq!(overlap, Err(SerialDispatchError::ConcurrencyExceeded));
        assert_eq!(
            budget.charge(41, 0),
            Err(BudgetError::InsufficientTokens.into())
        );
        assert_eq!(
            budget.charge(40, 26),
            Err(BudgetError::InsufficientCost.into())
        );
        budget.charge(40, 25)
    })
    .await
    .unwrap();
    execute_serial_step(&gate, request(&second), &cancellation, async |budget| {
        budget.charge(40, 25)
    })
    .await
    .unwrap();
    let result = execute_serial_step::<()>(&gate, request(&third), &cancellation, async |_| {
        panic!("execution consumed the verification reserve")
    })
    .await;
    assert_eq!(result, Err(BudgetError::InsufficientTokens.into()));

    let verify = attempt("verification", 1);
    let next_verify = attempt("verification", 2);
    let verify_request = |attempt| SerialStep {
        limits: BudgetLimits {
            tokens: 99,
            cost_micros: 100,
            ..limits
        },
        ..request(attempt)
    };
    execute_serial_step(&gate, verify_request(&verify), &cancellation, async |_| {
        Ok(())
    })
    .await
    .unwrap();
    let result = execute_serial_step::<()>(
        &gate,
        verify_request(&next_verify),
        &cancellation,
        async |_| panic!("execution consumed the verification reserve"),
    )
    .await;
    assert_eq!(
        result,
        Err(BudgetError::VerificationReserveProtected.into())
    );

    let timeout = attempt("timeout", 1);
    let result = execute_serial_step(&gate, request(&timeout), &cancellation, async |budget| {
        tokio::time::pause();
        tokio::time::sleep_until(budget.deadline() + Duration::from_secs(1)).await;
        panic!("execution continued past its reserved deadline")
    })
    .await;
    assert_eq!(result, Err::<(), _>(BudgetError::DeadlineExceeded.into()));
    assert!(
        !gate
            .persisted_dispatch(&timeout)
            .await
            .unwrap()
            .unwrap()
            .active
    );
}
