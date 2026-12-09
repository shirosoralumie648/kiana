use kiana_evals::metrics::{exact_recall, pass_at_k, pass_pow_k, wilson_95};

#[test]
fn pass_estimators_match_exact_combinations() {
    let close = |actual: Option<f64>, expected: f64| {
        assert!((actual.unwrap() - expected).abs() < 1e-14);
    };
    close(pass_at_k(10, 3, 2), 8.0 / 15.0);
    close(pass_pow_k(10, 3, 2), 1.0 / 15.0);
    close(pass_at_k(10, 3, 3), 17.0 / 24.0);
    close(pass_pow_k(10, 3, 3), 1.0 / 120.0);
    close(pass_at_k(10, 3, 1), 0.3);
    close(pass_pow_k(10, 3, 1), 0.3);
    for estimator in [pass_at_k, pass_pow_k] {
        assert_eq!(estimator(5, 0, 2), Some(0.0));
        assert_eq!(estimator(5, 5, 2), Some(1.0));
        assert_eq!(estimator(5, 6, 1), None);
        assert_eq!(estimator(5, 4, 0), None);
        assert_eq!(estimator(0, 0, 1), None);
        assert_eq!(estimator(5, 4, 6), None);
    }
    assert_eq!(pass_at_k(5, 2, 4), Some(1.0));
    assert_eq!(pass_pow_k(5, 2, 4), Some(0.0));
    assert!(pass_at_k(usize::MAX, 1, 1).unwrap() > 0.0);
}

#[test]
fn wilson_95_matches_known_bounds() {
    let interval = wilson_95(5, 10).unwrap();
    assert!((interval.lower - 0.236_593_090_512_564).abs() < 1e-14);
    assert!((interval.upper - 0.763_406_909_487_436).abs() < 1e-14);
    let zero = wilson_95(0, 10).unwrap();
    let full = wilson_95(10, 10).unwrap();
    assert_eq!(zero.lower, 0.0);
    assert_eq!(full.upper, 1.0);
    assert!((zero.upper - 0.277_532_799_862_889).abs() < 1e-14);
    assert!((full.lower - (1.0 - zero.upper)).abs() < 1e-14);
    assert_eq!(wilson_95(0, 0), None);
    assert_eq!(wilson_95(2, 1), None);
}

#[test]
fn recall_matches_complete_identities_and_deduplicates() {
    let expectations = [("read", "settings"), ("read", "release")];
    let observations = [
        ("read", "settings"),
        ("read", "settings"),
        ("read", "release-copy"),
    ];
    assert_eq!(exact_recall(&expectations, &observations), Some(0.5));
    assert_eq!(exact_recall(&expectations, &[]), Some(0.0));
    assert_eq!(exact_recall(&[], &observations), None);
}
