use super::*;
use kiana_session_core::session_manager::{CustomEntry, CustomEntryType, SessionEntry};

fn custom(data: Value) -> SessionEntry {
    SessionEntry::Custom(CustomEntry {
        kind: CustomEntryType::Marker,
        custom_type: GOAL_STATE_ENTRY.to_string(),
        data: Some(data),
        id: "e1".to_string(),
        parent_id: None,
        timestamp: "0".to_string(),
    })
}

fn sample_state(revision: u64) -> SessionGoalState {
    let mut state = SessionGoalState::new("所有测试通过，不许改测试", 1000);
    state.revision = revision;
    state
}

#[test]
fn fold_takes_the_latest_revision() {
    let first = sample_state(1);
    let mut second = sample_state(2);
    second.round = 3;
    let entries = vec![
        custom(entry_data(&first).unwrap()),
        custom(entry_data(&second).unwrap()),
    ];
    let folded = fold(&entries);
    assert_eq!(folded.round, 3);
    assert_eq!(folded.revision, 2);
}

#[test]
fn fold_ignores_invalid_and_old_versions() {
    let newer = sample_state(5);
    let old = sample_state(2);
    let mut wrong_version = entry_data(&sample_state(9)).unwrap();
    wrong_version["schemaVersion"] = json!(99);
    let entries = vec![
        custom(entry_data(&newer).unwrap()),
        custom(wrong_version),
        custom(entry_data(&old).unwrap()),
        custom(json!({"schemaVersion": 1})),
    ];
    let folded = fold(&entries);
    assert_eq!(folded.revision, 5);
    assert_eq!(folded.round, newer.round);
}

#[test]
fn parse_objective_splits_requirements_and_constraints() {
    let (requirements, constraints, protected) =
        parse_objective("所有测试通过，改动不超过 20 个文件，不许改测试");
    assert_eq!(requirements.len(), 2);
    assert_eq!(requirements[0].text, "所有测试通过");
    assert_eq!(requirements[1].text, "改动不超过 20 个文件");
    assert_eq!(constraints, vec!["不许改测试".to_string()]);
    assert!(protected.contains(&"tests/**".to_string()));
    assert!(is_test_path("crates/foo/tests/bar.rs"));
    assert!(!is_test_path("crates/foo/src/lib.rs"));
}

#[test]
fn parse_objective_extracts_check_command() {
    let (requirements, _, _) = parse_objective("测试通过 [check: python3 -m pytest -q]");
    assert_eq!(requirements.len(), 1);
    let check = requirements[0].check.as_ref().expect("check");
    assert_eq!(check.command, "python3 -m pytest -q");
}

#[test]
fn parse_objective_preserves_check_delimiters_and_extracts_all_forms() {
    let cases = [
        (
            "测试通过 [check: cargo test -q --name a,b;c]，随后汇报",
            "测试通过 [check: cargo test -q --name a,b;c]",
            "cargo test -q --name a,b;c",
        ),
        (
            "测试通过 [检查: cargo test -q --name a,b;c]，随后汇报",
            "测试通过 [检查: cargo test -q --name a,b;c]",
            "cargo test -q --name a,b;c",
        ),
        (
            "测试通过【check: cargo test -q --name a,b;c】,随后汇报",
            "测试通过【check: cargo test -q --name a,b;c】",
            "cargo test -q --name a,b;c",
        ),
        (
            "测试通过 `cargo test -q --name a,b;c`，随后汇报",
            "测试通过 `cargo test -q --name a,b;c`",
            "cargo test -q --name a,b;c",
        ),
    ];

    for (objective, expected_text, expected_command) in cases {
        let (requirements, _, _) = parse_objective(objective);
        assert_eq!(requirements.len(), 2, "{objective}");
        assert_eq!(requirements[0].text, expected_text, "{objective}");
        assert_eq!(
            requirements[0]
                .check
                .as_ref()
                .map(|check| check.command.as_str()),
            Some(expected_command),
            "{objective}"
        );
        assert_eq!(requirements[1].text, "随后汇报", "{objective}");
    }
}

#[test]
fn budget_stop_checks_rounds_time_and_cost() {
    let mut state = SessionGoalState::new("目标", 1000);
    state.max_rounds = 2;
    assert_eq!(state.budget_stop(1000), None);
    state.round = 2;
    assert_eq!(state.budget_stop(1000), Some(GoalStopReason::Rounds));
    state.round = 1;
    state.max_wall_clock_ms = 100;
    assert_eq!(state.budget_stop(1100), Some(GoalStopReason::Time));
    state.max_wall_clock_ms = 1_000_000;
    state.spent_usd = 6.0;
    state.max_cost_usd = 5.0;
    assert_eq!(state.budget_stop(1000), Some(GoalStopReason::Cost));
}

