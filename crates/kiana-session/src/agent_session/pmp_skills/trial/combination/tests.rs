use super::*;

fn environment() -> Binding {
    Binding {
        provider: "fixture".into(),
        endpoint: "a".repeat(64),
        model: "local".into(),
        release: "test".into(),
        detailed: true,
        tools: Default::default(),
        contract: "b".repeat(64),
        thinking: Some(crate::work_d2::EffectiveThinking::Low),
    }
}

fn version(board: &mut Board, entry: Entry, binding: &Binding, approved: bool) -> u64 {
    board.propose(entry, vec![], binding, None);
    let v = board.versions.last_mut().unwrap();
    let id = v.id;
    v.score = Some(Score {
        fixed: 2,
        broken: 0,
        tasks: 3,
        revision: v.revision(),
        receipts: vec!["fixture".into(); 3],
        pairs: vec![],
    });
    if approved {
        board.approve(id, binding).unwrap()
    }
    id
}

fn answer(steps: &[&str]) -> Answer {
    Answer {
        text: kiana_json::stringify_native(&json!({"steps":steps})),
        tokens: 4,
        billed: None,
    }
}

#[tokio::test]
async fn paired_host_receipts_distinguish_regression_unchanged_and_improvement() {
    let env = environment();
    let mut board = Board::default();
    let first = version(&mut board, Entry::Flow, &env, true);
    let next = version(&mut board, Entry::Change, &env, false);
    let candidate = board.get(next).unwrap();
    let original = json!(board);
    assert!(candidate.evaluated() && board.get(first).unwrap().evaluated());
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(dir.path());
    let ok = &[
        "stop_wait",
        "small_check",
        "fingerprint",
        "review",
        "reassign",
    ][..];
    let bad = &["stop_wait", "small_check", "review", "reassign"][..];
    for (a, b, want) in [(ok, bad, (0, 1)), (ok, ok, (0, 0)), (bad, ok, (1, 0))] {
        let mut plan = prepare(&board, candidate, &env).unwrap();
        assert_eq!(plan.tasks.len(), 1);
        let current = crate::personal_home::team::sub_pm_instructions();
        assert_eq!(plan.baseline, planner_rules(current, board.active(&env)));
        assert_eq!(
            plan.baseline.replacen(
                &pmp::instructions(&[Entry::Change.update().skill()]),
                &pmp::instructions_with(
                    &[Entry::Change.update().skill()],
                    &[(Entry::Change.update(), true)]
                ),
                1
            ),
            plan.revised
        );
        assert!(plan.revised.contains(&board.get(first).unwrap().rule()));
        let mut journal =
            audit::Attempt::start(&repo, audit::Manifest::new(candidate, &plan, "low".into()))
                .unwrap();
        let library = bound_library(candidate, &plan.tasks, "separate-training").unwrap();
        let (library, record) = verify_pair(
            library,
            next,
            Pair {
                case: plan.tasks.remove(0),
                baseline: answer(a),
                revised: answer(b),
            },
        )
        .await
        .unwrap();
        let counts = library.get(next).unwrap().comparisons();
        assert_eq!(counts, want);
        if want.1 == 1 {
            assert_eq!(record.deviations[1].as_deref(), Some("缺少 fingerprint"));
        }
        let receipts = vec![format!(
            "{} · {} / {}",
            record.task, record.baseline.id, record.candidate.id
        )];
        let pairs = vec![record.result().unwrap()];
        journal.pair(record).unwrap();
        journal
            .finish(&Score {
                fixed: counts.0,
                broken: counts.1,
                tasks: 1,
                revision: candidate.revision(),
                receipts,
                pairs,
            })
            .unwrap();
    }
    let replay = audit::report(&repo, Some(next)).unwrap();
    assert!(replay.contains("组合") && replay.contains("缺少 fingerprint"));
    assert_eq!(json!(board), original);
}

#[test]
fn rejects_single_entries_reused_holdouts_changed_bindings_and_losing_candidates() {
    let env = environment();
    let mut board = Board::default();
    let change = version(&mut board, Entry::Change, &env, false);
    assert!(prepare(&board, board.get(change).unwrap(), &env).is_err());
    let flow = version(&mut board, Entry::Flow, &env, true);
    let original = board.get(change).unwrap().clone();
    let plan = prepare(&board, &original, &env).unwrap();
    assert!(separate(&plan.tasks, [plan.tasks[0].id.as_str()].into_iter()).is_err());
    assert!(separate(&cases(Entry::Change), std::iter::empty()).is_err());
    let mut drift = env.clone();
    drift.model = "other".into();
    assert!(
        unchanged(
            &original,
            &plan.activated,
            Some(&board),
            Some(&drift),
            "low",
            "low"
        )
        .is_err()
    );
    assert!(
        unchanged(
            &original,
            &plan.activated,
            Some(&board),
            Some(&env),
            "low",
            "high"
        )
        .is_err()
    );
    board.approve(change, &env).unwrap();
    let losing = version(&mut board, Entry::Change, &env, false);
    assert!(
        prepare(&board, board.get(losing).unwrap(), &env)
            .err()
            .unwrap()
            .contains("不会生效")
    );
    board.rollback(flow).unwrap();
    assert!(
        unchanged(
            &original,
            &plan.activated,
            Some(&board),
            Some(&env),
            "low",
            "low"
        )
        .is_err()
    );
    assert!(prepare(&board, board.get(flow).unwrap(), &env).is_err());
}

#[test]
fn all_combinations_have_fresh_tasks_and_only_expose_fixed_deviations() {
    let env = environment();
    for candidate_entry in [Entry::Flow, Entry::Change, Entry::Team, Entry::Package] {
        let mut board = Board::default();
        for entry in [Entry::Flow, Entry::Change, Entry::Team, Entry::Package] {
            if entry != candidate_entry {
                version(&mut board, entry, &env, true);
            }
        }
        let id = version(&mut board, candidate_entry, &env, false);
        let plan = prepare(&board, board.get(id).unwrap(), &env).unwrap();
        assert_eq!(plan.tasks.len(), 3);
        for task in &plan.tasks {
            assert!(frozen::deviation(&answer(task.expected).text, task.expected).is_none());
            assert!(
                !frozen::deviation("private", task.expected)
                    .unwrap()
                    .contains("private")
            );
        }
    }
}
