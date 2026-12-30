use super::*;

async fn review_ready(store: &Memory, pool: &[Device], tag: &str) -> Ticket {
    let (state, _) = apply(store, pool, say(tag, "@gallery 看看 README 写了什么"), 1)
        .await
        .unwrap();
    let task_id = state.tickets[0].task_id.clone();
    let failed = Frame::TaskResult {
        task_id: task_id.clone(),
        status: MeshTaskStatus::Completed,
        output: Some(json!({
            "ticketId": format!("local-{task_id}"),
            "state": "needs_review",
            "receipt": {
                "workId": 42,
                "runId": "run-1",
                "checks": "failed",
                "checkResults": [{"family": "run_answered", "status": "failed"}]
            }
        })),
        error_message: None,
    };
    let done = receive(store, "runner", &failed, 5).await.unwrap();
    let ticket = done.ticket(&task_id).unwrap().clone();
    assert_eq!(ticket.state, State::NeedsReview);
    assert_eq!(ticket.attention.as_deref(), Some("needs_review"));
    ticket
}

fn review_request(
    id: &str,
    task_id: &str,
    decision: &str,
    reason: Option<&str>,
    confirmed: bool,
) -> Request {
    let mut action = json!({
        "type": "review",
        "taskId": task_id,
        "decision": decision,
        "confirmed": confirmed,
        "actor": "alice",
        "actorKind": "device",
        "actorDevice": "phone",
    });
    if let Some(reason) = reason {
        action["reason"] = json!(reason);
    }
    Request {
        id: id.into(),
        action: serde_json::from_value(action).unwrap(),
    }
}

#[test]
fn manual_accept_records_who_where_and_distinguishes_from_auto() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "accept").await;
        let (state, out) = apply(
            &store,
            &pool,
            review_request("rv1", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        let done = state.ticket(&ticket.task_id).unwrap();
        assert_eq!(done.state, State::AcceptedManual);
        assert_eq!(done.attention, None);
        let review = done.manual_review.as_ref().unwrap();
        assert_eq!(review.decision, ReviewDecision::Accept);
        assert_eq!(review.actor, "alice");
        assert_eq!(review.actor_kind, "device");
        assert_eq!(review.actor_device.as_deref(), Some("phone"));
        assert_eq!(review.at, 10);
        assert!(!review.executor_checked);
        assert_eq!(
            review.executor_note.as_deref(),
            Some("没有本次运行及产物的设备复查证据")
        );
        // The receipt is kept as an audit record, including sanitized per-check rows.
        assert_eq!(done.receipt.as_ref().unwrap()["runId"], "run-1");
        assert_eq!(
            done.receipt.as_ref().unwrap()["checkResults"][0]["status"],
            "failed"
        );
        assert!(
            state
                .conversation
                .iter()
                .any(|m| m.text.contains("已人工验收通过") && m.text.contains("phone"))
        );
        let manual_notice = state
            .conversation
            .iter()
            .find(|m| m.text.contains("已人工验收通过"))
            .unwrap();
        assert!(!manual_notice.text.contains("回答非空检查通过"));
        assert!(!manual_notice.text.contains("验收回执："));
        let snapshot = state.snapshot(&pool);
        let view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"] == json!(ticket.task_id))
            .unwrap();
        assert_eq!(view["state"], "accepted_manual");
        assert_eq!(view["manualReview"]["actorDevice"], "phone");
        assert_eq!(state.outcomes().len(), 1);
        assert!(!state.outcomes()[0].passed);
        let conflicting = Frame::TaskResult {
            task_id: ticket.task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({"ticketId":"other-ticket","state":"accepted",
                "receipt":{"workId":99,"runId":"other-run","checks":"passed",
                    "checkResults":[{"family":"run_answered","status":"passed"}]}})),
            error_message: None,
        };
        let replayed = receive(&store, "runner", &conflicting, 11).await.unwrap();
        assert_eq!(
            replayed.ticket(&ticket.task_id).unwrap().receipt,
            done.receipt
        );
        assert!(!replayed.outcomes()[0].passed);
    });
}

