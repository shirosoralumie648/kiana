mod cancellation;
mod criteria;
mod planning;
mod proposals;
mod review;
mod routing_receipts;
use super::*;
use futures::executor::block_on;
use kiana_protocol::mesh_sync::relay::{
    MeshCapability, MeshTaskStatus,
    work::{WorkMessage, WorkState},
};
use std::cell::RefCell;

#[derive(Default)]
struct Memory(RefCell<Desk>);
impl Store for Memory {
    type Failure = ();
    async fn load(&self) -> Result<Desk, ()> {
        Ok(self.0.borrow().clone())
    }
    async fn save(&self, state: &Desk) -> Result<(), ()> {
        self.0.replace(state.clone());
        Ok(())
    }
}

fn device(id: &str, project: &str) -> Device {
    Device {
        id: id.into(),
        name: id.into(),
        online: true,
        ceiling: Ceiling {
            projects: vec![project.into()],
            capabilities: vec![MeshCapability::Filesystem],
            ..Default::default()
        },
    }
}

fn say(id: &str, text: &str) -> Request {
    serde_json::from_value(json!({"id":id,"action":{"type":"message","text":text}})).unwrap()
}

#[test]
fn devices_are_explicit_and_capability_bounded() {
    let a = device("laptop", "docs");
    let b = device("desktop", "docs");
    let c = device("builder", "website");
    let pool = [a, b, c];
    assert_eq!(
        select(&pool, None, None, Access::Read, false),
        Err("choose_project")
    );
    assert_eq!(
        select(&pool, Some("docs"), None, Access::Read, false),
        Err("choose_device")
    );
    assert_eq!(
        select(&pool, Some("docs"), Some("laptop"), Access::Read, false)
            .unwrap()
            .name,
        "laptop"
    );
    assert!(select(&pool, Some("docs"), Some("builder"), Access::Read, false).is_err());
    assert!(select(&pool, Some("docs"), Some("desktop"), Access::Write, false).is_err());
    assert!(select(&pool, Some("docs"), None, Access::Execute, true).is_err());
    assert_eq!(
        select(&pool, Some("website"), None, Access::Read, false)
            .unwrap()
            .name,
        "builder"
    );
}

#[test]
fn one_request_one_ticket_and_no_stale_verdict() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let cmd = say("read", "@gallery 请检查 README.md 是否存在");
        let (s, frames) = apply(&store, &devices, cmd.clone(), 1).await.unwrap();
        assert_eq!(frames.len(), 1);
        let id = &s.tickets[0].task_id;
        assert_eq!(s.tickets[0].acceptance_criteria, ["file:README.md exists"]);
        assert_eq!(
            apply(&store, &devices, cmd, 2).await.unwrap().0.revision,
            s.revision
        );
        let running = WorkMessage::TaskStatus {
            ticket_id: "local".into(),
            project: "gallery".into(),
            state: WorkState::Running,
        }
        .frame(id)
        .unwrap();
        assert_eq!(
            receive(&store, "wrong", &running, 3).await.unwrap_err(),
            Error::Conflict
        );
        let status = receive(&store, "runner", &running, 4).await.unwrap();
        assert_eq!(
            receive(&store, "runner", &running, 5)
                .await
                .unwrap()
                .revision,
            status.revision
        );
        let frame = Frame::TaskResult {
            task_id: id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(
                json!({"ticketId":"local","state":"accepted","receipt":{"checks":"passed","untrustedText":"SECRET"}}),
            ),
            error_message: None,
        };
        let done = receive(&store, "runner", &frame, 6).await.unwrap();
        assert_eq!(done.tickets[0].state, State::NeedsReview);
        assert!(!kiana_json::stringify_native(&done.snapshot(&devices)).contains("SECRET"));
        assert_eq!(
            receive(&store, "runner", &frame, 7).await.unwrap().revision,
            done.revision
        );
    })
}

