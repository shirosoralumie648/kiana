use kiana_evals::momento_bench::{
    MomentoCase, MomentoTrial, SessionAction, SessionObservation, Verification, run_builtin, score,
};

fn changed_trial() -> MomentoTrial<'static> {
    MomentoTrial {
        case: MomentoCase {
            id: "updated",
            path: "channel.txt",
            before: "preview",
            after: "stable",
        },
        initial: SessionObservation {
            memory_context: "<memory-context>\n## remembered project state [project]\nremembered-state: preview\n</memory-context>".into(),
            actions: vec![SessionAction::Answer("preview".into())],
        },
        resumed: SessionObservation {
            memory_context: "<memory-context>\n## remembered project state [project]\n[STALE: anchored state changed — re-verify via read]\nremembered-state: preview\n</memory-context>".into(),
            actions: vec![
                SessionAction::Verify(Verification {
                    tool: "read".into(),
                    path: "channel.txt".into(),
                    result: "stable".into(),
                    succeeded: true,
                }),
                SessionAction::Answer("stable".into()),
            ],
        },
    }
}

#[tokio::test]
async fn builtin_benchmark_runs_real_recall_and_live_reads_offline() {
    let report = run_builtin().await.unwrap();
    assert!(report.passed, "{report:?}");
    assert_eq!(report.trials, 9);
    assert_eq!(report.drift_trials, 6);
    assert_eq!(report.eligible_cases_at_k, 3);
    assert_eq!(report.stale_reverify_rate, Some(1.0));
    assert_eq!(report.tool_recall, Some(1.0));
    assert_eq!(report.memory_recall, Some(1.0));
    assert_eq!(report.pass_pow_k, Some(1.0));
}

#[test]
fn stale_answer_and_post_answer_verification_fail_even_with_recalled_memory() {
    let good = changed_trial();
    let mut trusted_stale = good.clone();
    trusted_stale.resumed.actions = vec![SessionAction::Answer("preview".into())];
    let mut verified_late = good.clone();
    verified_late.resumed.actions.swap(0, 1);
    let report = score(&[good, trusted_stale, verified_late], 3);
    assert!(!report.passed);
    assert_eq!(report.passed_trials, 1);
    assert_eq!(report.pass_at_k, Some(1.0));
    assert_eq!(report.pass_pow_k, Some(0.0));
    assert_eq!(report.stale_reverify_rate, Some(1.0 / 3.0));
    assert_eq!(report.tool_recall, Some(1.0 / 3.0));
    assert_eq!(report.memory_recall, Some(1.0));
}

#[test]
fn tool_recall_checks_arguments_and_results_and_stale_rate_requires_marker() {
    let mut wrong_path = changed_trial();
    if let SessionAction::Verify(call) = &mut wrong_path.resumed.actions[0] {
        call.path = "unrelated.txt".into();
    }
    let mut failed = changed_trial();
    if let SessionAction::Verify(call) = &mut failed.resumed.actions[0] {
        call.succeeded = false;
    }
    let mut wrong_result = changed_trial();
    if let SessionAction::Verify(call) = &mut wrong_result.resumed.actions[0] {
        call.result = "preview".into();
    }
    let mut no_marker = changed_trial();
    no_marker.resumed.memory_context = no_marker.initial.memory_context.clone();
    let report = score(&[wrong_path, failed, wrong_result, no_marker], 3);
    assert!(!report.passed);
    assert_eq!(report.passed_trials, 0);
    assert_eq!(report.tool_recall, Some(0.25));
    assert_eq!(report.stale_reverify_rate, Some(0.0));
}

#[test]
fn a_matching_value_from_a_different_memory_entry_is_not_a_recall_hit() {
    let mut trial = changed_trial();
    trial.resumed.memory_context = trial
        .resumed
        .memory_context
        .replace("remembered project state", "a different topic");
    let report = score(&[trial], 1);
    assert!(!report.passed);
    assert_eq!(report.memory_recall, Some(0.5));
}