#[test]
fn near_limit_warns_at_eighty_percent() {
    let mut state = SessionGoalState::new("目标", 1000);
    state.max_cost_usd = 10.0;
    state.spent_usd = 7.9;
    assert!(!state.near_limit(1000));
    state.spent_usd = 8.0;
    assert!(state.near_limit(1000));
}

#[test]
fn stalled_after_three_rounds_without_progress() {
    let mut state = SessionGoalState::new("目标", 1000);
    state.round = 1;
    state.last_progress_round = 0;
    assert!(!state.stalled());
    state.round = 3;
    assert!(state.stalled());
    let evidence = vec![GoalEvidence {
        requirement_id: "r1".to_string(),
        round: 3,
        passed: true,
        source: GoalEvidenceSource::Auto,
        detail: "ok".to_string(),
    }];
    assert!(state.record_evidence(evidence, 2000, None));
    assert_eq!(state.last_progress_round, 3);
    assert!(!state.stalled());
}

#[test]
fn record_evidence_marks_verified_and_clears_on_failure() {
    let mut state = SessionGoalState::new("所有测试通过", 1000);
    let id = state.requirements[0].id.clone();
    let passed = vec![GoalEvidence {
        requirement_id: id.clone(),
        round: 1,
        passed: true,
        source: GoalEvidenceSource::Auto,
        detail: "exit 0".to_string(),
    }];
    state.record_evidence(passed, 2000, None);
    assert!(state.verified.contains(&id));
    let failed = vec![GoalEvidence {
        requirement_id: id.clone(),
        round: 2,
        passed: false,
        source: GoalEvidenceSource::Auto,
        detail: "exit 1".to_string(),
    }];
    state.record_evidence(failed, 3000, None);
    assert!(!state.verified.contains(&id));
    assert!(!state.all_requirements_passed());
}

#[test]
fn protected_violations_report_every_protected_change() {
    let state = SessionGoalState::new("所有测试通过，不许改测试", 1000);
    let changed = vec![
        "tests/old.rs".to_string(),
        "tests/new.rs".to_string(),
        "src/lib.rs".to_string(),
    ];
    let violations = protected_violations(&state, &changed);
    assert_eq!(
        violations,
        vec!["tests/old.rs".to_string(), "tests/new.rs".to_string()]
    );
}

#[test]
fn protected_violation_blocks_completion() {
    let mut state = SessionGoalState::new("所有测试通过，不许改测试", 1000);
    for requirement in &state.requirements {
        state.verified.push(requirement.id.clone());
    }
    assert!(state.all_requirements_passed());
    state.protected_violations = vec!["tests/old.rs".to_string()];
    assert!(!state.all_requirements_passed());
}

#[test]
fn checks_need_confirmation_before_running() {
    let mut state = SessionGoalState::new("测试通过 [check: cargo test]", 1000);
    assert!(state.has_unconfirmed_checks());
    state.checks_confirmed = true;
    assert!(!state.has_unconfirmed_checks());
    let plain = SessionGoalState::new("所有测试通过", 1000);
    assert!(!plain.has_unconfirmed_checks());
}

#[test]
fn parse_draft_reads_requirements_and_checks() {
    let text = r#"{"requirements":[{"text":"测试全过","check":"cargo test"},{"text":"文档更新","check":null}]}"#;
    let requirements = parse_draft(text).expect("draft");
    assert_eq!(requirements.len(), 2);
    assert_eq!(requirements[0].id, "r1");
    assert_eq!(
        requirements[0].check.as_ref().unwrap().command,
        "cargo test"
    );
    assert!(requirements[1].check.is_none());
    assert!(parse_draft("not json").is_none());
}

#[test]
fn changed_paths_parses_porcelain() {
    let porcelain = " M src/lib.rs\n?? tests/new.rs\nR  old.rs -> src/renamed.rs\n";
    assert_eq!(
        changed_paths(porcelain),
        vec![
            "src/lib.rs".to_string(),
            "tests/new.rs".to_string(),
            "src/renamed.rs".to_string()
        ]
    );
}

#[test]
fn final_report_lists_each_requirement_with_evidence() {
    let mut state = SessionGoalState::new("所有测试通过，不许改测试", 1000);
    let id = state.requirements[0].id.clone();
    state.record_evidence(
        vec![GoalEvidence {
            requirement_id: id,
            round: 1,
            passed: false,
            source: GoalEvidenceSource::Auto,
            detail: "自动检查：`pytest` 退出码 Some(1)".to_string(),
        }],
        2000,
        None,
    );
    state.status = GoalStatus::Stopped;
    state.stop_reason = Some(GoalStopReason::NoProgress);
    let report = state.build_final_report();
    assert!(report.contains("所有测试通过"));
    assert!(report.contains("没做到"));
    assert!(report.contains("自动检查"));
    assert!(report.contains("连续几轮没有进展"));
}