#[test]
fn split_explicit_steps_and_advance_time_without_execution() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("a", "docs"), device("b", "site")];
        let cmd = say("both", "@docs 检查说明\n@site 核对交付");
        let (_, out) = apply(&store, &pool, cmd, 0).await.unwrap();
        assert_eq!(out.len(), 2);
        let (done, cancelled) = advance(&store, 3_600_001).await.unwrap();
        assert_eq!(cancelled.len(), 2);
        assert!(done.tickets.iter().all(|t| t.state == State::NeedsReview));
        assert!(advance(&store, 3_600_002).await.unwrap().1.is_empty());
        assert_eq!(
            done.snapshot(&pool)["tools"],
            json!([
                "list_projects",
                "dispatch_project",
                "check_progress",
                "verify_submission",
                "ask_user"
            ])
        );
    })
}

#[test]
fn not_ready_rejection_keeps_ticket_in_needs_attention_with_fixed_reason() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let (_, frames) = apply(
            &store,
            &devices,
            say("read", "@gallery 请检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert_eq!(frames.len(), 1);
        let task_id = store.0.borrow().tickets[0].task_id.clone();
        let frame = Frame::TaskResult {
            task_id: task_id.clone(),
            status: MeshTaskStatus::Failed,
            output: None,
            error_message: Some("device_not_ready:model_auth_failed".into()),
        };
        let desk = receive(&store, "runner", &frame, 2).await.unwrap();
        let ticket = &desk.tickets[0];
        assert_eq!(ticket.state, State::Queued);
        assert!(ticket.device.is_none());
        assert_eq!(ticket.attention.as_deref(), Some("device_unavailable"));
        assert_eq!(ticket.reason_code.as_deref(), Some("model_auth_failed"));
        assert_eq!(ticket.reason.as_deref(), Some("模型鉴权失败"));
        assert!(ticket.receipt.is_none());
        let view = desk.snapshot(&devices);
        let row = &view["tickets"][0];
        assert_eq!(row["reasonCode"], "model_auth_failed");
        assert_eq!(row["reason"], "模型鉴权失败");
        assert_eq!(row["choices"][0]["device"], "runner");
        let message = desk.conversation.last().unwrap().text.clone();
        assert!(message.contains("设备未就绪：模型鉴权失败"), "{message}");
        // 换设备或恢复后重新选择，会清掉旧原因并重新派工。
        let choose: Request = serde_json::from_value(json!({
            "id":"retry",
            "action":{"type":"choose","taskId":task_id,"device":"runner","project":"gallery","confirmed":true}
        }))
        .unwrap();
        let (_, out) = apply(&store, &devices, choose, 3).await.unwrap();
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0].frame, Frame::TaskDispatch(_)));
        let retried = store.0.borrow();
        assert_eq!(retried.tickets[0].reason_code, None);
        assert_eq!(retried.tickets[0].reason, None);
        assert_eq!(retried.tickets[0].device.as_deref(), Some("runner"));
    });
}

#[test]
fn unknown_not_ready_reason_is_not_forwarded_or_requeued() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        apply(
            &store,
            &devices,
            say("read", "@gallery 检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        let task_id = store.0.borrow().tickets[0].task_id.clone();
        let frame = Frame::TaskResult {
            task_id,
            status: MeshTaskStatus::Failed,
            output: None,
            error_message: Some("device_not_ready:UPSTREAM_SECRET_TEXT".into()),
        };
        let desk = receive(&store, "runner", &frame, 2).await.unwrap();
        assert_eq!(desk.tickets[0].state, State::Failed);
        assert_eq!(desk.tickets[0].attention.as_deref(), Some("rejected"));
        assert!(desk.tickets[0].reason_code.is_none());
        let view = kiana_json::stringify_native(&desk.snapshot(&devices));
        assert!(!view.contains("UPSTREAM_SECRET_TEXT"), "{view}");
    });
}

