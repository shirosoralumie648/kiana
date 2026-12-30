use super::*;

#[test]
fn live_receipts_disambiguate_a_new_ticket_but_missing_or_cleared_history_cannot() {
    block_on(async {
        let store = Memory::default();
        let choices = [device("first", "gallery"), device("second", "gallery")];
        for (d, device) in choices.iter().enumerate() {
            for i in 0..3 {
                let id = format!("sample-{d}-{i}");
                let now = 10 * d as u64 + 2 * i + 1;
                let request = say(&id, "@gallery 测试 README.md 是否存在");
                let (_, frames) = apply(&store, std::slice::from_ref(device), request, now)
                    .await
                    .unwrap();
                assert_eq!(frames.len(), 1);
                let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
                let status = if d == 0 { "failed" } else { "passed" };
                let frame = Frame::TaskResult {
                    task_id,
                    status: MeshTaskStatus::Completed,
                    output: Some(
                        json!({"ticketId":id,"state":if d==0{"needs_review"}else{"accepted"},
                        "receipt":{"workId":now,"runId":format!("run-{id}"),"checks":status,
                        "checkResults":[{"family":"file_exists","status":status}]}}),
                    ),
                    error_message: None,
                };
                receive(&store, &device.id, &frame, now + 1).await.unwrap();
            }
        }
        let request = |id: &str| say(id, "@gallery 测试 README.md 是否存在");
        let (desk, frames) = apply(&store, &choices, request("chosen"), 30)
            .await
            .unwrap();
        assert_eq!(desk.outcomes().len(), 6, "{:?}", desk.tickets[0]);
        assert_eq!(frames[0].device, "second");
        let in_flight = desk.tickets.last().unwrap().task_id.clone();
        let saved = store.0.borrow_mut().tickets[0].receipt.take();
        let (desk, frames) = apply(&store, &choices, request("missing"), 31)
            .await
            .unwrap();
        assert!(frames.is_empty());
        assert_eq!(desk.outcomes().len(), 5);
        store.0.borrow_mut().tickets[0].receipt = saved;
        let clear = Request {
            id: "reset".into(),
            action: Action::ClearHistory {
                project: "gallery".into(),
                confirmed: true,
            },
        };
        let (desk, _) = apply(&store, &choices, clear, 32).await.unwrap();
        assert!(desk.outcomes().is_empty());
        assert!(desk.tickets[0].receipt.is_some());
        let old_task = desk.tickets[0].task_id.clone();
        let action = json!({"type":"review","taskId":old_task,"decision":"accept","confirmed":true,"actor":"alice","actorKind":"browser"});
        let (desk, _) = apply(
            &store,
            &choices,
            Request {
                id: "after-clear-review".into(),
                action: serde_json::from_value(action).unwrap(),
            },
            33,
        )
        .await
        .unwrap();
        assert!(desk.outcomes().is_empty());
        assert!(desk.ticket(&old_task).unwrap().receipt.is_some());
        assert!(
            apply(&store, &choices, request("after"), 34)
                .await
                .unwrap()
                .1
                .is_empty()
        );
        let late = Frame::TaskResult {
            task_id: in_flight,
            status: MeshTaskStatus::Completed,
            output: Some(json!({"ticketId":"late","state":"accepted",
                "receipt":{"workId":30,"runId":"late-run","checks":"passed",
                    "checkResults":[{"family":"file_exists","status":"passed"}]}})),
            error_message: None,
        };
        let desk = receive(&store, "second", &late, 35).await.unwrap();
        assert!(desk.outcomes().is_empty());
        let (_, frames) = apply(&store, &choices[..1], request("fresh"), 36)
            .await
            .unwrap();
        assert_eq!(frames.len(), 1);
        let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
        let frame = Frame::TaskResult {
            task_id,
            status: MeshTaskStatus::Completed,
            output: Some(json!({"ticketId":"fresh","state":"accepted",
                "receipt":{"workId":36,"runId":"fresh-run","checks":"passed",
                    "checkResults":[{"family":"file_exists","status":"passed"}]}})),
            error_message: None,
        };
        let desk = receive(&store, "first", &frame, 37).await.unwrap();
        assert_eq!(desk.outcomes().len(), 1);
        assert!(desk.outcomes()[0].passed);
        for (i, now) in [32, 30].into_iter().enumerate() {
            let id = format!("post-reset-clock-{i}");
            let (_, sent) = apply(&store, &choices[..1], request(&id), now)
                .await
                .unwrap();
            assert_eq!(sent.len(), 1);
            let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
            let result = Frame::TaskResult {
                task_id,
                status: MeshTaskStatus::Completed,
                output: Some(json!({"ticketId":id,"state":"accepted", "receipt":{
                    "workId":80+i,"runId":format!("clock-{i}"),"checks":"passed",
                    "checkResults":[{"family":"file_exists","status":"passed"}]}})),
                error_message: None,
            };
            let desk = receive(&store, "first", &result, now).await.unwrap();
            assert_eq!(desk.outcomes().len(), i + 2);
        }
    });
}

