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
            },
        };
        let (s, frames) = apply(&store, &pool, write, 1).await.unwrap();
        assert!(
            frames.is_empty(),
            "write without criteria must not dispatch"
        );
        let id = s.tickets[0].task_id.clone();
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
            },
        };
        let (s2, out2) = apply(&store, &pool, exec, 5).await.unwrap();
        assert!(out2.is_empty());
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
        assert_eq!(ticket.attention.as_deref(), Some("needs_criteria"));
        assert!(ticket.acceptance_criteria.is_empty());
    });
}