#[test]
fn second_device_decision_conflicts_and_first_decision_wins() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "conflict").await;
        let (first, _) = apply(
            &store,
            &pool,
            review_request("rv1", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        assert_eq!(
            first.ticket(&ticket.task_id).unwrap().state,
            State::AcceptedManual
        );
        let before = first.ticket(&ticket.task_id).unwrap().clone();
        let err = apply(
            &store,
            &pool,
            review_request("rv2", &ticket.task_id, "rework", Some("再改"), true),
            11,
        )
        .await
        .unwrap_err();
        assert_eq!(err, Error::Conflict);
        let after = store.0.borrow().clone();
        assert_eq!(
            json!(after.ticket(&ticket.task_id).unwrap()),
            json!(&before)
        );
        assert_eq!(after.tickets.len(), 1);
        assert!(!after.tickets.iter().any(|t| t.rework_of.is_some()));
    });
}

#[test]
fn rework_creates_linked_ticket_and_never_rewrites_parent_record() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "rework").await;
        let (state, out) = apply(
            &store,
            &pool,
            review_request(
                "rw1",
                &ticket.task_id,
                "rework",
                Some("请补充 <tag> & \"引号\" 的测试"),
                true,
            ),
            10,
        )
        .await
        .unwrap();
        let child_id = "pm-rw1-0".to_owned();
        assert!(!state.ticket(&child_id).unwrap().time_unresolved);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].device, "runner");
        match &out[0].frame {
            Frame::TaskDispatch(dispatch) => assert_eq!(&dispatch.task_id, &child_id),
            other => panic!("unexpected frame {other:?}"),
        }
        let parent = state.ticket(&ticket.task_id).unwrap();
        assert_eq!(parent.state, State::Reworked);
        assert_eq!(parent.attention, None);
        assert_eq!(parent.objective, ticket.objective);
        assert_eq!(parent.acceptance_criteria, ticket.acceptance_criteria);
        assert_eq!(parent.receipt, ticket.receipt);
        assert_eq!(state.outcomes().len(), 1);
        assert!(!state.outcomes()[0].passed);
        assert_eq!(parent.reason_code, ticket.reason_code);
        assert_eq!(parent.device, ticket.device);
        assert_eq!(parent.project, ticket.project);
        let review = parent.manual_review.as_ref().unwrap();
        assert_eq!(review.decision, ReviewDecision::Rework);
        assert_eq!(
            review.reason.as_deref(),
            Some("请补充 <tag> & \"引号\" 的测试")
        );
        assert_eq!(review.rework_task_id.as_deref(), Some(child_id.as_str()));
        assert!(!review.executor_checked);

        let child = state.ticket(&child_id).unwrap();
        assert_eq!(child.rework_of.as_deref(), Some(ticket.task_id.as_str()));
        assert_eq!(child.device.as_deref(), Some("runner"));
        assert_eq!(child.project.as_deref(), Some("gallery"));
        assert_eq!(child.state, State::Queued);
        assert_eq!(child.acceptance_criteria, ticket.acceptance_criteria);
        assert!(child.objective.contains("userRequestedChange"));
        assert!(child.objective.len() <= 4096);
        assert!(
            child
                .objective
                .contains("<rework-handoff source=\"user_data\">")
        );
        assert!(
            child
                .objective
                .contains("&lt;tag&gt; &amp; \\&quot;引号\\&quot;")
        );
        let handoff = child
            .objective
            .split_once("<rework-handoff source=\"user_data\">")
            .unwrap()
            .1;
        assert!(!handoff.contains("<tag>"));
        assert!(handoff.contains("&quot;priorReceipt&quot;"));
        assert!(handoff.contains("&quot;workUid&quot;:&quot;"));
        assert!(handoff.contains("&quot;runId&quot;:&quot;run-1&quot;"));
        assert!(handoff.contains("&quot;disposition&quot;:&quot;failed&quot;"));
        assert!(child.objective.contains("These are historical records."));
        assert!(child.objective.ends_with("</rework-handoff>"));

        let snapshot = state.snapshot(&pool);
        let child_view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"] == json!(child_id))
            .unwrap();
        assert_eq!(child_view["reworkOf"], json!(ticket.task_id));
        assert_eq!(child_view["state"], "queued");
        let parent_view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"] == json!(ticket.task_id))
            .unwrap();
        assert_eq!(parent_view["state"], "reworked");
        assert_eq!(parent_view["manualReview"]["reworkTaskId"], json!(child_id));
    });
}

