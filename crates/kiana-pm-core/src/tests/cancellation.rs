use super::*;

fn cancel(id: &str, task_id: &str) -> Request {
    serde_json::from_value(json!({
        "id": id,
        "action": {"type": "cancel", "taskId": task_id}
    }))
    .unwrap()
}

#[test]
fn cancelled_ticket_keeps_one_validated_late_result_without_becoming_active() {
    block_on(async {
        let store = Memory::default();
        let runner = device("runner", "gallery");
        let pool = [runner.clone()];
        let (planned, dispatch) = apply(
            &store,
            &pool,
            say("dispatch", "@gallery 请检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        assert_eq!(dispatch.len(), 1);
        let task_id = planned.tickets[0].task_id.clone();

        let (cancelled, outbound) = apply(&store, &pool, cancel("cancel", &task_id), 2)
            .await
            .unwrap();
        assert_eq!(outbound.len(), 1);
        assert!(matches!(outbound[0].frame, Frame::TaskCancel { .. }));
        assert_eq!(cancelled.tickets[0].state, State::Cancelled);

        let result = Frame::TaskResult {
            task_id: task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({
                "ticketId": "runner-ticket",
                "state": "accepted",
                "receipt": {
                    "workId": 1,
                    "runId": "run-late",
                    "checks": "passed",
                    "checkResults": [{"family":"file_exists","status":"passed"}]
                }
            })),
            error_message: None,
        };
        assert_eq!(
            receive(&store, "other-device", &result, 3)
                .await
                .unwrap_err(),
            Error::Conflict
        );
        let reported = receive(&store, &runner.id, &result, 3).await.unwrap();
        assert_eq!(reported.tickets[0].state, State::Cancelled);
        assert_eq!(reported.tickets[0].receipt, None);
        let late = reported.tickets[0].late_result.as_ref().unwrap();
        assert_eq!(late.status, MeshTaskStatus::Completed);
        assert_eq!(late.observed_state, State::Accepted);
        assert_eq!(late.ticket_id.as_deref(), Some("runner-ticket"));
        assert!(
            late.receipt
                .as_ref()
                .is_some_and(|r| r["checks"] == "passed")
        );
        assert!(
            reported
                .conversation
                .iter()
                .any(|m| m.text.contains("派工取消后收到执行端完成回执"))
        );
        assert!(reported.outcomes().is_empty());

        let duplicate = receive(&store, &runner.id, &result, 4).await.unwrap();
        assert_eq!(duplicate.revision, reported.revision);
        assert_eq!(duplicate.conversation.len(), reported.conversation.len());
        assert_eq!(
            duplicate.tickets[0].late_result,
            reported.tickets[0].late_result
        );
    });
}

#[test]
fn late_results_after_ticket_expiry_are_not_admitted() {
    block_on(async {
        let store = Memory::default();
        let runner = device("runner", "gallery");
        let pool = [runner.clone()];
        let (planned, _) = apply(
            &store,
            &pool,
            say("dispatch", "@gallery 请检查 README.md 是否存在"),
            1,
        )
        .await
        .unwrap();
        let task_id = planned.tickets[0].task_id.clone();
        apply(&store, &pool, cancel("cancel", &task_id), 2)
            .await
            .unwrap();
        let before = store.load().await.unwrap();
        let result = Frame::TaskResult {
            task_id,
            status: MeshTaskStatus::Completed,
            output: None,
            error_message: Some("late".into()),
        };
        let expired = receive(&store, &runner.id, &result, 3_600_002)
            .await
            .unwrap();
        assert_eq!(expired.tickets[0].state, State::Cancelled);
        assert!(expired.tickets[0].late_result.is_none());
        assert_eq!(expired.revision, before.revision);
    });
}
