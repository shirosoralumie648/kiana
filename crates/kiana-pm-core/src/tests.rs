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

async fn clarify_no_time(
    store: &Memory,
    pool: &[Device],
    task_id: &str,
    request_id: &str,
    now: u64,
) -> Desk {
    let clear: Request = serde_json::from_value(json!({"id":request_id,"action":{"type":"set_time","taskId":task_id,"time":null,"confirmed":true}})).unwrap();
    apply(store, pool, clear, now).await.unwrap().0
}

async fn confirm_no_time_and_choose(
    store: &Memory,
    pool: &[Device],
    task_id: &str,
    request_id: &str,
    now: u64,
) -> (Desk, Vec<Outbound>) {
    let clear: Request = serde_json::from_value(json!({"id":format!("{request_id}-time"),"action":{"type":"set_time","taskId":task_id,"time":null,"confirmed":true}})).unwrap();
    apply(store, pool, clear, now).await.unwrap();
    let choose: Request = serde_json::from_value(json!({"id":format!("{request_id}-choose"),"action":{"type":"choose","taskId":task_id,"device":pool[0].id,"project":pool[0].ceiling.projects[0],"confirmed":true}})).unwrap();
    apply(store, pool, choose, now).await.unwrap()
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
fn saved_time_blocks_early_or_late_manual_choose() {
    block_on(async {
        let store = Memory::default();
        let (mut desk, out) = apply(
            &store,
            &[],
            say("time", "@gallery 检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        desk.tickets[0].time = Some(TicketTime {
            earliest_start: Some(100),
            deadline: Some(200),
            timezone: "+08:00".into(),
        });
        store.save(&desk).await.unwrap();
        let choose = |id| {
            serde_json::from_value(json!({"id":id,"action":{"type":"choose","taskId":"pm-time-0","device":"runner","project":"gallery","confirmed":true}})).unwrap()
        };
        let devices = [device("runner", "gallery")];
        assert!(matches!(
            apply(&store, &devices, choose("early"), 99).await,
            Err(Error::Conflict)
        ));
        assert!(matches!(
            apply(&store, &devices, choose("late"), 200).await,
            Err(Error::Conflict)
        ));
        let (_, out) = apply(&store, &devices, choose("on-time"), 100)
            .await
            .unwrap();
        assert_eq!(out.len(), 1);
    });
}

#[test]
fn time_words_require_resolution_and_manual_dispatch() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let (state, out) = apply(
            &store,
            &devices,
            say("words", "@gallery 明早八点才开始检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
        let choose = |id| {
            serde_json::from_value(json!({"id":id,"action":{"type":"choose","taskId":"pm-words-0","device":"runner","project":"gallery","confirmed":true}})).unwrap()
        };
        assert!(matches!(
            apply(&store, &devices, choose("unresolved"), 2).await,
            Err(Error::Conflict)
        ));
        let set: Request = serde_json::from_value(json!({"id":"set","action":{"type":"set_time","taskId":"pm-words-0","confirmed":true,"time":{"earliestStart":100,"deadline":200,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (state, out) = apply(&store, &devices, set, 3).await.unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].expires_at, 200);
        assert!(matches!(
            apply(&store, &devices, choose("early"), 99).await,
            Err(Error::Conflict)
        ));
        assert!(advance(&store, 100).await.unwrap().1.is_empty());
        let (_, out) = apply(&store, &devices, choose("ready"), 100).await.unwrap();
        assert_eq!(out.len(), 1);
    });
}

#[test]
fn explicit_deadline_is_not_the_default_one_hour_expiry() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let request: Request = serde_json::from_value(json!({"id":"deadline","action":{"type":"message","text":"@gallery 检查 README.md 是否存在","time":{"earliestStart":null,"deadline":36_000_000u64,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (state, out) = apply(&store, &devices, request, 1).await.unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].expires_at, 36_000_000);
        assert_eq!(
            state.tickets[0].attention.as_deref(),
            Some("confirm_dispatch")
        );
    });
}

#[test]
fn reschedule_and_cancel_survive_reload_without_old_wake_dispatch() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let request: Request = serde_json::from_value(json!({"id":"start","action":{"type":"message","text":"@gallery 检查 README.md 是否存在","time":{"earliestStart":100,"deadline":500,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (_, out) = apply(&store, &devices, request, 1).await.unwrap();
        assert!(out.is_empty());
        let move_time: Request = serde_json::from_value(json!({"id":"move","action":{"type":"set_time","taskId":"pm-start-0","confirmed":true,"time":{"earliestStart":300,"deadline":500,"timezone":"Asia/Shanghai"}}})).unwrap();
        apply(&store, &devices, move_time, 2).await.unwrap();
        assert!(advance(&store, 100).await.unwrap().1.is_empty());
        assert!(advance(&store, 100).await.unwrap().1.is_empty());
        let choose: Request = serde_json::from_value(json!({"id":"pick","action":{"type":"choose","taskId":"pm-start-0","device":"runner","project":"gallery","confirmed":true}})).unwrap();
        assert!(matches!(
            apply(&store, &devices, choose.clone(), 100).await,
            Err(Error::Conflict)
        ));
        let cancel: Request = serde_json::from_value(
            json!({"id":"cancel","action":{"type":"cancel","taskId":"pm-start-0"}}),
        )
        .unwrap();
        apply(&store, &devices, cancel, 101).await.unwrap();
        assert!(advance(&store, 300).await.unwrap().1.is_empty());
        assert!(matches!(
            apply(&store, &devices, choose, 300).await,
            Err(Error::Conflict)
        ));
        assert_eq!(
            store
                .load()
                .await
                .unwrap()
                .ticket("pm-start-0")
                .unwrap()
                .state,
            State::Cancelled
        );
    });
}

#[test]
fn explicit_timeout_is_retained_when_deadline_is_later() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let request: Request = serde_json::from_value(json!({"id":"bound","action":{"type":"message","text":"@gallery 检查 README.md 是否存在","timeoutSeconds":30,"time":{"earliestStart":100_000,"deadline":900_000,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (state, out) = apply(&store, &devices, request, 1).await.unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].timeout_seconds, Some(30));
        assert_eq!(state.tickets[0].expires_at, 130_000);
        let change: Request = serde_json::from_value(json!({"id":"change","action":{"type":"set_time","taskId":"pm-bound-0","confirmed":true,"time":{"earliestStart":200_000,"deadline":900_000,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (state, _) = apply(&store, &devices, change, 2).await.unwrap();
        assert_eq!(state.tickets[0].expires_at, 230_000);
    });
}

#[test]
fn future_week_language_and_unknown_redispatch_require_time_choice() {
    block_on(async {
        let devices = [device("runner", "gallery")];
        for (id, text) in [
            ("zh", "@gallery 下周一再检查 README.md 是否存在"),
            ("en", "@gallery check README.md next Monday at 8 am"),
        ] {
            let store = Memory::default();
            let (state, out) = apply(&store, &devices, say(id, text), 1).await.unwrap();
            assert!(out.is_empty());
            assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
        }
        let store = Memory::default();
        let request: Request = serde_json::from_value(json!({"id":"redo","action":{"type":"redispatch","taskId":"archived","objective":"检查 README.md 是否存在","project":"gallery","acceptanceCriteria":["file:README.md exists"],"access":"read","network":false,"confirmed":true}})).unwrap();
        let (state, out) = apply(&store, &devices, request, 1).await.unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
    });
}

#[test]
fn plain_read_can_dispatch_but_unclassified_instruction_must_clarify() {
    block_on(async {
        let devices = [device("runner", "gallery")];
        let ordinary = Memory::default();
        let (_, out) = apply(
            &ordinary,
            &devices,
            say("ordinary", "@gallery 请检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert_eq!(out.len(), 1);
        let unknown = Memory::default();
        let (state, out) = apply(
            &unknown,
            &devices,
            say("unknown", "@gallery 等太阳升起再检查 README.md"),
            1,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(state.tickets[0].attention.as_deref(), Some("choose_time"));
    });
}

#[test]
fn rejects_unknown_timezones_and_impossible_offsets() {
    block_on(async {
        for zone in ["Fake/Zone", "+14:01", "+25:00"] {
            let store = Memory::default();
            let devices = [device("runner", "gallery")];
            let request: Request = serde_json::from_value(json!({"id":"bad-zone","action":{"type":"message","text":"@gallery 检查 README.md 是否存在","time":{"earliestStart":100,"deadline":200,"timezone":zone}}})).unwrap();
            assert!(matches!(
                apply(&store, &devices, request, 1).await,
                Err(Error::Invalid)
            ));
            assert!(store.load().await.unwrap().tickets.is_empty());
        }
    });
}

#[test]
fn distant_deadline_keeps_delivery_time_but_bounds_device_lease() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let request: Request = serde_json::from_value(json!({"id":"distant","action":{"type":"message","text":"@gallery 检查 README.md 是否存在","time":{"earliestStart":null,"deadline":900_000_000u64,"timezone":"Asia/Shanghai"}}})).unwrap();
        let (_, out) = apply(&store, &devices, request, 1).await.unwrap();
        assert!(out.is_empty());
        let choose: Request = serde_json::from_value(json!({"id":"distant-pick","action":{"type":"choose","taskId":"pm-distant-0","device":"runner","project":"gallery","confirmed":true}})).unwrap();
        let (state, out) = apply(&store, &devices, choose, 2).await.unwrap();
        let Frame::TaskDispatch(frame) = &out[0].frame else {
            panic!("expected dispatch");
        };
        assert_eq!(frame.expires_at, 2 + 7 * 86_400_000);
        assert_eq!(
            state.tickets[0].time.as_ref().unwrap().deadline,
            Some(900_000_000)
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
        let mut first_report = None;
        for request in ["a", "b"] {
            let card = WorkApproval {
                request_id: request.into(),
                instance_id: None,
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
            let frame = WorkMessage::ApprovalRequest(card).frame(&task).unwrap();
            if request == "a" {
                first_report = Some(frame.clone());
            }
            receive(&store, "runner", &frame, 2).await.unwrap();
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
                    instance_id: None,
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
        let Frame::StreamChunk { content, .. } = first_report.as_ref().unwrap() else {
            panic!("expected card")
        };
        let WorkMessage::ApprovalRequest(mut modern) = WorkMessage::parse(content).unwrap() else {
            panic!("expected approval")
        };
        modern.instance_id = Some("instance-1".into());
        let upgraded = receive(
            &store,
            "runner",
            &WorkMessage::ApprovalRequest(modern.clone())
                .frame(&task)
                .unwrap(),
            3,
        )
        .await
        .unwrap();
        assert_eq!(
            upgraded.tickets[0].approvals[0].instance_id.as_deref(),
            Some("instance-1")
        );
        let stale = Request {
            id: "stale-instance".into(),
            action: Action::Decide {
                task_id: task.clone(),
                request_id: "a".into(),
                instance_id: None,
                decision: WorkDecision::Deny,
                reason: Some("这次只留草稿".into()),
                confirmed: true,
            },
        };
        assert_eq!(
            apply(&store, &devices, stale, 3).await.unwrap_err(),
            Error::Conflict
        );
        assert!(
            store.load().await.unwrap().tickets[0]
                .pending_approvals
                .is_empty()
        );
        let mut changed = modern;
        changed.summary = "不同内容".into();
        assert_eq!(
            receive(
                &store,
                "runner",
                &WorkMessage::ApprovalRequest(changed).frame(&task).unwrap(),
                3
            )
            .await
            .unwrap_err(),
            Error::Conflict
        );
        let reason = "这次只留草稿，检查 sk-test";
        let request = Request {
            id: "good".into(),
            action: Action::Decide {
                task_id: task.clone(),
                request_id: "a".into(),
                instance_id: Some("instance-1".into()),
                decision: WorkDecision::Deny,
                reason: Some(reason.into()),
                confirmed: true,
            },
        };
        let (desk, out) = apply(&store, &devices, request, 4).await.unwrap();
        assert_eq!(desk.tickets[0].approvals.len(), 2);
        assert_eq!(desk.tickets[0].pending_approvals.len(), 1);
        assert_eq!(desk.tickets[0].pending_approvals[0].decision_id, "good");
        assert_eq!(
            desk.tickets[0].pending_approvals[0].instance_id.as_deref(),
            Some("instance-1")
        );
        assert!(
            !kiana_json::stringify_native(&json!(desk.tickets[0].pending_approvals))
                .contains(reason)
        );
        let conflicting = Request {
            id: "opposite".into(),
            action: Action::Decide {
                task_id: task.clone(),
                request_id: "a".into(),
                instance_id: Some("instance-1".into()),
                decision: WorkDecision::Once,
                reason: None,
                confirmed: true,
            },
        };
        assert_eq!(
            apply(&store, &devices, conflicting, 5).await.unwrap_err(),
            Error::Conflict
        );
        assert_eq!(store.load().await.unwrap().tickets[0].approvals.len(), 2);
        let closed = WorkMessage::ApprovalClosed {
            request_id: "a".into(),
        }
        .frame(&task)
        .unwrap();
        let closed = receive(&store, "runner", &closed, 6).await.unwrap();
        assert_eq!(closed.tickets[0].approvals.len(), 2);
        assert_eq!(closed.tickets[0].pending_approvals.len(), 1);
        assert_eq!(closed.tickets[0].uncertain_approvals, ["a"]);
        let replay = receive(&store, "runner", &first_report.unwrap(), 7)
            .await
            .unwrap();
        assert_eq!(replay.tickets[0].approvals.len(), 2);
        assert_eq!(replay.tickets[0].uncertain_approvals, ["a"]);
        let Frame::StreamChunk { content, .. } = &out[0].frame else {
            panic!("expected decision")
        };
        assert!(
            matches!(WorkMessage::parse(content).unwrap(), WorkMessage::ApprovalDecision { reason: Some(text), .. } if text == reason)
        );
        use kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome;
        let receipt = |decision_id: &str, outcome| {
            WorkMessage::ApprovalResultV2 {
                request_id: "a".into(),
                decision_id: decision_id.into(),
                outcome,
            }
            .frame(&task)
            .unwrap()
        };
        let wrong = receive(
            &store,
            "runner",
            &receipt("wrong", WorkApprovalOutcome::Applied),
            8,
        )
        .await
        .unwrap();
        assert_eq!(wrong.tickets[0].pending_approvals.len(), 1);
        let unknown = receive(
            &store,
            "runner",
            &receipt("good", WorkApprovalOutcome::Unknown),
            9,
        )
        .await
        .unwrap();
        assert_eq!(unknown.tickets[0].pending_approvals.len(), 1);
        assert!(unknown.tickets[0].knows_approval_receipt(
            "a",
            "good",
            WorkApprovalOutcome::Unknown
        ));
        let terminal = Frame::TaskResult {
            task_id: task.clone(),
            status: MeshTaskStatus::Failed,
            output: None,
            error_message: Some("fixture".into()),
        };
        let terminal = receive(&store, "runner", &terminal, 10).await.unwrap();
        let state = terminal.tickets[0].state;
        let applied = receive(
            &store,
            "runner",
            &receipt("good", WorkApprovalOutcome::Applied),
            11,
        )
        .await
        .unwrap();
        assert_eq!(applied.tickets[0].state, state);
        assert!(applied.tickets[0].pending_approvals.is_empty());
        assert!(applied.tickets[0].knows_approval_receipt(
            "a",
            "good",
            WorkApprovalOutcome::Applied
        ));
        assert!(applied.tickets[0].approvals.is_empty());
        let duplicate = receive(
            &store,
            "runner",
            &receipt("good", WorkApprovalOutcome::Applied),
            12,
        )
        .await
        .unwrap();
        assert_eq!(duplicate.revision, applied.revision);
    });
}

#[test]
fn progress_quick_reply_separates_queued_running_and_attention() {
    block_on(async {
        let unavailable = {
            let mut device = device("runner", "gallery");
            device.ceiling.ready = Some(false);
            device
        };
        let no_device_store = Memory::default();
        let (waiting, out) = apply(
            &no_device_store,
            std::slice::from_ref(&unavailable),
            say("no-device", "@gallery 检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(
            waiting.tickets[0].attention.as_deref(),
            Some("no_eligible_device")
        );
        let (progress, out) = apply(
            &no_device_store,
            std::slice::from_ref(&unavailable),
            say("no-device-progress", "进度"),
            2,
        )
        .await
        .unwrap();
        assert!(
            out.is_empty(),
            "quick progress must not dispatch or consult a model"
        );
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 0 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）1 张"), "{reply}");
        assert!(reply.contains("需要你处理 1 张"), "{reply}");
        assert!(reply.contains("没有符合要求的在线设备"), "{reply}");
        assert!(reply.contains("检查执行者和权限后选择设备"), "{reply}");

        let alternative_devices = [device("runner-a", "gallery"), device("runner-b", "gallery")];
        let alternative_store = Memory::default();
        let unavailable_request: Request = serde_json::from_value(json!({
            "id":"specific-device-unavailable",
            "action":{"type":"message","text":"@gallery 检查 README.md 是否存在","device":"offline-runner"}
        }))
        .unwrap();
        let (waiting, out) = apply(
            &alternative_store,
            &alternative_devices,
            unavailable_request,
            3,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(
            waiting.tickets[0].attention.as_deref(),
            Some("device_unavailable")
        );
        assert_eq!(waiting.tickets[0].choices(&alternative_devices).len(), 2);
        let (progress, out) = apply(
            &alternative_store,
            &alternative_devices,
            say("alternative-progress", "进度"),
            4,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("原指定设备不可用"), "{reply}");
        assert!(reply.contains("从可选设备中重新选择"), "{reply}");
        assert!(!reply.contains("没有符合要求的在线设备"), "{reply}");

        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let (queued, frames) = apply(
            &store,
            &devices,
            say("first", "@gallery 检查 README.md 是否存在"),
            10,
        )
        .await
        .unwrap();
        assert_eq!(frames.len(), 1);
        let first_id = queued.tickets[0].task_id.clone();
        let (progress, out) = apply(&store, &devices, say("queued", "进度"), 11)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 0 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）1 张"), "{reply}");

        let status = WorkMessage::TaskStatus {
            ticket_id: "local".into(),
            project: "gallery".into(),
            state: WorkState::Running,
        }
        .frame(&first_id)
        .unwrap();
        let running = receive(&store, "runner", &status, 12).await.unwrap();
        assert_eq!(running.tickets[0].state, State::Running);
        let duplicate = receive(&store, "runner", &status, 13).await.unwrap();
        assert_eq!(duplicate.revision, running.revision);
        let (progress, out) = apply(&store, &devices, say("running", "进度"), 14)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 1 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）0 张"), "{reply}");

        let (pending, frames) = apply(
            &store,
            &devices,
            say("second", "@gallery 核对 README.md 内容"),
            15,
        )
        .await
        .unwrap();
        assert!(frames.is_empty());
        assert_eq!(
            pending.ticket("pm-second-0").unwrap().attention.as_deref(),
            Some("choose_time")
        );
        let (_, frames) =
            confirm_no_time_and_choose(&store, &devices, "pm-second-0", "second-confirm", 15).await;
        assert_eq!(frames.len(), 1);
        let (progress, out) = apply(&store, &devices, say("mixed", "进度"), 16)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 1 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）1 张"), "{reply}");
        assert!(reply.contains("需要你处理 0 张"), "{reply}");
        let (english, out) = apply(&store, &devices, say("english", "status"), 17)
            .await
            .unwrap();
        assert!(out.is_empty());
        assert!(
            english
                .conversation
                .last()
                .unwrap()
                .text
                .contains("Running: 1; not started")
        );

        let completed = Frame::TaskResult {
            task_id: first_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(
                json!({"ticketId":"local","state":"accepted","receipt":{"checks":"passed"}}),
            ),
            error_message: None,
        };
        let done = receive(&store, "runner", &completed, 18).await.unwrap();
        assert_eq!(done.ticket(&first_id).unwrap().state, State::NeedsReview);
        let (progress, out) = apply(&store, &devices, say("review-needed", "进度"), 19)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 0 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）1 张"), "{reply}");
        assert!(reply.contains("需要你处理 1 张"), "{reply}");

        let accepted: Request = serde_json::from_value(json!({
            "id":"manual-accept",
            "action":{"type":"review","taskId":first_id,"decision":"accept","confirmed":true,
                "actor":"alice","actorKind":"device","actorDevice":"phone"}
        }))
        .unwrap();
        let (accepted, out) = apply(&store, &devices, accepted, 20).await.unwrap();
        assert!(out.is_empty());
        assert_eq!(accepted.tickets[0].state, State::AcceptedManual);
        let (progress, out) = apply(&store, &devices, say("accepted", "进度"), 21)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 0 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）1 张"), "{reply}");
        assert!(reply.contains("需要你处理 0 张"), "{reply}");

        let second_id = progress
            .tickets
            .iter()
            .find(|t| t.state == State::Queued)
            .unwrap()
            .task_id
            .clone();
        let cancelled: Request = serde_json::from_value(json!({
            "id":"cancel-second","action":{"type":"cancel","taskId":second_id}
        }))
        .unwrap();
        apply(&store, &devices, cancelled, 22).await.unwrap();
        let (progress, out) = apply(&store, &devices, say("cancelled", "进度"), 23)
            .await
            .unwrap();
        assert!(out.is_empty());
        let reply = &progress.conversation.last().unwrap().text;
        assert!(reply.contains("正在执行 0 张"), "{reply}");
        assert!(reply.contains("尚未开始（排队或等待接单）0 张"), "{reply}");
    });
}
