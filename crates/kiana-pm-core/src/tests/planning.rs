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
            apply(&store, &pool, request, i).await.unwrap();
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
