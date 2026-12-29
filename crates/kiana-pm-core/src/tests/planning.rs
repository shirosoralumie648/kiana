use super::*;

fn plan(value: Value) -> Result<Advice, Error> {
    Advice::parse(
        &json!({"choices":[{"message":{"content":kiana_json::stringify_native(&value)}}]}),
    )
}

#[test]
fn planner_cannot_send_an_envelope_approve_or_add_commands() {
    for proposal in [
        json!({"type":"reply","text":"ok","device":"laptop"}),
        json!({"type":"decide","confirmed":true,"decision":"once"}),
        json!({"type":"dispatch","acceptanceCriteria":["  TESTS_PASSED: make"]}),
        json!({"type":"dispatch","acceptanceCriteria":[]}),
        json!({"type":"dispatch","acceptanceCriteria":["file:a exists"],"access":"execute"}),
    ] {
        assert!(plan(proposal).is_err());
    }
}

#[test]
fn opt_in_planner_is_bounded_and_stale_answers_cannot_change_the_desk() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("laptop", "docs")];
        let prompt = say("task", "检查项目说明");
        let mut desk = Desk::default();
        assert!(desk.planning_request(&prompt, &pool).is_none());
        desk.preferences.model = Some("custom".into());
        for i in 0..10 {
            desk.record(i, "user", "字".repeat(400), None);
        }
        let payload = desk.planning_request(&prompt, &pool).unwrap();
        let context: Value =
            serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(context["recentFirst"].as_array().unwrap().len(), 8);
        assert_eq!(
            context["recentFirst"][0]["text"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            360
        );
        assert!(payload.get("tools").is_none());
        assert!(
            desk.planning_request(&say("plain", "@docs 检查"), &pool)
                .is_none()
        );
        store.save(&desk).await.unwrap();
        let proposal = |revision| {
            Some(Proposal {
                revision,
                advice: plan(
                    json!({"type":"dispatch","acceptanceCriteria":["file:README.md exists"]}),
                )
                .unwrap(),
            })
        };
        apply(&store, &pool, say("greet", "你好"), 12)
            .await
            .unwrap();
        assert_eq!(
            apply_advised(&store, &pool, prompt.clone(), 13, proposal(0))
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let (now, out) = apply_advised(&store, &pool, prompt.clone(), 14, proposal(1))
            .await
            .unwrap();
        assert!(
            out.is_empty(),
            "old criteria-only replies also require confirmation"
        );
        assert_eq!(
            now.tickets[0].attention.as_deref(),
            Some("confirm_dispatch")
        );
        assert_eq!(now.tickets[0].access, Access::Read);
        assert!(now.planning_request(&prompt, &pool).is_none());
        assert!(
            apply_advised(&store, &pool, prompt, 15, proposal(1))
                .await
                .unwrap()
                .1
                .is_empty()
        );
    });
}

#[test]
fn a_full_desk_preserves_live_tickets_and_the_latest_result() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "docs")];
        for i in 0..12 {
            let request=serde_json::from_value(json!({"id":format!("job{i}"),"action":{
                "type":"message","text":"a".repeat(4096),"acceptanceCriteria":vec!["b".repeat(512);8]
            }})).unwrap();
            let (state, _) = apply(&store, &pool, request, i).await.unwrap();
            let id = state.tickets.last().unwrap().task_id.clone();
            confirm_no_time_and_choose(&store, &pool, &id, &format!("confirm{i}"), i).await;
        }
        let task = store.load().await.unwrap().tickets[0].task_id.clone();
        let frame = Frame::TaskResult {
            task_id: task.clone(),
            status: MeshTaskStatus::Failed,
            output: None,
            error_message: None,
        };
        let s = receive(&store, "runner", &frame, 20).await.unwrap();
        assert_eq!(s.tickets.len(), 12);
        assert_eq!(s.ticket(&task).unwrap().state, State::Failed);
    });
}

