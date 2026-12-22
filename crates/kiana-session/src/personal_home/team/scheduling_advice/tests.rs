use super::*;

#[test]
fn ready_branches_require_independent_evidence_and_disjoint_writes() {
    let root = tempfile::tempdir().unwrap();
    super::super::super::prepare(root.path()).unwrap();
    let team = templates().remove(2);
    let run = Run::create(
        root.path(),
        &team,
        team.flows[0].clone(),
        "任务",
        "测试".into(),
    )
    .unwrap();
    let ids: Vec<_> = run.flow.steps.iter().map(|s| s.id.clone()).collect();
    let known = BTreeSet::from(["b".into()]);
    let empty = BTreeSet::new();
    let needed = BTreeSet::from(["a".into(), "b".into(), "c".into()]);
    let make = |index: usize, source: &str| EvidenceBranch {
        step: ids[index].clone(),
        source: source.into(),
        objective: "Verify evidence".into(),
        writes: Some(BTreeSet::from(["one-file".into()])),
        cost: 2,
        estimated_ms: 10,
    };
    let jobs = [make(0, "a"), make(1, "c"), make(2, "b")];
    let advice = parallel_for(&run, &needed, &empty, &empty, &jobs, 4, 2).unwrap();
    assert_eq!(advice.start.len(), 1);
    assert_eq!(advice.reserved_cost, 2);
    assert_eq!(advice.review_steps, [ids[2].clone()]);
    let untouched = parallel_for(
        &run,
        &needed,
        &known,
        &BTreeSet::from(["one-file".into()]),
        &jobs,
        4,
        2,
    )
    .unwrap();
    assert!(untouched.start.is_empty());
    assert!(run.ready(0) && run.ready(1) && !run.ready(2));
    assert!(
        parallel_for(&run, &needed, &empty, &empty, &jobs, 1, 2)
            .unwrap()
            .start
            .is_empty()
    );
}

fn extra() -> SoftDependency {
    SoftDependency {
        expected: "Comparison analysis".into(),
        decision: "Interpretation".into(),
        deadline_ms: 100,
        arrival_estimate_ms: Some(70),
        remaining: 10,
        do_now_cost: 4,
        redo_cost: 3,
        draft_cost: 2,
        local_discardable_draft: true,
        draft_assumption: "Values stay unchanged".into(),
        fallback: "Deliver known values".into(),
    }
}

#[test]
fn soft_options_check_effect_cost_safety_and_deadline() {
    let mut info = extra();
    assert_eq!(
        soft_for(&info, 0).unwrap().action,
        SoftDependencyAction::Draft
    );
    info.local_discardable_draft = false;
    assert_eq!(
        soft_for(&info, 0).unwrap().action,
        SoftDependencyAction::Wait
    );
    assert_eq!(
        soft_for(&info, 100).unwrap().action,
        SoftDependencyAction::DeliverPartial
    );
    info.arrival_estimate_ms = Some(101);
    assert_eq!(
        soft_for(&info, 0).unwrap().action,
        SoftDependencyAction::Proceed
    );
    info.arrival_estimate_ms = Some(70);
    info.decision.clear();
    assert_eq!(
        soft_for(&info, 0).unwrap().action,
        SoftDependencyAction::Proceed
    );
    info.remaining = 2;
    assert_eq!(
        soft_for(&info, 0).unwrap().action,
        SoftDependencyAction::DeliverPartial
    );
}

/// The Python replay consumes this harness result to exercise the same advice
/// functions used by the read-only production entry points.
#[test]
fn export_team_schedule_replay_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    super::super::super::prepare(tmp.path()).unwrap();
    let team = templates().remove(2);
    let mut run = Run::create(
        tmp.path(),
        &team,
        team.flows[0].clone(),
        "任务",
        "测试".into(),
    )
    .unwrap();
    let first = run.flow.steps[0].clone();
    run.stages.truncate(1);
    run.flow.steps.truncate(1);
    let row = [
        ("a1", "a", 4, ""),
        ("b1", "b", 5, ""),
        ("a2", "a", 5, ""),
        ("c1", "c", 4, ""),
    ];
    let evidence = |overlapping| {
        let mut run = run.clone();
        let candidates: Vec<_> = row
            .iter()
            .enumerate()
            .map(|(i, (id, source, duration, path))| {
                let mut spec = first.clone();
                spec.id = (*id).into();
                let mut stage = run.stages[0].clone();
                stage.id = (*id).into();
                if i == 0 {
                    run.stages[0] = stage;
                    run.flow.steps[0] = spec;
                } else {
                    run.stages.push(stage);
                    run.flow.steps.push(spec);
                }
                let write = if overlapping && i < 2 { "report" } else { path };
                EvidenceBranch {
                    step: (*id).into(),
                    source: (*source).into(),
                    objective: "Verify source".into(),
                    writes: Some(
                        (!write.is_empty())
                            .then(|| write.to_string())
                            .into_iter()
                            .collect(),
                    ),
                    cost: 2,
                    estimated_ms: *duration,
                }
            })
            .collect();
        parallel_for(
            &run,
            &BTreeSet::from(["a".into(), "b".into(), "c".into()]),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &candidates,
            10,
            3,
        )
        .unwrap()
        .start
    };
    // Every scenario has the same forecast. The planner cannot inspect
    // future arrival times or whether the late analysis changes the answer.
    let soft: Vec<_> = (0..4)
        .map(|_| {
            let info = SoftDependency {
                expected: "Extra comparison".into(),
                decision: "Conclusion".into(),
                deadline_ms: 6,
                arrival_estimate_ms: Some(4),
                remaining: 6,
                do_now_cost: 3,
                redo_cost: 3,
                draft_cost: 2,
                local_discardable_draft: true,
                draft_assumption: "Format confirmed fields".into(),
                fallback: "Deliver partial".into(),
            };
            format!("{:?}", soft_for(&info, 0).unwrap().action)
        })
        .collect();
    let value =
        json!({"independent": evidence(false), "overlapping": evidence(true), "soft": soft});
    assert_eq!(value["soft"], json!(["Draft", "Draft", "Draft", "Draft"]));
    println!("TEAM_SCHEDULE_ADVICE {}", value);
}
