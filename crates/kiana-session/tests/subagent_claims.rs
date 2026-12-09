use kiana_session::subagent::claims::{
    ClaimConflictAggregator, ClaimConflictKind, ClaimRecord, OverlapPolicy,
};

fn claim(worker: &str, symbol: &str, assertion: &str, evidence: &str, time: u64) -> ClaimRecord {
    ClaimRecord {
        worker_id: worker.to_owned(),
        scope_path: "src/tasks.rs".to_owned(),
        symbol: symbol.to_owned(),
        assertion: assertion.to_owned(),
        evidence_hash: evidence.to_owned(),
        timestamp_ms: time,
        confidence: 0.9,
    }
}

#[test]
fn optional_overlap_retains_independent_and_agreeing_claims_and_reports_disagreement() {
    let earlier = claim("worker-a", "conflict", "enabled", "baseline-a", 100);
    let later = claim("worker-b", "conflict", "disabled", "baseline-b", 200);
    let agreed_a = claim("worker-a", "agreement", "limit = 4", "baseline-c", 100);
    let agreed_b = claim("worker-b", "agreement", "limit = 4", "baseline-c", 200);
    let independent = claim("worker-c", "independent", "unchanged", "baseline-d", 100);
    let report = ClaimConflictAggregator::default().aggregate(&[
        earlier.clone(),
        later.clone(),
        agreed_a.clone(),
        agreed_b.clone(),
        independent.clone(),
    ]);

    assert!(report.missing_overlap.is_empty());
    assert_eq!(report.merged.len(), 2);
    assert_eq!(report.merged[0].claims, [agreed_a, agreed_b]);
    assert_eq!(report.merged[1].claims, [independent]);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].left, earlier);
    assert_eq!(report.conflicts[0].right, later);
    assert_eq!(
        report.conflicts[0].kinds,
        [
            ClaimConflictKind::ContradictoryAssertion,
            ClaimConflictKind::StaleBaseline {
                older_worker_id: "worker-a".to_owned()
            },
        ]
    );
}

#[test]
fn newer_observations_replace_older_claims_from_the_same_worker_and_do_not_supply_overlap() {
    let old = claim("worker-a", "count", "1", "snapshot-1", 10);
    let current = claim("worker-a", "count", "2", "snapshot-2", 20);
    let mut other_path = claim("worker-b", "count", "3", "snapshot-3", 30);
    other_path.scope_path = "src/elsewhere.rs".to_owned();
    let report = ClaimConflictAggregator::new(OverlapPolicy::Required).aggregate(&[
        current.clone(),
        old,
        other_path,
        current.clone(),
    ]);
    assert!(report.merged.is_empty());
    assert!(report.conflicts.is_empty());
    assert_eq!(report.missing_overlap.len(), 2);
    assert_eq!(report.missing_overlap[1].claims, [current]);
}

#[test]
fn changed_baseline_surfaces_even_when_the_assertions_match() {
    let first = claim("worker-z", "same", "false", "older", 10);
    let second = claim("worker-a", "same", "false", "newer", 20);
    let report = ClaimConflictAggregator::default().aggregate(&[first.clone(), second.clone()]);
    assert_eq!(
        report.conflicts[0].kinds,
        [ClaimConflictKind::StaleBaseline {
            older_worker_id: "worker-z".to_owned()
        }]
    );
    let same_time = ClaimRecord {
        timestamp_ms: first.timestamp_ms,
        ..second
    };
    let report = ClaimConflictAggregator::default().aggregate(&[first, same_time]);
    assert_eq!(
        report.conflicts[0].kinds,
        [ClaimConflictKind::DifferentBaseline]
    );
}
