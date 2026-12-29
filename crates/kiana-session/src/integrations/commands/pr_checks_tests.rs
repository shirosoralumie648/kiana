use super::*;
use CheckState::{ActionRequired, Failed, Passed, Pending};
fn check(n: &str, source: CheckSource, s: CheckState, sha: &str) -> ObservedCheck {
    let (name, head_sha) = (n.into(), sha.into());
    ObservedCheck {
        name,
        source,
        app_id: None,
        state: s,
        head_sha,
    }
}
fn gh(n: &str, s: CheckState, sha: &str) -> ObservedCheck {
    check(n, CheckSource::GitHubActions, s, sha)
}
fn app(n: &str, app: &str, s: CheckState, sha: &str) -> ObservedCheck {
    check(n, CheckSource::OtherApp(app.into()), s, sha)
}
fn snap(required: RequiredChecks, checks: Vec<ObservedCheck>) -> PrCheckSnapshot {
    PrCheckSnapshot {
        repository: "o/r".into(),
        pull_request: 7,
        head_sha: "head1".into(),
        required,
        checks,
        visibility: CheckVisibility::Complete,
        merge_state: GitHubMergeState::Clean,
    }
}
fn req(names: &[&str]) -> RequiredChecks {
    RequiredChecks::Known(
        names
            .iter()
            .map(|n| RequiredCheck {
                name: n.to_string(),
                app_id: None,
            })
            .collect(),
    )
}
fn gap(report: &PrCheckReport) -> &RequiredGap {
    match &report.required {
        RequiredOutcome::Incomplete(gap) => gap,
        other => panic!("expected incomplete, got {other:?}"),
    }
}
fn notified(state: &mut CheckWatchState, snap: &PrCheckSnapshot) -> bool {
    evaluate_watch(state, snap).report.notification.is_some()
}
#[test]
fn sources_and_optional_action_are_separate_from_required() {
    let mut s = snap(req(&["ci"]), vec![gh("ci", Passed, "head1")]);
    s.checks
        .push(app("deploy", "sentry", ActionRequired, "head1"));
    let report = classify(&s);
    assert!(matches!(&report.required, RequiredOutcome::Passed { .. }));
    assert_eq!(report.needs_action.len(), 1);
    let item = &report.needs_action[0];
    assert_eq!(item.source, CheckSource::OtherApp("sentry".into()));
    assert_eq!(item.required, Some(false));
    assert_eq!(report.merge, MergeReadiness::Ready);
    let text = format_report(&s, &report);
    assert!(text.contains("必需检查：已通过（ci）"));
    assert!(text.contains("deploy（其它应用（sentry），可选）"));
}
#[test]
fn required_running_to_passed_notifies_once_with_optional_action_items() {
    let mut pending = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
    pending
        .checks
        .push(app("deploy", "sentry", ActionRequired, "head1"));
    pending.checks.push(gh("approve", ActionRequired, "head1"));
    pending.merge_state = GitHubMergeState::Blocked;
    let mut state = CheckWatchState::default();
    let first = evaluate_watch(&mut state, &pending);
    assert!(first.report.notification.is_none());
    assert_eq!(gap(&first.report).pending, vec!["ci".to_owned()]);
    let mut passed = pending.clone();
    passed.checks[0].state = Passed;
    let second = evaluate_watch(&mut state, &passed);
    let notice = second.report.notification.as_ref().expect("notice");
    assert_eq!(notice.passed_required, vec!["ci".to_owned()]);
    assert_eq!(notice.waiting_optional[0].name, "approve");
    assert_eq!(notice.waiting_optional[1].name, "deploy");
    assert!(matches!(&second.report.merge, MergeReadiness::Blocked(_)));
    let mut restarted = state.clone();
    assert!(!notified(&mut state, &passed) && !notified(&mut restarted, &passed));
}
#[test]
fn unavailable_requirements_preserve_pending_and_delivered_state() {
    let mut state = CheckWatchState::default();
    let mut snapshot = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = RequiredChecks::PermissionDenied;
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = req(&["ci"]);
    snapshot.checks[0].state = Passed;
    assert!(notified(&mut state, &snapshot));
    snapshot.required = RequiredChecks::Unavailable("timeout".into());
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = req(&["ci"]);
    assert!(!notified(&mut state, &snapshot));
}
#[test]
fn unavailable_requirements_do_not_carry_waiting_to_changed_requirement_or_head() {
    let mut state = CheckWatchState::default();
    let mut snapshot = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = RequiredChecks::PermissionDenied;
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = req(&["lint"]);
    snapshot.checks = vec![gh("lint", Passed, "head1")];
    assert!(!notified(&mut state, &snapshot));
    snapshot.checks[0].state = Pending;
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = RequiredChecks::PermissionDenied;
    snapshot.head_sha = "head2".into();
    assert!(!notified(&mut state, &snapshot));
    snapshot.required = req(&["lint"]);
    snapshot.checks = vec![gh("lint", Passed, "head2")];
    assert!(!notified(&mut state, &snapshot));
}
#[test]
fn late_success_on_old_head_does_not_unlock_new_head() {
    let mut state = CheckWatchState::default();
    let mut old = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
    old.merge_state = GitHubMergeState::Blocked;
    assert!(!notified(&mut state, &old));
    let mut new = old.clone();
    new.head_sha = "head2".into();
    new.checks = vec![gh("ci", Pending, "head2")];
    assert!(!notified(&mut state, &new));
    let mut late = old.clone();
    late.checks = vec![gh("ci", Passed, "head1")];
    let stale = evaluate_watch(&mut state, &late);
    assert!(stale.stale);
    assert!(stale.report.notification.is_none());
    let mut mixed = snap(req(&["ci"]), vec![gh("ci", Passed, "head1")]);
    mixed.checks.push(gh("ci", Pending, "head2"));
    mixed.head_sha = "head2".into();
    let current = evaluate_watch(&mut state, &mixed);
    assert_eq!(gap(&current.report).pending, vec!["ci".to_owned()]);
    assert!(current.report.notification.is_none());
}
#[test]
fn gaps_failures_and_verified_empty_list() {
    let passed = gh("ci", Passed, "head1");
    let denied = snap(RequiredChecks::PermissionDenied, vec![passed.clone()]);
    let report = classify(&denied);
    assert!(matches!(
        gap(&report).reasons.as_slice(),
        [RequiredGapReason::PermissionDenied]
    ));
    assert!(format_required(&report.required).contains("权限不足"));
    assert!(matches!(&report.merge, MergeReadiness::Unknown(_)));
    let unavailable = snap(
        RequiredChecks::Unavailable("rate limited".into()),
        vec![passed.clone()],
    );
    let report = classify(&unavailable);
    assert!(matches!(
        gap(&report).reasons.as_slice(),
        [RequiredGapReason::ListUnavailable(_)]
    ));
    let missing = snap(req(&["ci", "lint"]), vec![passed.clone()]);
    let report = classify(&missing);
    assert_eq!(gap(&report).missing, vec!["lint".to_owned()]);
    assert!(format_required(&report.required).contains("预期检查还没出现：lint"));
    assert!(matches!(&report.merge, MergeReadiness::Blocked(_)));
    let mut unreadable = snap(req(&["ci"]), vec![passed]);
    unreadable.visibility = CheckVisibility::Incomplete("timeout".into());
    let report = classify(&unreadable);
    assert!(matches!(
        gap(&report).reasons.as_slice(),
        [RequiredGapReason::ChecksUnreadable(_)]
    ));
    assert!(matches!(&report.merge, MergeReadiness::Unknown(_)));
    assert!(format_required(&report.required).contains("检查列表读取不完整（timeout）"));
    let failed = snap(req(&["ci"]), vec![gh("ci", Failed, "head1")]);
    let report = classify(&failed);
    assert_eq!(gap(&report).failed, vec!["ci".to_owned()]);
    assert!(matches!(&report.merge, MergeReadiness::Blocked(_)));
    assert!(format_required(&report.required).contains("失败：ci"));
    let none = snap(req(&[]), vec![gh("ci", Failed, "head1")]);
    let mut state = CheckWatchState::default();
    let evaluation = evaluate_watch(&mut state, &none);
    assert_eq!(evaluation.report.required, RequiredOutcome::NotRequired);
    assert!(evaluation.report.notification.is_none());
    assert!(format_required(&evaluation.report.required).contains("已核实"));
}
#[test]
fn bound_apps_and_requirement_changes_never_reuse_prior_notice() {
    let bound = |id| {
        RequiredChecks::Known(vec![RequiredCheck {
            name: "ci".into(),
            app_id: Some(id),
        }])
    };
    let mut observed = gh("ci", Pending, "head1");
    observed.app_id = Some(101);
    let mut snapshot = snap(bound(101), vec![observed]);
    let mut state = CheckWatchState::default();
    assert!(!notified(&mut state, &snapshot));
    snapshot.checks[0].state = Passed;
    assert!(notified(&mut state, &snapshot));
    snapshot.required = bound(202);
    assert!(!notified(&mut state, &snapshot));
    assert!(matches!(
        classify(&snapshot).required,
        RequiredOutcome::Incomplete(_)
    ));
    snapshot.checks[0].app_id = Some(202);
    assert!(notified(&mut state, &snapshot));
    snapshot.required = bound(101);
    assert!(!notified(&mut state, &snapshot));
    snapshot.checks[0].app_id = None;
    assert!(matches!(
        classify(&snapshot).required,
        RequiredOutcome::Incomplete(_)
    ));
    assert!(!notified(&mut state, &snapshot));
}

