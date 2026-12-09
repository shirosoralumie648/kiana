use kiana_evals::metrics::wilson_95;
use kiana_evals::native::{AttemptResult, NativeSuiteResults, TrialResult, TrialStatus};

fn trial(task: &str, trial: u32, status: TrialStatus, turns: u32, malformed: u32) -> TrialResult {
    TrialResult {
        task: task.into(),
        trial,
        status,
        pass: status == TrialStatus::Passed,
        attempts: vec![AttemptResult {
            attempt: 1,
            prompt_preview: String::new(),
            assistant_turns: turns,
            tools: Vec::new(),
            test: None,
            tokens: 0,
            cost: 0.0,
            cost_unknown: false,
            malformed,
            context_exhausted: false,
            duration_ms: 0,
            error: None,
        }],
        duration_ms: 0,
        tokens: 0,
        cost: 0.0,
        cost_unknown: false,
        malformed,
        context_exhausted: false,
        error: None,
        workspace: String::new(),
    }
}

#[test]
fn native_summary_excludes_infrastructure_errors_and_counts_assistant_turns() {
    let mut results = NativeSuiteResults {
        suite: "metrics".into(),
        fingerprint: "fixture".into(),
        model: "mock".into(),
        trials: 2,
        started_at: "2026-01-01T00:00:00Z".into(),
        finished_at: None,
        records: vec![
            trial("mix", 1, TrialStatus::Passed, 4, 2),
            trial("mix", 2, TrialStatus::Tampered, 1, 0),
            trial("incomplete", 1, TrialStatus::Passed, 1, 0),
            trial("incomplete", 2, TrialStatus::InfraError, 0, 0),
            trial("legacy", 1, TrialStatus::Error, 0, 0),
            trial("legacy", 2, TrialStatus::Running, 0, 0),
        ],
        summary: Default::default(),
        model_calls: 0,
    };
    results.recompute_summary();
    let summary = results.summary;
    assert_eq!(summary.scored_trials, 3);
    assert_eq!(summary.infra_errors, 2);
    assert_eq!(summary.eligible_tasks_at_k, 1);
    assert!((summary.pass_at_1 - 2.0 / 3.0).abs() < 1e-12);
    assert_eq!(summary.pass_at_k, 1.0);
    assert_eq!(summary.pass_pow_k, Some(0.0));
    assert_eq!(summary.pass_at_1_ci, wilson_95(2, 3));
    assert!((summary.well_formed_percent - 400.0 / 6.0).abs() < 1e-12);
}