#[test]
fn manual_accept_records_when_executor_is_offline_or_revoked() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "offline").await;
        let mut offline = device("runner", "gallery");
        offline.online = false;
        let (state, _) = apply(
            &store,
            &[offline],
            review_request("rv-off", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        let done = state.ticket(&ticket.task_id).unwrap();
        assert_eq!(done.state, State::AcceptedManual);
        let review = done.manual_review.as_ref().unwrap();
        assert!(!review.executor_checked);
        assert_eq!(
            review.executor_note.as_deref(),
            Some("没有本次运行及产物的设备复查证据")
        );
        assert!(
            state
                .conversation
                .iter()
                .any(|m| m.text.contains("没有本次运行及产物的设备复查证据"))
        );

        // A revoked device no longer appears in the device view at all.
        let store2 = Memory::default();
        let ticket2 = review_ready(&store2, &pool, "revoked").await;
        let (state2, _) = apply(
            &store2,
            &[],
            review_request("rv-rev", &ticket2.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        let done2 = state2.ticket(&ticket2.task_id).unwrap();
        assert_eq!(done2.state, State::AcceptedManual);
        let review2 = done2.manual_review.as_ref().unwrap();
        assert!(!review2.executor_checked);
        assert_eq!(
            review2.executor_note.as_deref(),
            Some("没有本次运行及产物的设备复查证据")
        );
    });
}

#[test]
fn review_requires_confirmation_reason_and_reviewable_state() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "validate").await;
        assert_eq!(
            apply(
                &store,
                &pool,
                review_request("v1", &ticket.task_id, "accept", None, false),
                10
            )
            .await
            .unwrap_err(),
            Error::Invalid
        );
        assert_eq!(
            apply(
                &store,
                &pool,
                review_request("v2", &ticket.task_id, "rework", None, true),
                10
            )
            .await
            .unwrap_err(),
            Error::Invalid
        );
        assert_eq!(
            apply(
                &store,
                &pool,
                review_request("v3", &ticket.task_id, "rework", Some("   "), true),
                10
            )
            .await
            .unwrap_err(),
            Error::Invalid
        );
        assert_eq!(
            apply(
                &store,
                &pool,
                review_request("v4", &ticket.task_id, "accept", Some("多余"), true),
                10
            )
            .await
            .unwrap_err(),
            Error::Invalid
        );
        // An already queued ticket is not waiting for human review.
        let (fresh, _) = apply(&store, &pool, say("q1", "@gallery 再看看 README"), 20)
            .await
            .unwrap();
        let queued = fresh
            .tickets
            .iter()
            .find(|t| t.state == State::Queued)
            .unwrap()
            .task_id
            .clone();
        assert_eq!(
            apply(
                &store,
                &pool,
                review_request("v5", &queued, "accept", None, true),
                21
            )
            .await
            .unwrap_err(),
            Error::Conflict
        );
    });
}

#[test]
fn rework_keeps_objective_within_brief_limit() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let text = format!("@gallery 看看 README 写了什么 {}", "a".repeat(3800));
        let (state, frames) = apply(&store, &pool, say("long", &text), 1).await.unwrap();
        let task_id = state.tickets[0].task_id.clone();
        assert_eq!(frames.len(), 1);
        let failed = Frame::TaskResult {
            task_id: task_id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(json!({
                "ticketId": format!("local-{task_id}"),
                "state": "needs_review",
                "receipt": {
                    "workId": 42,
                    "runId": "run-1",
                    "checks": "failed",
                    "checkResults": [{"family": "run_answered", "status": "failed"}]
                }
            })),
            error_message: None,
        };
        receive(&store, "runner", &failed, 5).await.unwrap();
        let (done, out) = apply(
            &store,
            &pool,
            review_request("rw-long", &task_id, "rework", Some(&"改".repeat(200)), true),
            10,
        )
        .await
        .unwrap();
        assert_eq!(out.len(), 1);
        let child = done
            .tickets
            .iter()
            .find(|t| t.rework_of.as_deref() == Some(task_id.as_str()))
            .unwrap();
        assert!(child.objective.len() <= 4096);
        assert!(child.objective.contains("userRequestedChange"));
        assert!(child.objective.ends_with("</rework-handoff>"));
    });
}