#[test]
fn any_app_and_multiple_same_name_are_classified_independently() {
    let mut first = gh("ci", Passed, "head1");
    first.app_id = Some(101);
    let mut other = gh("ci", Failed, "head1");
    other.app_id = Some(202);
    let required = RequiredChecks::Known(vec![RequiredCheck {
        name: "ci".into(),
        app_id: Some(101),
    }]);
    let mut snapshot = snap(required, vec![first, other]);
    assert!(matches!(
        classify(&snapshot).required,
        RequiredOutcome::Passed { .. }
    ));
    snapshot.required = req(&["ci"]);
    assert!(matches!(
        classify(&snapshot).required,
        RequiredOutcome::Incomplete(_)
    ));
    snapshot.checks[1].state = Passed;
    assert!(matches!(
        classify(&snapshot).required,
        RequiredOutcome::Passed { .. }
    ));
}

#[test]
fn unreadable_optional_checks_do_not_claim_none_or_ready() {
    let mut snapshot = snap(req(&[]), vec![]);
    snapshot.visibility = CheckVisibility::Incomplete("权限不足".into());
    let report = classify(&snapshot);
    assert_eq!(report.required, RequiredOutcome::NotRequired);
    assert!(matches!(report.merge, MergeReadiness::Unknown(_)));
    let text = format_report(&snapshot, &report);
    assert!(text.contains("需要人工处理：无法确认"));
    assert!(!text.contains("需要人工处理：无\n"));
    snapshot
        .checks
        .push(app("deploy", "example", ActionRequired, "head1"));
    let report = classify(&snapshot);
    let text = format_report(&snapshot, &report);
    assert!(text.contains("deploy"));
    assert!(text.contains("检查列表读取不完整"));
}

#[test]
fn requirement_comparison_ignores_order_but_not_app_identity() {
    assert!(req(&["ci", "lint"]).normalized_names() == req(&["lint", "ci"]).normalized_names());
    let bound = RequiredChecks::Known(vec![RequiredCheck {
        name: "ci".into(),
        app_id: Some(42),
    }]);
    assert!(req(&["ci"]).normalized_names() != bound.normalized_names());
    assert!(req(&["ci"]).normalized_names() != RequiredChecks::PermissionDenied.normalized_names());
}