#[test]
fn parse_draft_reads_expect_output() {
    let text = r#"{"requirements":[{"text":"测试全过","check":"cargo test","expectOutput":"test result: ok"}]}"#;
    let requirements = parse_draft(text).expect("draft");
    let check = requirements[0].check.as_ref().expect("check");
    assert_eq!(check.expect_output.as_deref(), Some("test result: ok"));
    let blank =
        r#"{"requirements":[{"text":"测试全过","check":"cargo test","expectOutput":"  "}]}"#;
    assert!(
        parse_draft(blank).expect("draft")[0]
            .check
            .as_ref()
            .unwrap()
            .expect_output
            .is_none()
    );
}

#[test]
fn merge_draft_requirements_keeps_explicit_local_checks() {
    let (local, _, _) = parse_objective("测试通过 [check: cargo test]");
    let drafted = vec![GoalRequirement {
        id: "r1".to_string(),
        text: "所有测试通过".to_string(),
        check: Some(GoalCheck {
            command: "pytest".to_string(),
            expect_output: None,
        }),
    }];
    let merged = merge_draft_requirements(&local, drafted);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].check.as_ref().unwrap().command, "cargo test");
}

#[test]
fn merge_draft_requirements_appends_missing_local_check() {
    let (local, _, _) = parse_objective("测试通过 [check: cargo test]");
    let drafted = vec![GoalRequirement {
        id: "r1".to_string(),
        text: "写文档".to_string(),
        check: None,
    }];
    let merged = merge_draft_requirements(&local, drafted);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[1].check.as_ref().unwrap().command, "cargo test");
}

#[test]
fn aux_cost_counts_toward_spent() {
    let mut state = SessionGoalState::new("目标", 1000);
    state.set_cost_baseline(10.0);
    state.record_spent(10.5);
    assert!((state.spent_usd - 0.5).abs() < 1e-9);
    state.add_aux_cost(0.25);
    assert!((state.spent_usd - 0.75).abs() < 1e-9);
    state.record_spent(11.0);
    assert!((state.spent_usd - 1.25).abs() < 1e-9);
    state.add_aux_cost(f64::NAN);
    assert!((state.spent_usd - 1.25).abs() < 1e-9);
}

#[test]
fn protected_violations_work_without_git() {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "original").unwrap();
    assert!(goal_git_snapshot(dir.path()).is_none());
    let mut state = SessionGoalState::new("所有测试通过，不许改测试", 1000);
    state.protected_paths = vec!["notes.txt".to_string()];
    state.protected_baseline = Some(GoalProtectedBaseline {
        head: None,
        changed: Vec::new(),
        hashes: protected_hashes(&state, dir.path()),
    });
    assert_eq!(
        current_protected_violations(&state, dir.path()),
        Vec::<String>::new()
    );
    std::fs::write(dir.path().join("notes.txt"), "changed").unwrap();
    assert_eq!(
        current_protected_violations(&state, dir.path()),
        vec!["notes.txt".to_string()]
    );
}

#[test]
fn record_evidence_treats_file_change_as_progress() {
    let mut state = SessionGoalState::new("所有测试通过", 1000);
    let id = state.requirements[0].id.clone();
    state.last_git_state = Some("head:base".to_string());
    for round in 1..=3 {
        state.round = round;
        let evidence = vec![GoalEvidence {
            requirement_id: id.clone(),
            round,
            passed: false,
            source: GoalEvidenceSource::Auto,
            detail: "exit 1".to_string(),
        }];
        let fingerprint = format!("head:{round}");
        assert!(state.record_evidence(evidence, 1000 + i64::from(round), Some(&fingerprint)));
    }
    assert!(!state.stalled());
}

#[test]
fn record_evidence_without_change_or_new_pass_stalls() {
    let mut state = SessionGoalState::new("所有测试通过", 1000);
    let id = state.requirements[0].id.clone();
    state.last_git_state = Some("head:base".to_string());
    for round in 1..=3 {
        state.round = round;
        let evidence = vec![GoalEvidence {
            requirement_id: id.clone(),
            round,
            passed: false,
            source: GoalEvidenceSource::Auto,
            detail: "exit 1".to_string(),
        }];
        assert!(!state.record_evidence(evidence, 1000 + i64::from(round), Some("head:base")));
    }
    assert!(state.stalled());
}

#[test]
fn environment_stop_message_explains_missing_key_and_auth() {
    let missing = environment_stop_message(Some("anthropic"), false, None).expect("missing");
    assert!(missing.contains("anthropic"));
    assert!(missing.contains("/login"));
    let auth = environment_stop_message(Some("anthropic"), true, Some("HTTP 401: invalid api key"))
        .expect("auth");
    assert!(auth.contains("API 密钥无效"));
    let offline =
        environment_stop_message(Some("anthropic"), true, Some("HTTP 404: model not found"))
            .expect("offline");
    assert!(offline.contains("模型不可用"));
    assert!(environment_stop_message(Some("anthropic"), true, Some("connection reset")).is_none());
}
