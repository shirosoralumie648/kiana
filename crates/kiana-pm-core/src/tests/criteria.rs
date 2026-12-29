use super::*;
use kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION;

fn writer_device(id: &str, project: &str) -> Device {
    let mut d = device(id, project);
    d.ceiling.allow_write = true;
    d.ceiling.capabilities = vec![MeshCapability::Filesystem, MeshCapability::Shell];
    d
}

fn accepted_result(task_id: &str, family: &str, passed: bool) -> Frame {
    Frame::TaskResult {
        task_id: task_id.into(),
        status: MeshTaskStatus::Completed,
        output: Some(json!({
            "ticketId": format!("local-{task_id}"),
            "state": if passed { "accepted" } else { "needs_review" },
            "receipt": {
                "workId": 42,
                "runId": "run-1",
                "checks": if passed { "passed" } else { "failed" },
                "checkResults": [{"family": family, "status": if passed { "passed" } else { "failed" }}]
            }
        })),
        error_message: None,
    }
}

#[test]
fn rule_read_only_question_dispatches_answer_check_and_auto_accepts() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let (s, frames) = apply(
            &store,
            &pool,
            say("read", "@gallery 看看 README 写了什么"),
            1,
        )
        .await
        .unwrap();
        assert_eq!(frames.len(), 1);
        let ticket = &s.tickets[0];
        assert_eq!(ticket.acceptance_criteria, [RUN_ANSWERED_CRITERION]);
        assert_eq!(ticket.attention, None);
        assert_eq!(ticket.device.as_deref(), Some("runner"));
        let snapshot = s.snapshot(&pool);
        let view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"] == json!(ticket.task_id))
            .unwrap();
        assert_eq!(view["criteriaAuto"], json!([true]));

        let ok = receive(
            &store,
            "runner",
            &accepted_result(&ticket.task_id, "run_answered", true),
            5,
        )
        .await
        .unwrap();
        assert_eq!(ok.tickets[0].state, State::Accepted);
        assert_eq!(ok.tickets[0].attention, None);
        assert_eq!(ok.tickets[0].receipt.as_ref().unwrap()["checks"], "passed");
        let notice = &ok.conversation.last().unwrap().text;
        assert!(
            notice.contains("第 1 项条件摘要“run_answered:non_empty”"),
            "{notice}"
        );
        assert!(
            notice.contains("family=run_answered、status=passed"),
            "{notice}"
        );
        assert!(
            notice.contains("回答非空，内容和完整性未核实。"),
            "{notice}"
        );
        assert!(!notice.contains("回答内容已核实"), "{notice}");

        // 一张新只读工单收到失败回执时进入 needs_review。
        let fail_store = Memory::default();
        let (s2, frames2) = apply(
            &fail_store,
            &pool,
            say("read2", "@gallery 看看 README 写了什么"),
            6,
        )
        .await
        .unwrap();
        assert_eq!(frames2.len(), 1);
        let failed = receive(
            &fail_store,
            "runner",
            &accepted_result(&s2.tickets[0].task_id, "run_answered", false),
            7,
        )
        .await
        .unwrap();
        assert_eq!(failed.tickets[0].state, State::NeedsReview);
        assert_eq!(
            failed.tickets[0].receipt.as_ref().unwrap()["checks"],
            "failed"
        );
    });
}

#[test]
fn mixed_success_receipt_reports_each_check_without_expanding_answer_claim() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let request = Request {
            id: "mixed".into(),
            action: Action::Message {
                text: "@gallery 看看 README 并检查文件是否存在".into(),
                project: None,
                device: None,
                acceptance_criteria: vec![
                    RUN_ANSWERED_CRITERION.into(),
                    "file:README.md exists".into(),
                ],
                access: Access::Read,
                network: false,
                timeout_seconds: None,
                time: None,
            },
        };
        let (submitted, frames) = apply(&store, &pool, request, 1).await.unwrap();
        assert!(frames.is_empty());
        assert_eq!(
            submitted.tickets[0].attention.as_deref(),
            Some("choose_time")
        );
        let (submitted, frames) = confirm_no_time_and_choose(
            &store,
            &pool,
            &submitted.tickets[0].task_id,
            "receipt-time",
            1,
        )
        .await;
        assert_eq!(frames.len(), 1);
        let result = Frame::TaskResult {
            task_id: submitted.tickets[0].task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({
                "ticketId": "local-mixed",
                "state": "accepted",
                "receipt": {
                    "workId": 42,
                    "runId": "run-1",
                    "checks": "passed",
                    "checkResults": [
                        {"family": "run_answered", "status": "passed"},
                        {"family": "file_exists", "status": "passed"}
                    ]
                }
            })),
            error_message: None,
        };
        let done = receive(&store, "runner", &result, 2).await.unwrap();
        assert_eq!(done.tickets[0].state, State::Accepted);
        let notice = &done.conversation.last().unwrap().text;
        assert!(
            notice.contains("第 1 项条件摘要“run_answered:non_empty”：回答非空检查通过"),
            "{notice}"
        );
        assert!(
            notice.contains("第 2 项条件摘要“file:README.md exists”：文件存在检查通过"),
            "{notice}"
        );
        assert!(
            notice.contains("family=file_exists、status=passed"),
            "{notice}"
        );
        assert!(
            notice.contains("回执类型不证明其与条件语义相符"),
            "{notice}"
        );
        assert!(!notice.contains("回答内容已核实"), "{notice}");
    });
}

