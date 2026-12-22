use super::*;

fn configured() -> Team {
    let mut team = templates().remove(2);
    let flow = &mut team.flows[0];
    for (i, id) in ["detail", "map"].into_iter().enumerate() {
        flow.steps[i].instruction.push_str(&format!(
            "\n[team-provides] {{\"id\":\"{id}\",\"version\":2,\"fields\":[\"region\"]}}"
        ));
    }
    for (i, id) in ["detail", "map"].into_iter().enumerate() {
        let source = flow.steps[i].id.clone();
        flow.steps[2].instruction.push_str(&format!(
            "\n[team-requires] {{\"step\":\"{source}\",\"artifact\":\"{id}\",\"version\":2,\"fields\":[\"region\"],\"timeoutSeconds\":1,\"onTimeout\":\"humanReview\"}}"));
    }
    team
}

fn artifact(id: &str, version: u32, field: &str) -> String {
    kiana_json::stringify_native(
        &json!({"artifact":id,"version":version,"rows":[{(field):"east"}]}),
    )
}

#[test]
fn contract_checks_declaring_steps_and_explicit_fields() {
    let mut team = configured();
    team.validate().unwrap();
    team.flows[0].steps[0].instruction = team.flows[0].steps[0]
        .instruction
        .replace("region", "country");
    assert!(team.validate().unwrap_err().contains("不一致"));
}

#[test]
fn persisted_input_status_blocks_attempts_and_owner_supply_recovers_only_the_latest_version() {
    let desk = tempfile::tempdir().unwrap();
    let root = desk.path();
    super::super::super::prepare(root).unwrap();
    for (left, right, state) in [
        (
            artifact("detail", 2, "region"),
            artifact("map", 2, "region"),
            "ready",
        ),
        (
            artifact("detail", 1, "region"),
            artifact("map", 2, "region"),
            "versionMismatch",
        ),
        (
            artifact("detail", 2, "summary"),
            artifact("map", 2, "region"),
            "checkFailed",
        ),
        (
            artifact("detail", 2, "region"),
            "Upstream reports complete".into(),
            "checkNotCovered",
        ),
    ] {
        let team = configured();
        let flow = team.flows[0].clone();
        let (team_id, flow_id) = (team.id.clone(), flow.id.clone());
        let run = Board::update(root, None, |board| {
            if board.team(&team_id).is_err() {
                board.apply(root, Action::SaveTeam { team })?;
            }
            let run = board.apply(
                root,
                Action::Start {
                    team: team_id,
                    flow: flow_id,
                    goal: "对照地区".into(),
                },
            )?;
            let work = board.run_mut(&run)?;
            for (index, body) in [left, right].into_iter().enumerate() {
                work.start(index)?;
                work.deliver(index, body, 3, "draft")?;
            }
            Ok(run)
        })
        .unwrap();
        let board = Board::read(root).unwrap();
        let work = board.run(&run).unwrap();
        let join = work.stages[2].id.clone();
        let ready = state == "ready";
        let mut blocked_attempts = 0;
        let mut readiness_ms = 0;
        let inspected = work.required_input_view(2, work.updated + 2000).unwrap();
        assert_eq!(work.ready(2), ready);
        if state == "checkNotCovered" {
            assert_eq!(inspected[0]["state"], "ready");
            assert_eq!(inspected[1]["state"], state);
        } else {
            assert_eq!(inspected[0]["state"], state);
        }
        if !ready {
            assert!(
                inspected
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["timeout"] == "humanReview")
            );
            let before = std::time::Instant::now();
            blocked_attempts = Board::update(root, None, |board| {
                let claimed = board.claim(root, 1)?.len();
                assert_eq!(claimed, 0);
                let work = board.run_mut(&run)?;
                assert!(work.start(2).is_err());
                assert_eq!(work.stages[2].attempt, 0);
                Ok(claimed)
            })
            .unwrap();
            let owner_view = Board::read(root).unwrap();
            let source_index = usize::from(state == "checkNotCovered");
            let body = json!({
                "revision":owner_view.revision,"run":run,"step":work.stages[source_index].id,
                "attempt":1,"artifact":serde_json::from_str::<Value>(&artifact(
                    if source_index==0 {"detail"} else {"map"},2,"region")).unwrap()
            });
            let response = local_command(
                root,
                &["input-supply", &kiana_json::stringify_native(&body)],
            )
            .unwrap();
            assert!(response.contains("已补交"));
            assert!(
                local_command(
                    root,
                    &["input-supply", &kiana_json::stringify_native(&body)]
                )
                .is_err()
            );
            let persisted = Board::read(root).unwrap();
            let revised = persisted.run(&run).unwrap();
            assert_eq!(revised.stages[source_index].output().unwrap().attempt, 2);
            assert!(revised.stages[source_index].deliveries[0].superseded);
            assert!(revised.ready(2));
            readiness_ms = before.elapsed().as_millis();
        }
        let show = local_command(root, &["input-readiness", &run, &join]).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&show).unwrap()[0]["state"],
            "ready"
        );
        Board::update(root, None, |board| {
            assert_eq!(board.claim(root, 1)?.len(), 1);
            let work = board.run_mut(&run)?;
            assert_eq!(work.stages[2].attempt, 1);
            work.deliver(2, "地区对照完成".into(), 3, "draft")?;
            Ok(())
        })
        .unwrap();
        println!(
            "state={state} blocked_attempts={blocked_attempts} recovery_fixture_ms={readiness_ms} provider_calls=0"
        );
    }
}
