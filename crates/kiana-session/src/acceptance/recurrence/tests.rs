use super::*;

fn watch() -> RecurrenceWatch {
    RecurrenceWatch::new(RecurrenceMark {
        candidate: "rev-a".into(),
        test_id: "e2e::checkout".into(),
        environment: "linux".into(),
        original_error: "checkout-timeout/v1".into(),
        source: "ci/project".into(),
        starts_at_ms: 100,
        ends_at_ms: 200,
        required_passes: 29,
    })
    .unwrap()
}

fn observation(n: i64, outcome: CiOutcome) -> CiObservation {
    CiObservation {
        source: "ci/project".into(),
        observation_id: format!("result-{n}"),
        execution_group: format!("execution-{n}"),
        candidate: "rev-a".into(),
        test_id: "e2e::checkout".into(),
        environment: "linux".into(),
        finished_at_ms: 100 + n,
        receipt: format!("ci-receipt-{n}"),
        cached: false,
        outcome,
    }
}

fn original_failure(n: i64) -> CiObservation {
    observation(
        n,
        CiOutcome::Failed {
            fingerprint: "checkout-timeout/v1".into(),
        },
    )
}

#[test]
fn threshold_and_recurrence_remain_separate_from_current_acceptance() {
    let mut watch = watch();
    watch
        .import((1..=28).map(|n| observation(n, CiOutcome::Passed)), 128)
        .unwrap();
    let before = watch.summary(128);
    assert_eq!(before.status, RecurrenceStatus::Observing);
    assert_eq!(before.comparable_passes, 28);
    assert_eq!(
        watch.summary(200).status,
        RecurrenceStatus::ExpiredInsufficientSamples
    );

    watch
        .import([observation(29, CiOutcome::Passed)], 129)
        .unwrap();
    let at_target = watch.summary(129);
    assert_eq!(at_target.status, RecurrenceStatus::ObservationTargetMet);
    assert_eq!(at_target.comparable_passes, 29);
    assert!(!at_target.window_ended);

    watch
        .import(
            [original_failure(30), observation(31, CiOutcome::Passed)],
            131,
        )
        .unwrap();
    let later = watch.summary(201);
    assert_eq!(later.status, RecurrenceStatus::Recurred);
    assert_eq!(later.comparable_passes, 30);
    let failure = later.first_recurrence.unwrap();
    assert_eq!(failure.finished_at_ms, 130);
    assert_eq!(failure.receipt, "ci-receipt-30");
}

#[test]
fn repeated_imports_retries_reused_receipts_and_cache_do_not_supply_samples() {
    let mut watch = watch();
    let retries: Vec<_> = (1..=29)
        .map(|n| CiObservation {
            execution_group: "execution-1".into(),
            ..observation(n, CiOutcome::Passed)
        })
        .collect();
    assert_eq!(watch.import(retries.clone(), 129).unwrap().inserted, 29);
    assert_eq!(watch.import(retries, 130).unwrap().duplicates, 29);
    let one_sample = watch.summary(200);
    assert_eq!(
        one_sample.status,
        RecurrenceStatus::ExpiredInsufficientSamples
    );
    assert_eq!(one_sample.comparable_passes, 1);
    assert_eq!(one_sample.excluded[&Exclusion::DuplicateExecution], 28);

    watch
        .import(
            (30..=58).map(|n| CiObservation {
                receipt: "ci-receipt-1".into(),
                ..observation(n, CiOutcome::Passed)
            }),
            158,
        )
        .unwrap();
    watch
        .import(
            (59..=87).map(|n| CiObservation {
                cached: true,
                ..observation(n, CiOutcome::Passed)
            }),
            187,
        )
        .unwrap();
    let evidence = watch.summary(200);
    assert_eq!(evidence.comparable_passes, 1);
    assert_eq!(evidence.excluded[&Exclusion::Cached], 29);
    assert_eq!(evidence.excluded[&Exclusion::DuplicateExecution], 57);
}

