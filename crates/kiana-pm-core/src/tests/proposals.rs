use super::*;

fn task(alias: &str, device: &str, access: &str) -> Value {
    json!({"project":alias,"device":device,"objective":format!("检查 {alias}"),
        "access":access,"network":false,"acceptanceCriteria":["file:README.md exists"],
        "reason":"目标项目与设备登记一致"})
}
fn advice(tasks: Vec<Value>) -> Result<Advice, Error> {
    Advice::parse(
        &json!({"choices":[{"message":{"content":kiana_json::stringify_native(
        &json!({"type":"plan","tasks":tasks}))}}]}),
    )
}
fn request(id: &str, action: Value) -> Request {
    serde_json::from_value(json!({"id":id,"action":action})).unwrap()
}
fn setup(auto: bool) -> Memory {
    let store = Memory::default();
    store.0.borrow_mut().preferences.model = Some("fixture".into());
    store.0.borrow_mut().preferences.auto_read = auto;
    store
}
fn pool() -> [Device; 2] {
    let mut billing = device("runner", "billing");
    billing.ceiling.capabilities.push(MeshCapability::Shell);
    billing.ceiling.allow_write = true;
    billing.ceiling.allow_network = true;
    billing
        .ceiling
        .descriptions
        .insert("billing".into(), "发票服务".into());
    [device("laptop", "gallery"), billing]
}
async fn propose(
    store: &Memory,
    pool: &[Device],
    request: Request,
    tasks: Vec<Value>,
) -> (Desk, Vec<Outbound>) {
    let revision = store.load().await.unwrap().revision;
    apply_advised(
        store,
        pool,
        request,
        4,
        Some(Proposal {
            revision,
            advice: advice(tasks).unwrap(),
        }),
    )
    .await
    .unwrap()
}