#[test]
fn rework_after_deadline_requires_a_new_editable_time() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let parent = review_ready(&store, &pool, "expired").await;
        let mut desk = store.load().await.unwrap();
        let ticket = desk
            .tickets
            .iter_mut()
            .find(|t| t.task_id == parent.task_id)
            .unwrap();
        ticket.time = Some(TicketTime {
            earliest_start: None,
            deadline: Some(9),
            timezone: "Asia/Shanghai".into(),
        });
        store.save(&desk).await.unwrap();
        let (desk, out) = apply(
            &store,
            &pool,
            review_request(
                "expired-rework",
                &parent.task_id,
                "rework",
                Some("补充测试"),
                true,
            ),
            10,
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        let child = desk.ticket("pm-expired-rework-0").unwrap();
        assert_eq!(child.attention.as_deref(), Some("choose_time"));
        assert!(child.time.is_none());
        assert!(child.expires_at > 10);
        let clarified = clarify_no_time(&store, &pool, &child.task_id, "expired-time", 10).await;
        assert_eq!(
            clarified
                .ticket(&child.task_id)
                .unwrap()
                .attention
                .as_deref(),
            Some("confirm_dispatch")
        );
    });
}

#[test]
fn rework_json_table_survives_eight_failed_checks_and_duplicate_review() {
    block_on(async {
        for count in [1, 8] {
            let store = Memory::default();
            let pool = [device("runner", "gallery")];
            let criteria: Vec<_> = (1..=count)
                .map(|i| format!("file:fixtures/case{i}.json exists"))
                .collect();
            let request = Request {
                id: format!("table-{count}"),
                action: Action::Message {
                    text: "@gallery 检查样例文件".into(),
                    project: None,
                    device: None,
                    acceptance_criteria: criteria,
                    access: Access::Read,
                    network: false,
                    timeout_seconds: None,
                    time: None,
                },
            };
            let (state, frames) = apply(&store, &pool, request, 1).await.unwrap();
            let task_id = state.tickets[0].task_id.clone();
            assert_eq!(frames.len(), 1);
            let checks: Vec<_> = (0..count)
                .map(|_| json!({"family":"file_exists", "status":"failed"}))
                .collect();
            let result = Frame::TaskResult {
                task_id: task_id.clone(),
                status: MeshTaskStatus::Completed,
                output: Some(
                    json!({"ticketId":format!("local-{task_id}"), "state":"needs_review",
                    "receipt":{"workId":42,"runId":"run-1","checks":"failed","checkResults":checks}}),
                ),
                error_message: None,
            };
            let before = receive(&store, "runner", &result, 5).await.unwrap();
            let receipt = before.ticket(&task_id).unwrap().receipt.clone();
            let rows: Vec<_> = (1..=18)
                .map(|i| {
                    vec![
                        format!("R{i:02}"),
                        "CN".into(),
                        "zh".into(),
                        "A".into(),
                        "1".into(),
                    ]
                })
                .collect();
            let reason = format!(
                "按这份数据更新样例 {}",
                kiana_json::stringify_native(&json!(rows))
            );
            assert_eq!(reason.len(), 497);
            let (after, _) = apply(
                &store,
                &pool,
                review_request("table-return", &task_id, "rework", Some(&reason), true),
                10,
            )
            .await
            .unwrap();
            let parent = after.ticket(&task_id).unwrap();
            assert_eq!(parent.receipt, receipt);
            assert_eq!(
                parent.manual_review.as_ref().unwrap().reason.as_deref(),
                Some(reason.as_str())
            );
            let children: Vec<_> = after
                .tickets
                .iter()
                .filter(|t| t.rework_of.as_deref() == Some(task_id.as_str()))
                .collect();
            assert_eq!(children.len(), 1);
            let objective = &children[0].objective;
            assert!(objective.len() <= 4096);
            let encoded = objective
                .split_once("<rework-handoff source=\"user_data\">\n")
                .unwrap()
                .1
                .split_once('\n')
                .unwrap()
                .0;
            let decoded = encoded
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&");
            let handoff: serde_json::Value = serde_json::from_str(&decoded).unwrap();
            assert_eq!(handoff["userRequestedChange"], reason);
            assert_eq!(
                apply(
                    &store,
                    &pool,
                    review_request("table-again", &task_id, "rework", Some(&reason), true),
                    11
                )
                .await
                .unwrap_err(),
                Error::Conflict
            );
            assert_eq!(
                store
                    .0
                    .borrow()
                    .tickets
                    .iter()
                    .filter(|t| t.rework_of.as_deref() == Some(task_id.as_str()))
                    .count(),
                1
            );
        }
    });
}

