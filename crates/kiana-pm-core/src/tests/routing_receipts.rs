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
        let request = |id| say(id, "@gallery 测试 README.md 是否存在");
        let (desk, frames) = apply(&store, &choices, request("chosen"), 30)
            .await
            .unwrap();
        assert_eq!(desk.outcomes().len(), 6, "{:?}", desk.tickets[0]);
        assert_eq!(frames[0].device, "second");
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
        assert!(
            apply(&store, &choices, request("after"), 33)
                .await
                .unwrap()
                .1
                .is_empty()
        );
    });
}