#[test]
fn manual_accept_keeps_independent_results_and_routing() {
    block_on(async {
        let store = Memory::default();
        let choices = [device("first", "gallery"), device("second", "gallery")];
        let mut failed = Vec::new();
        for (d, device) in choices.iter().enumerate() {
            for i in 0..3 {
                let id = format!("review-sample-{d}-{i}");
                let now = 1 + 10 * d as u64 + 2 * i;
                let (_, frames) = apply(
                    &store,
                    std::slice::from_ref(device),
                    say(&id, "@gallery 测试 README.md 是否存在"),
                    now,
                )
                .await
                .unwrap();
                assert_eq!(frames.len(), 1);
                let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
                let passed = if d == 0 { i == 0 } else { i < 2 };
                let status = if passed { "passed" } else { "failed" };
                let frame = Frame::TaskResult {
                    task_id: task_id.clone(),
                    status: MeshTaskStatus::Completed,
                    output: Some(
                        json!({"ticketId":id,"state":if passed {"accepted"} else {"needs_review"},
                        "receipt":{"workId":now,"runId":format!("run-{id}"),"checks":status,
                        "checkResults":[{"family":"file_exists","status":status}]}}),
                    ),
                    error_message: None,
                };
                receive(&store, &device.id, &frame, now + 1).await.unwrap();
                if d == 0 && !passed {
                    failed.push(task_id);
                }
            }
        }
        let (_, before) = apply(
            &store,
            &choices,
            say("before-review", "@gallery 测试 README.md 是否存在"),
            30,
        )
        .await
        .unwrap();
        assert_eq!(before[0].device, "second");
        for (i, task_id) in failed.iter().enumerate() {
            let action = json!({"type":"review","taskId":task_id,"decision":"accept","confirmed":true,"actor":"alice","actorKind":"browser"});
            let request = Request {
                id: format!("accept-{i}"),
                action: serde_json::from_value(action).unwrap(),
            };
            let (desk, _) = apply(&store, &choices, request, 31 + i as u64)
                .await
                .unwrap();
            let ticket = desk.ticket(task_id).unwrap();
            assert_eq!(ticket.state, State::AcceptedManual);
            assert_eq!(ticket.receipt.as_ref().unwrap()["checks"], "failed");
            assert!(!ticket.manual_review.as_ref().unwrap().executor_checked);
        }
        let (desk, after) = apply(
            &store,
            &choices,
            say("after-review", "@gallery 测试 README.md 是否存在"),
            40,
        )
        .await
        .unwrap();
        assert_eq!(after[0].device, "second");
        let view = desk.history_view();
        assert_eq!(view["version"], 1);
        assert_eq!(
            view["retainedManualAcceptances"].as_array().unwrap().len(),
            2
        );
        assert_eq!(view["outcomes"].as_array().unwrap().len(), 6);
        assert_eq!(
            desk.outcomes()
                .iter()
                .filter(|o| o.device == "first" && o.passed)
                .count(),
            1
        );
        assert_eq!(
            desk.outcomes()
                .iter()
                .filter(|o| o.device == "first")
                .count(),
            3
        );
        assert_eq!(
            desk.tickets
                .iter()
                .filter(|t| t.state == State::AcceptedManual)
                .count(),
            2
        );
    });
}

#[test]
fn late_human_decision_does_not_reorder_the_last_ten_receipts() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let mut first = String::new();
        for i in 0..11 {
            let id = format!("window-{i}");
            let now = 2 * i + 1;
            apply(
                &store,
                &pool,
                say(&id, "@gallery 测试 README.md 是否存在"),
                now,
            )
            .await
            .unwrap();
            let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
            if i == 0 {
                first = task_id.clone();
            }
            let passed = i != 0;
            let status = if passed { "passed" } else { "failed" };
            let frame = Frame::TaskResult {
                task_id,
                status: MeshTaskStatus::Completed,
                output: Some(
                    json!({"ticketId":id,"state":if passed {"accepted"} else {"needs_review"},
                "receipt":{"workId":now,"runId":format!("run-{id}"),"checks":status,
                "checkResults":[{"family":"file_exists","status":status}]}}),
                ),
                error_message: None,
            };
            receive(&store, "runner", &frame, now + 1).await.unwrap();
        }
        let before = store.0.borrow().outcomes();
        let action = json!({"type":"review","taskId":first,"decision":"accept","confirmed":true,"actor":"alice","actorKind":"browser"});
        let (desk, _) = apply(
            &store,
            &pool,
            Request {
                id: "late-window-review".into(),
                action: serde_json::from_value(action).unwrap(),
            },
            30,
        )
        .await
        .unwrap();
        assert_eq!(before, desk.outcomes());
        let rate = crate::history::recent_rate(
            &desk.outcomes(),
            "gallery",
            "runner",
            crate::history::TaskKind::Test,
        )
        .unwrap();
        assert_eq!((rate.passed, rate.total), (10, 10));
    });
}