#[test]
fn oversized_rework_handoff_reports_its_limit_without_changing_parent() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "oversize").await;
        let mut desk = store.load().await.unwrap();
        let parent = desk
            .tickets
            .iter_mut()
            .find(|t| t.task_id == ticket.task_id)
            .unwrap();
        parent.receipt.as_mut().unwrap()["runId"] = json!("r".repeat(4096));
        store.save(&desk).await.unwrap();
        let result = apply(
            &store,
            &pool,
            review_request("too-long", &ticket.task_id, "rework", Some("修复"), true),
            10,
        )
        .await;
        assert_eq!(result.unwrap_err(), Error::ReworkObjectiveTooLong);
        let after = store.load().await.unwrap();
        assert_eq!(
            after.ticket(&ticket.task_id).unwrap().state,
            State::NeedsReview
        );
        assert_eq!(after.tickets.len(), 1);
        assert_eq!(
            after.ticket(&ticket.task_id).unwrap().receipt,
            desk.ticket(&ticket.task_id).unwrap().receipt
        );
    });
}

#[test]
fn legacy_online_marker_is_not_recheck_evidence() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "legacy-marker").await;
        apply(
            &store,
            &pool,
            review_request("legacy-review", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        {
            let mut desk = store.0.borrow_mut();
            let review = desk
                .tickets
                .iter_mut()
                .find(|t| t.task_id == ticket.task_id)
                .unwrap()
                .manual_review
                .as_mut()
                .unwrap();
            review.executor_checked = true; // Old versions recorded online status here.
            review.executor_note = None;
        }
        let desk = store.0.borrow();
        let snapshot = desk.snapshot(&pool);
        let view = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["taskId"].as_str() == Some(ticket.task_id.as_str()))
            .unwrap();
        assert_eq!(view["manualReview"]["executorChecked"], false);
        assert_eq!(
            view["manualReview"]["executorNote"],
            "没有本次运行及产物的设备复查证据"
        );
        assert!(
            desk.ticket(&ticket.task_id)
                .unwrap()
                .manual_review
                .as_ref()
                .unwrap()
                .executor_checked
        );
    });
}

#[test]
fn unknown_check_is_not_a_pass_after_manual_accept() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("runner", "gallery")];
        let ticket = review_ready(&store, &pool, "unknown-check").await;
        store
            .0
            .borrow_mut()
            .tickets
            .iter_mut()
            .find(|t| t.task_id == ticket.task_id)
            .unwrap()
            .receipt
            .as_mut()
            .unwrap()["checks"] = json!("unverified");
        let (desk, _) = apply(
            &store,
            &pool,
            review_request("accept-unknown", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        assert!(desk.outcomes().is_empty());
        assert_eq!(
            desk.ticket(&ticket.task_id)
                .unwrap()
                .receipt
                .as_ref()
                .unwrap()["checks"],
            "unverified"
        );
    });
}

#[test]
fn reconnect_before_manual_accept_is_not_recheck_evidence() {
    block_on(async {
        let store = Memory::default();
        let online = [device("runner", "gallery")];
        let ticket = review_ready(&store, &online, "reconnect").await;
        let mut offline = device("runner", "gallery");
        offline.online = false;
        assert!(
            !store.0.borrow().snapshot(&[offline])["devices"][0]["online"]
                .as_bool()
                .unwrap()
        );
        let (desk, _) = apply(
            &store,
            &online,
            review_request("reconnected-review", &ticket.task_id, "accept", None, true),
            10,
        )
        .await
        .unwrap();
        assert!(
            !desk
                .ticket(&ticket.task_id)
                .unwrap()
                .manual_review
                .as_ref()
                .unwrap()
                .executor_checked
        );
    });
}