#[test]
fn same_family_and_undecidable_receipt_rows_keep_each_condition_visible() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let criteria = vec![
            "file:a.txt exists".to_owned(),
            "file:b.txt exists".to_owned(),
            "数量和来源都要核实，并标出行号".to_owned(),
        ];
        let request = Request {
            id: "distinct-checks".into(),
            action: Action::Message {
                text: "@gallery 检查两份文件和清单".into(),
                project: None,
                device: None,
                acceptance_criteria: criteria,
                access: Access::Read,
                network: false,
                timeout_seconds: None,
                time: None,
            },
        };
        let (submitted, frames) = apply(&store, &pool, request, 1).await.unwrap();
        assert!(frames.is_empty());
        assert_eq!(
            submitted.tickets[0].attention.as_deref(),
            Some("choose_time")
        );
        let (submitted, frames) = confirm_no_time_and_choose(
            &store,
            &pool,
            &submitted.tickets[0].task_id,
            "receipt-time",
            1,
        )
        .await;
        assert_eq!(frames.len(), 1);
        let result = Frame::TaskResult {
            task_id: submitted.tickets[0].task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({
                "ticketId": "local-distinct-checks",
                "state": "needs_review",
                "receipt": {
                    "workId": 42,
                    "runId": "run-1",
                    "checks": "failed",
                    "checkResults": [
                        {"family": "file_exists", "status": "passed"},
                        {"family": "file_exists", "status": "failed"},
                        {"family": "undecidable", "status": "unverified"}
                    ]
                }
            })),
            error_message: None,
        };
        let done = receive(&store, "runner", &result, 2).await.unwrap();
        assert_eq!(done.tickets[0].state, State::NeedsReview);
        let notice = &done.conversation.last().unwrap().text;
        let first = notice.find("第 1 项条件摘要“file:a.txt exists”").unwrap();
        let second = notice.find("第 2 项条件摘要“file:b.txt exists”").unwrap();
        let third = notice
            .find("第 3 项条件摘要“数量和来源都要核实，并标出行号”")
            .unwrap();
        assert!(first < second && second < third, "{notice}");
        assert!(notice.contains("文件存在检查通过（回执 family=file_exists、status=passed）"));
        assert!(notice.contains("文件存在检查未通过（回执 family=file_exists、status=failed）"));
        assert!(
            notice
                .contains("自动验收未能判定无法核实（回执 family=undecidable、status=unverified）")
        );
    });
}

#[test]
fn legacy_pass_without_check_rows_does_not_gain_a_verified_delivery_message() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let (submitted, frames) = apply(
            &store,
            &pool,
            say("legacy", "@gallery 看看 README 写了什么"),
            1,
        )
        .await
        .unwrap();
        assert_eq!(frames.len(), 1);
        let result = Frame::TaskResult {
            task_id: submitted.tickets[0].task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({
                "ticketId": "local-legacy",
                "state": "accepted",
                "receipt": {"workId": 42, "runId": "run-1", "checks": "passed"}
            })),
            error_message: None,
        };
        let done = receive(&store, "runner", &result, 2).await.unwrap();
        assert_eq!(done.tickets[0].state, State::NeedsReview);
        let notice = &done.conversation.last().unwrap().text;
        assert!(notice.contains("需要复核"), "{notice}");
        assert!(!notice.contains("验收通过"), "{notice}");
    });
}