#[test]
fn one_sentence_two_tickets_and_live_recheck_before_confirmation() {
    block_on(async {
        let store = setup(false);
        let mut pool = pool();
        let ask = say("both", "检查 gallery 的 README，再跑一下 billing 的测试");
        let ctx = store
            .load()
            .await
            .unwrap()
            .planning_request(&ask, &pool)
            .unwrap();
        assert!(
            ctx["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("发票服务")
        );
        let (view, jobs) = propose(
            &store,
            &pool,
            ask,
            vec![
                task("gallery", "laptop", "read"),
                task("billing", "runner", "execute"),
            ],
        )
        .await;
        assert!(jobs.is_empty());
        assert_eq!(view.tickets.len(), 2);
        assert!(
            view.tickets
                .iter()
                .all(|t| t.device.is_none() && t.attention.as_deref() == Some("confirm_dispatch"))
        );
        let confirm = |i: usize, flag: bool| {
            request(
                &format!("pick{i}"),
                json!({"type":"choose","taskId":view.tickets[i].task_id,
            "device":pool[i].id,"project":pool[i].ceiling.projects[0],"confirmed":flag}),
            )
        };
        let read = confirm(0, true);
        let execute = confirm(1, true);
        assert_eq!(
            apply(&store, &pool, confirm(1, false), 5)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let (_, out) = apply(&store, &pool, read.clone(), 6).await.unwrap();
        assert_eq!(out[0].device, "laptop");
        assert!(apply(&store, &pool, read, 7).await.unwrap().1.is_empty());
        pool[1].online = false;
        assert_eq!(
            apply(&store, &pool, execute.clone(), 8).await.unwrap_err(),
            Error::Conflict
        );
        pool[1].online = true;
        let (_, out) = apply(&store, &pool, execute, 9).await.unwrap();
        assert_eq!(out[0].device, "runner");
        let Frame::TaskDispatch(f) = &out[0].frame else {
            panic!("missing dispatch")
        };
        assert!(f.required_capabilities.contains(&MeshCapability::Shell));
        assert_eq!(f.payload.as_ref().unwrap()["project"], "billing");
    })
}

#[test]
fn auto_read_does_not_release_writes_execution_or_network() {
    block_on(async {
        for (access, network) in [
            ("read", false),
            ("write", false),
            ("execute", false),
            ("execute", true),
        ] {
            let mut proposal = task("billing", "runner", access);
            proposal["network"] = json!(network);
            let (desk, out) = propose(
                &setup(true),
                &pool(),
                say("auto", "看看发票服务"),
                vec![proposal],
            )
            .await;
            assert_eq!(!out.is_empty(), access == "read");
            assert_eq!(desk.tickets[0].device.is_some(), access == "read");
        }
    })
}

#[test]
fn invalid_suggestions_are_never_silently_replaced() {
    block_on(async {
        let mut offline = device("offline", "gallery");
        offline.online = false;
        let mut devices = pool().to_vec();
        devices.push(offline);
        for (suggested, access, reason) in [
            ("offline", "read", "suggestion_offline"),
            ("unknown", "read", "suggestion_unknown"),
            ("runner", "read", "suggestion_project"),
            ("laptop", "write", "suggestion_permissions"),
        ] {
            let (view, out) = propose(
                &setup(true),
                &devices,
                say("bad", "检查 gallery"),
                vec![task("gallery", suggested, access)],
            )
            .await;
            assert!(out.is_empty());
            let t = &view.tickets[0];
            assert_eq!(t.attention.as_deref(), Some(reason));
            let plan = t.plan.as_ref().unwrap();
            assert!(plan.suggested_device.is_none());
            assert!(!plan.routing_note.is_empty());
        }
        let mut ask = say("explicit", "检查 gallery");
        if let Action::Message { device, .. } = &mut ask.action {
            *device = Some("laptop".into());
        }
        let (desk, out) = propose(
            &setup(true),
            &devices,
            ask,
            vec![task("gallery", "offline", "read")],
        )
        .await;
        assert_eq!(out[0].device, "laptop");
        assert!(
            desk.tickets[0]
                .plan
                .as_ref()
                .unwrap()
                .routing_note
                .contains("优先")
        );
    })
}

#[test]
fn ambiguous_project_limits_choices_and_rejects_retargeting() {
    block_on(async {
        let store = setup(true);
        let mut devices = pool().to_vec();
        devices.push(device("other", "unrelated"));
        let mut ambiguous = task("", "runner", "read");
        ambiguous["candidateProjects"] = json!(["gallery", "billing"]);
        let (desk, out) = propose(
            &store,
            &devices,
            say("options", "查一下项目说明"),
            vec![ambiguous],
        )
        .await;
        assert!(out.is_empty());
        let view = desk.snapshot(&devices);
        let t = &view["tickets"][0];
        assert_eq!(t["attention"], "choose_project");
        assert_eq!(t["choices"].as_array().unwrap().len(), 2);
        let pick = request(
            "forged",
            json!({"type":"choose","taskId":t["taskId"],"device":"other","project":"unrelated","confirmed":true}),
        );
        assert_eq!(
            apply(&store, &devices, pick, 5).await.unwrap_err(),
            Error::Conflict
        );
    })
}

#[test]
fn planner_rejects_malformed_data_and_unknown_commands() {
    let valid = task("gallery", "laptop", "read");
    for (key, value) in [
        ("command", json!("test")),
        ("confirmed", json!(true)),
        ("network", json!(true)),
        ("project", json!("../src")),
        ("after", json!(["dependency"])),
        ("after", json!(["user_confirmation", "dependency"])),
        ("access", json!("admin")),
        ("acceptanceCriteria", json!(["tests_passed: make"])),
        ("reason", json!("")),
    ] {
        let mut bad = valid.clone();
        bad[key] = value;
        assert_eq!(
            advice(vec![valid.clone(), bad]).unwrap_err(),
            Error::Invalid
        );
    }
    assert!(advice(vec![valid; 9]).is_err());
    assert!(advice(vec![]).is_err());
}

#[test]
fn legacy_routing_explains_no_model_and_settings_round_trip() {
    block_on(async {
        let store = Memory::default();
        let (desk, out) = apply(&store, &pool(), say("normal", "@gallery 检查 README.md"), 1)
            .await
            .unwrap();
        assert_eq!(out[0].device, "laptop");
        assert!(
            desk.conversation
                .last()
                .unwrap()
                .text
                .contains("当前未启用规划模型")
        );
        let (updated, _) = apply(
            &store,
            &pool(),
            request("read", json!({"type":"auto_read","enabled":true})),
            2,
        )
        .await
        .unwrap();
        assert_eq!(updated.snapshot(&pool())["preferences"]["autoRead"], true);
        let mut old = json!(desk);
        old["preferences"]
            .as_object_mut()
            .unwrap()
            .remove("autoRead");
        assert!(
            !serde_json::from_value::<Desk>(old)
                .unwrap()
                .preferences
                .auto_read
        );
    })
}

#[test]
fn brief_accepts_each_spelling_but_never_duplicates_or_missing_criteria() {
    let mut payload = task("gallery", "laptop", "read");
    let checks = payload
        .as_object_mut()
        .unwrap()
        .remove("acceptanceCriteria")
        .unwrap();
    assert!(serde_json::from_value::<WorkProposal>(payload.clone()).is_err());
    payload["acceptance_criteria"] = checks.clone();
    let local: WorkProposal = serde_json::from_value(payload.clone()).unwrap();
    assert_eq!(json!(local)["acceptanceCriteria"], checks);
    payload["acceptanceCriteria"] = checks;
    assert!(serde_json::from_value::<WorkProposal>(payload).is_err());
}

#[test]
fn model_auto_read_preserves_unresolved_time_from_original_request() {
    block_on(async {
        let store = setup(true);
        let devices = pool();
        let request = say("later", "明早八点才开始检查 gallery 的 README");
        let (state, out) = propose(
            &store,
            &devices,
            request,
            vec![task("gallery", "laptop", "read")],
        )
        .await;
        assert!(out.is_empty());
        assert!(state.tickets[0].time_unresolved);
        assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
    });
}

#[test]
fn model_cannot_add_an_unconfirmed_time_to_plain_read() {
    block_on(async {
        let store = setup(true);
        let devices = pool();
        let request = say("model-time", "检查 gallery");
        let mut proposal = task("gallery", "laptop", "read");
        proposal["objective"] = json!("明早八点才开始检查 gallery");
        let (state, out) = propose(&store, &devices, request, vec![proposal]).await;
        assert!(out.is_empty());
        assert!(state.tickets[0].time_unresolved);
        assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
    });
}

#[test]
fn ordinary_replies_and_read_plans_do_not_require_a_time_choice() {
    let devices = [device("laptop", "docs")];
    for text in [
        "你好，你能帮我做什么？",
        "谢谢",
        "docs 这个项目是干什么的？",
        "今天进展怎么样？",
        "把 README 里的错别字改了",
        "帮我看看 docs 项目的 README 写了什么",
        "请在 docs 项目检查 README.md 是否存在",
        "what can you do?",
        "检查 README.md 是否存在",
    ] {
        let mut desk = Desk::default();
        let answer = format!("答复：{text}");
        let reply = Advice::Reply {
            text: answer.clone(),
        };
        let frames = desk
            .command(say("chat", text), &devices, 1, Some(reply))
            .unwrap();
        assert!(frames.is_empty() && desk.tickets.is_empty(), "{text}");
        assert_eq!(desk.conversation.last().unwrap().text, answer);

        desk.preferences.auto_read = true;
        let plan = advice(vec![task("docs", "laptop", "read")]).unwrap();
        let frames = desk
            .command(say("read", text), &devices, 2, Some(plan))
            .unwrap();
        assert_eq!(frames.len(), 1, "{text}");
        assert!(!desk.tickets[0].time_unresolved);
    }
}

#[test]
fn a_reply_never_schedules_work_even_with_a_time() {
    for time in [
        Value::Null,
        json!({"earliestStart":100,"timezone":"Asia/Shanghai"}),
    ] {
        let mut desk = Desk::default();
        let ask = request(
            "chat",
            json!({"type":"message","text":"明早八点做","time":time}),
        );
        let answer = "你想让我做什么？";
        let frames = desk
            .command(
                ask,
                &pool(),
                1,
                Some(Advice::Reply {
                    text: answer.into(),
                }),
            )
            .unwrap();
        assert!(frames.is_empty() && desk.tickets.is_empty());
        assert_eq!(desk.conversation.last().unwrap().text, answer);
    }
}

#[test]
fn wait_condition_and_ambiguous_time_require_confirmation_before_dispatch() {
    block_on(async {
        for (text, wait) in [("明早八点做", false), ("等同步完再跑", true)] {
            let store = setup(true);
            let devices = [device("laptop", "gallery")];
            let mut proposal = task("gallery", "laptop", "read");
            if wait {
                proposal["after"] = json!(["user_confirmation"]);
                proposal["objective"] = json!("同步完成才能检查 gallery");
            }
            let (desk, frames) = propose(&store, &devices, say("hold", text), vec![proposal]).await;
            assert!(frames.is_empty());
            let ticket = &desk.tickets[0];
            assert_eq!(ticket.attention.as_deref(), Some("choose_time"));
            assert!(ticket.time_unresolved);
            if wait {
                assert!(desk.conversation.last().unwrap().text.contains("开始条件"));
            }
            let pick = request(
                "early",
                json!({"type":"choose","taskId":ticket.task_id,"device":"laptop","project":"gallery","confirmed":true}),
            );
            assert_eq!(
                apply(&store, &devices, pick, 5).await.unwrap_err(),
                Error::Conflict
            );
            let (_, frames) =
                confirm_no_time_and_choose(&store, &devices, &ticket.task_id, "release", 6).await;
            assert_eq!(frames.len(), 1);
        }
    });
}

#[test]
fn unmarked_wait_in_request_or_objective_cannot_auto_dispatch() {
    block_on(async {
        for (text, objective) in [
            ("等同步完再跑", "检查 gallery"),
            ("检查 gallery", "等同步完再检查 gallery"),
        ] {
            let mut check = task("gallery", "laptop", "read");
            check["objective"] = json!(objective);
            let (desk, frames) =
                propose(&setup(true), &pool(), say("hold", text), vec![check]).await;
            assert!(frames.is_empty());
            assert_eq!(desk.tickets[0].attention.as_deref(), Some("choose_time"));
            assert!(desk.conversation.last().unwrap().text.contains("开始条件"));
        }
    });
}

#[test]
fn only_marked_task_waits_and_condition_survives_device_selection() {
    block_on(async {
        let store = setup(true);
        let mut devices = pool().to_vec();
        devices.push(device("other", "gallery"));
        let mut dependent = task("gallery", "laptop", "read");
        dependent["device"] = Value::Null;
        dependent["after"] = json!(["user_confirmation"]);
        dependent["objective"] = json!("同步完成才能检查 gallery");
        let (desk, frames) = propose(
            &store,
            &devices,
            say("both", "检查 billing，等同步完再检查 gallery"),
            vec![task("billing", "runner", "read"), dependent],
        )
        .await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].device, "runner");
        let ticket = &desk.tickets[1];
        assert_eq!(ticket.attention.as_deref(), Some("choose_time"));
        assert!(ticket.plan.as_ref().unwrap().suggested_device.is_none());
        let notice = &desk.conversation.last().unwrap().text;
        assert!(
            notice.contains("多台设备") && notice.contains("开始条件"),
            "{notice}"
        );

        let choose = |id, confirmed: bool| {
            request(
                id,
                json!({"type":"choose","taskId":ticket.task_id,
            "device":"laptop","project":"gallery","confirmed":confirmed}),
            )
        };
        assert_eq!(
            apply(&store, &devices, choose("early", true), 5)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let clear = request(
            "time",
            json!({"type":"set_time","taskId":ticket.task_id,"time":null,"confirmed":true}),
        );
        let (updated, frames) = apply(&store, &devices, clear, 6).await.unwrap();
        assert!(frames.is_empty());
        let pending = updated.ticket(&ticket.task_id).unwrap();
        assert_eq!(pending.attention.as_deref(), Some("confirm_dispatch"));
        assert!(
            pending
                .plan
                .as_ref()
                .unwrap()
                .routing_note
                .contains("开始条件")
        );
        assert_eq!(
            apply(&store, &devices, choose("unconfirmed", false), 7)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let (_, frames) = apply(&store, &devices, choose("ready", true), 8)
            .await
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].device, "laptop");
    });
}