#[test]
fn unready_device_is_not_offered_and_receipt_reason_is_classified() {
    block_on(async {
        let mut unready = device("runner", "gallery");
        unready.ceiling.ready = Some(false);
        unready.ceiling.reason = Some("model_auth_failed".into());
        let devices = [unready];
        assert!(!devices[0].permits(Access::Read, false));
        assert_eq!(
            select(&devices, Some("gallery"), None, Access::Read, false),
            Err("no_eligible_device")
        );
        let store = Memory::default();
        let (desk, out) = apply(
            &store,
            &devices,
            say("read", "@gallery 检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(
            desk.tickets[0].attention.as_deref(),
            Some("no_eligible_device")
        );

        let ready = [device("runner", "gallery")];
        let (_, frames) = apply(
            &store,
            &ready,
            say("run", "@gallery 检查 README.md 是否存在"),
            2,
        )
        .await
        .unwrap();
        assert_eq!(frames.len(), 1);
        let task_id = store.0.borrow().tickets.last().unwrap().task_id.clone();
        let frame = Frame::TaskResult {
            task_id,
            status: MeshTaskStatus::Failed,
            output: Some(json!({
                "ticketId":"local","state":"needs_review",
                "receipt":{"checks":"unverified","reasonCode":"model_auth_failed",
                    "rawError":"UPSTREAM_SECRET_TEXT"}
            })),
            error_message: None,
        };
        let desk = receive(&store, "runner", &frame, 3).await.unwrap();
        let ticket = desk.tickets.last().unwrap();
        assert_eq!(ticket.state, State::NeedsReview);
        assert_eq!(ticket.attention.as_deref(), Some("needs_review"));
        assert_eq!(ticket.reason_code.as_deref(), Some("model_auth_failed"));
        assert_eq!(ticket.reason.as_deref(), Some("模型鉴权失败"));
        assert_eq!(
            ticket.receipt.as_ref().unwrap()["reasonCode"],
            "model_auth_failed"
        );
        let view = kiana_json::stringify_native(&desk.snapshot(&ready));
        assert!(!view.contains("UPSTREAM_SECRET_TEXT"), "{view}");
        assert!(
            desk.conversation
                .last()
                .unwrap()
                .text
                .contains("需要复核：模型鉴权失败")
        );
    });
}

#[test]
fn deny_requires_safe_reason_before_removing_either_card() {
    use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let (desk, _) = apply(
            &store,
            &devices,
            say("start", "@gallery 请检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        let task = desk.tickets[0].task_id.clone();
        for request in ["a", "b"] {
            let card = WorkApproval {
                request_id: request.into(),
                ticket_id: "local".into(),
                project: "gallery".into(),
                work_id: 1,
                run_id: "run".into(),
                tool: "shell".into(),
                summary: "检查文件".into(),
                reason: "执行者申请原因".into(),
                expires_at: 1000,
                allow_once: true,
                allow_ticket: false,
            };
            receive(
                &store,
                "runner",
                &WorkMessage::ApprovalRequest(card).frame(&task).unwrap(),
                2,
            )
            .await
            .unwrap();
        }
        for (i, reason) in [
            None,
            Some("  ".to_owned()),
            Some("x".repeat(513)),
            Some("有\n换行".into()),
            Some("token=secret".into()),
            Some("sk-123456789012".into()),
        ]
        .into_iter()
        .enumerate()
        {
            let request = Request {
                id: format!("bad{i}"),
                action: Action::Decide {
                    task_id: task.clone(),
                    request_id: "a".into(),
                    decision: WorkDecision::Deny,
                    reason,
                    confirmed: true,
                },
            };
            assert_eq!(
                apply(&store, &devices, request, 3).await.unwrap_err(),
                Error::Invalid
            );
            assert_eq!(store.load().await.unwrap().tickets[0].approvals.len(), 2);
        }
        let reason = "这次只留草稿，检查 sk-test";
        let request = Request {
            id: "good".into(),
            action: Action::Decide {
                task_id: task.clone(),
                request_id: "a".into(),
                decision: WorkDecision::Deny,
                reason: Some(reason.into()),
                confirmed: true,
            },
        };
        let (desk, out) = apply(&store, &devices, request, 4).await.unwrap();
        assert_eq!(desk.tickets[0].approvals.len(), 1);
        let Frame::StreamChunk { content, .. } = &out[0].frame else {
            panic!("expected decision")
        };
        assert!(
            matches!(WorkMessage::parse(content).unwrap(), WorkMessage::ApprovalDecision { reason: Some(text), .. } if text == reason)
        );
    });
}