#[test]
fn rule_write_without_criteria_waits_for_explicit_confirmed_criteria() {
    block_on(async {
        let store = Memory::default();
        let pool = [writer_device("writer", "gallery")];
        let write = Request {
            id: "w1".into(),
            action: Action::Message {
                text: "@gallery 写入文件 README.md 加一行说明".into(),
                project: None,
                device: None,
                acceptance_criteria: Vec::new(),
                access: Access::Write,
                network: false,
                timeout_seconds: None,
                time: None,
            },
        };
        let (s, frames) = apply(&store, &pool, write, 1).await.unwrap();
        assert!(
            frames.is_empty(),
            "write without criteria must not dispatch"
        );
        let id = s.tickets[0].task_id.clone();
        assert_eq!(s.tickets[0].attention.as_deref(), Some("choose_time"));
        let s = clarify_no_time(&store, &pool, &id, "w1-time", 1).await;
        assert_eq!(s.tickets[0].attention.as_deref(), Some("needs_criteria"));
        assert_eq!(s.tickets[0].device, None);
        assert!(s.tickets[0].acceptance_criteria.is_empty());
        let snapshot = s.snapshot(&pool);
        let view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"] == json!(id))
            .unwrap();
        assert_eq!(view["criteriaAuto"], json!([]));
        assert_eq!(view["choices"].as_array().unwrap().len(), 1);

        let choose = |cid: &str, criteria: Value, confirmed: bool| Request {
            id: cid.into(),
            action: serde_json::from_value(json!({
                "type":"choose","taskId":id,"device":"writer","project":"gallery",
                "confirmed":confirmed,"acceptanceCriteria":criteria
            }))
            .unwrap(),
        };
        assert_eq!(
            apply(
                &store,
                &pool,
                choose("c1", json!(["file:README.md non-empty"]), false),
                2
            )
            .await
            .unwrap_err(),
            Error::Conflict
        );
        assert_eq!(
            apply(&store, &pool, choose("c2", json!([]), true), 3)
                .await
                .unwrap_err(),
            Error::Invalid
        );
        let (done, out) = apply(
            &store,
            &pool,
            choose("c3", json!(["file:README.md non-empty"]), true),
            4,
        )
        .await
        .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(done.ticket(&id).unwrap().attention, None);
        assert_eq!(
            done.ticket(&id).unwrap().acceptance_criteria,
            ["file:README.md non-empty"]
        );

        // Execute access without criteria also stops before dispatch.
        let exec = Request {
            id: "e1".into(),
            action: Action::Message {
                text: "@gallery 查一下构建脚本".into(),
                project: None,
                device: None,
                acceptance_criteria: Vec::new(),
                access: Access::Execute,
                network: false,
                timeout_seconds: None,
                time: None,
            },
        };
        let (s2, out2) = apply(&store, &pool, exec, 5).await.unwrap();
        assert!(out2.is_empty());
        let id2 = s2.tickets.last().unwrap().task_id.clone();
        assert_eq!(
            s2.tickets.last().unwrap().attention.as_deref(),
            Some("choose_time")
        );
        let s2 = clarify_no_time(&store, &pool, &id2, "e1-time", 5).await;
        assert_eq!(
            s2.tickets.last().unwrap().attention.as_deref(),
            Some("needs_criteria")
        );
    });
}

#[test]
fn redispatch_without_criteria_still_waits_for_criteria() {
    block_on(async {
        let store = Memory::default();
        let pool = [writer_device("writer", "gallery")];
        let request: Request = serde_json::from_value(json!({
            "id":"r1","action":{"type":"redispatch","taskId":"pm-old-0",
            "objective":"写入文件 README.md 加一行说明","project":"gallery",
            "acceptanceCriteria":[],"access":"write","network":false,"confirmed":true}
        }))
        .unwrap();
        let (s, out) = apply(&store, &pool, request, 1).await.unwrap();
        assert!(out.is_empty());
        let ticket = s.tickets.last().unwrap();
        assert_eq!(ticket.attention.as_deref(), Some("choose_time"));
        let id = ticket.task_id.clone();
        let s = clarify_no_time(&store, &pool, &id, "r1-time", 1).await;
        let ticket = s.tickets.last().unwrap();
        assert_eq!(ticket.attention.as_deref(), Some("needs_criteria"));
        assert!(ticket.acceptance_criteria.is_empty());
    });
}