#[test]
fn deployment_default_model_plans_until_the_user_turns_it_off() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("laptop", "docs")];
        let prompt = say("task", "检查项目说明");
        let desk = Desk::default();
        assert!(desk.planning_request(&prompt, &pool).is_none());
        assert_eq!(
            desk.effective_model(Some("deployed")),
            Some("deployed".into())
        );
        assert!(
            desk.planning_request_for(Some("deployed"), &prompt, &pool)
                .is_some()
        );
        assert!(desk.planning_request_for(None, &prompt, &pool).is_none());
        let mut chosen = Desk::default();
        chosen.preferences.model = Some("custom".into());
        assert_eq!(
            chosen.effective_model(Some("deployed")),
            Some("custom".into())
        );

        let proposal = Proposal {
            revision: 0,
            advice: plan(json!({"type":"dispatch","acceptanceCriteria":["file:README.md exists"]}))
                .unwrap(),
        };
        let (applied, _) =
            apply_advised_for(&store, &pool, prompt, 1, Some(proposal), Some("deployed"))
                .await
                .unwrap();
        assert_eq!(applied.tickets.len(), 1);
        assert!(
            !applied
                .conversation
                .last()
                .unwrap()
                .text
                .contains("当前未启用规划模型")
        );

        let off: Request =
            serde_json::from_value(json!({"id":"off","action":{"type":"model","model":null}}))
                .unwrap();
        let (disabled, _) = apply(&store, &pool, off, 2).await.unwrap();
        assert!(disabled.preferences.model_disabled);
        assert_eq!(disabled.effective_model(Some("deployed")), None);
        let (fallback, _) = apply(&store, &pool, say("fallback", "@docs 检查 README.md"), 3)
            .await
            .unwrap();
        assert!(
            fallback
                .conversation
                .last()
                .unwrap()
                .text
                .contains("当前未启用规划模型")
        );
    });
}

#[test]
fn old_preferences_without_model_disabled_do_not_enable_a_default_planner() {
    let old: Preferences =
        serde_json::from_value(json!({"model":null,"autoRead":false,"project":null})).unwrap();
    assert!(old.model_disabled);
    let mut desk = Desk::default();
    desk.preferences = old;
    assert_eq!(desk.effective_model(Some("deployed")), None);

    let chosen: Preferences =
        serde_json::from_value(json!({"model":"custom","autoRead":false,"project":null})).unwrap();
    assert!(!chosen.model_disabled);
    let mut desk = Desk::default();
    desk.preferences = chosen;
    assert_eq!(
        desk.effective_model(Some("deployed")),
        Some("custom".into())
    );
}

#[test]
fn preferences_round_trip_keeps_model_disabled() {
    let mut preferences = Preferences::default();
    preferences.model_disabled = true;
    let value = serde_json::to_value(&preferences).unwrap();
    assert_eq!(value["modelDisabled"], json!(true));
    let back: Preferences = serde_json::from_value(value).unwrap();
    assert!(back.model_disabled);

    let mut chosen = Preferences::default();
    chosen.model = Some("custom".into());
    let back: Preferences = serde_json::from_value(serde_json::to_value(&chosen).unwrap()).unwrap();
    assert!(!back.model_disabled);
    assert_eq!(back.model.as_deref(), Some("custom"));
}

#[test]
fn chosen_model_snapshot_omits_model_disabled_for_old_readers() {
    let mut chosen = Preferences::default();
    chosen.model = Some("custom".into());
    let value = serde_json::to_value(&chosen).unwrap();
    assert!(value.get("modelDisabled").is_none());

    let fresh = serde_json::to_value(Preferences::default()).unwrap();
    assert_eq!(fresh["modelDisabled"], json!(false));
    let back: Preferences = serde_json::from_value(fresh).unwrap();
    assert!(!back.model_disabled);
}

#[test]
fn explicit_choice_that_is_no_longer_usable_is_treated_as_no_planner() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("laptop", "docs")];
        let prompt = say("task", "检查项目说明");
        let mut desk = Desk::default();
        desk.preferences.model = Some("gone".into());
        store.save(&desk).await.unwrap();
        let proposal = |revision| {
            Some(Proposal {
                revision,
                advice: plan(
                    json!({"type":"dispatch","acceptanceCriteria":["file:README.md exists"]}),
                )
                .unwrap(),
            })
        };
        // Worker 已经把失效的显式偏好解析成 None，core 不能再拿 preferences.model 当有效模型。
        assert_eq!(
            apply_advised_with_model(&store, &pool, prompt.clone(), 1, proposal(0), None)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let (applied, out) = apply_advised_with_model(&store, &pool, prompt, 2, None, None)
            .await
            .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].device, "laptop");
        match &out[0].frame {
            Frame::TaskDispatch(dispatch) => assert_eq!(dispatch.task_id, "pm-task-0"),
            other => panic!("unexpected frame {other:?}"),
        }
        let fallback = applied.ticket("pm-task-0").unwrap();
        assert_eq!(fallback.access, Access::Read);
        assert_eq!(
            fallback.acceptance_criteria,
            vec![kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION]
        );
        assert!(
            applied
                .conversation
                .last()
                .unwrap()
                .text
                .contains("当前未启用规划模型")
        );
        let (planned, _) = apply_advised_with_model(
            &store,
            &pool,
            say("task2", "检查项目说明"),
            3,
            proposal(applied.revision),
            Some("custom"),
        )
        .await
        .unwrap();
        assert_eq!(planned.tickets.len(), 2);
        assert!(
            !planned
                .conversation
                .last()
                .unwrap()
                .text
                .contains("当前未启用规划模型")
        );
    });
}