#[test]
fn scope_cutoffs_and_unrelated_outcomes_are_distinct() {
    let mut watch = watch();
    watch
        .import(
            [
                observation(0, CiOutcome::Passed),
                observation(1, CiOutcome::Passed),
                observation(
                    2,
                    CiOutcome::Failed {
                        fingerprint: "other".into(),
                    },
                ),
                observation(3, CiOutcome::Skipped),
                CiObservation {
                    candidate: "rev-b".into(),
                    ..original_failure(4)
                },
                CiObservation {
                    environment: "windows".into(),
                    ..original_failure(5)
                },
                CiObservation {
                    test_id: "other".into(),
                    ..original_failure(6)
                },
                CiObservation {
                    source: "other".into(),
                    ..original_failure(7)
                },
                observation(100, CiOutcome::Passed),
                original_failure(101),
            ],
            201,
        )
        .unwrap();
    let summary = watch.summary(201);
    assert_eq!(summary.comparable_passes, 2);
    assert_eq!(summary.status, RecurrenceStatus::ExpiredInsufficientSamples);
    assert_eq!(summary.excluded[&Exclusion::OutsideWindow], 2);
    for exclusion in [
        Exclusion::OtherFailure,
        Exclusion::Skipped,
        Exclusion::OtherCandidate,
        Exclusion::OtherEnvironment,
        Exclusion::OtherTest,
        Exclusion::OtherSource,
    ] {
        assert_eq!(summary.excluded[&exclusion], 1);
    }

    watch.import([original_failure(100)], 300).unwrap_err();
    let late = CiObservation {
        observation_id: "late".into(),
        ..original_failure(100)
    };
    watch.import([late], 300).unwrap();
    let summary = watch.summary(300);
    assert_eq!(summary.status, RecurrenceStatus::Recurred);
    assert_eq!(summary.first_recurrence.unwrap().finished_at_ms, 200);
    assert_eq!(summary.excluded[&Exclusion::ExecutionWithRecurrence], 1);
}

#[test]
fn retry_and_receipt_links_merge_transitively() {
    let mut watch = watch();
    watch
        .import(
            [
                observation(1, CiOutcome::Passed),
                observation(2, CiOutcome::Passed),
                CiObservation {
                    execution_group: "execution-1".into(),
                    receipt: "ci-receipt-2".into(),
                    ..observation(3, CiOutcome::Passed)
                },
            ],
            103,
        )
        .unwrap();
    let summary = watch.summary(103);
    assert_eq!(summary.comparable_passes, 1);
    assert_eq!(summary.excluded[&Exclusion::DuplicateExecution], 2);

    watch
        .import(
            [CiObservation {
                execution_group: "execution-2".into(),
                ..original_failure(4)
            }],
            104,
        )
        .unwrap();
    let summary = watch.summary(104);
    assert_eq!(summary.comparable_passes, 0);
    assert_eq!(summary.excluded[&Exclusion::ExecutionWithRecurrence], 3);
    assert_eq!(summary.status, RecurrenceStatus::Recurred);
}

#[test]
fn comparable_passes_accumulate_across_unrelated_failures() {
    let mut watch = watch();
    let observations = (1..=30).map(|n| {
        let outcome = if n == 15 {
            CiOutcome::Failed {
                fingerprint: "unrelated".into(),
            }
        } else {
            CiOutcome::Passed
        };
        observation(n, outcome)
    });
    watch.import(observations, 130).unwrap();
    let summary = watch.summary(130);
    assert_eq!(summary.comparable_passes, 29);
    assert_eq!(summary.status, RecurrenceStatus::ObservationTargetMet);
    assert_eq!(summary.excluded[&Exclusion::OtherFailure], 1);
    assert_eq!(summary.pass_evidence.last().unwrap().finished_at_ms, 130);
    // Simulation only: old 10% failure rate with independent runs.
    assert!(0.9_f64.powi(28) > 0.05);
    assert!(0.9_f64.powi(29) < 0.05);
}

#[test]
fn persistence_order_and_conflicts_are_deterministic() {
    let mut forward = watch();
    let mut reverse = watch();
    let observations = [
        observation(1, CiOutcome::Passed),
        original_failure(3),
        original_failure(2),
    ];
    forward.import(observations.clone(), 110).unwrap();
    reverse.import(observations.into_iter().rev(), 110).unwrap();

    let encoded = kiana_json::stringify_native(&serde_json::to_value(&forward).unwrap());
    assert_eq!(
        kiana_json::stringify_native(&serde_json::to_value(&reverse).unwrap()),
        encoded
    );
    let decoded: RecurrenceWatch = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, forward);
    assert_eq!(decoded.summary(110), reverse.summary(110));
    assert_eq!(
        decoded
            .summary(110)
            .first_recurrence
            .unwrap()
            .observation_id,
        "result-2"
    );

    assert!(matches!(
        forward.import(
            [
                observation(4, CiOutcome::Passed),
                observation(2, CiOutcome::Skipped)
            ],
            110
        ),
        Err(RecurrenceError::ConflictingObservation { .. })
    ));
    assert_eq!(forward, decoded);
    assert!(matches!(
        forward.import([observation(12, CiOutcome::Passed)], 110),
        Err(RecurrenceError::InvalidObservation(_))
    ));
}
