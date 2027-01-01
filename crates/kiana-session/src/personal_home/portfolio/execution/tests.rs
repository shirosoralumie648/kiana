use super::*;

fn fallback_receipt() -> Receipt {
    Receipt {
        work_id: 1,
        work_uid: "work-uid".into(),
        run_id: Some("run-00000000-0000-0000-0000-000000000001".into()),
        lifecycle: "rejected".into(),
        evidence: 0,
        phase: None,
        progress: None,
    }
}

#[test]
fn recording_execution_evidence_upgrades_portfolio_without_inventing_history() {
    use crate::subagent::{ExternalModelFailureKind, WorkExecutionEvidence};

    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Run checks",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let old = fallback_receipt();
    update(root, |state| {
        state.version = 10;
        state.tickets[0].receipt = Some(old.clone());
        Ok(())
    })
    .unwrap();
    let before = projection::snapshot(root).unwrap();
    assert_eq!(before.version, 10);
    assert!(
        !before.tickets[0]
            .receipt
            .as_ref()
            .unwrap()
            .has_execution_evidence()
    );

    let mut current = old.clone();
    current.run_id = Some(new_run_id().0);
    current.lifecycle = "submitted".into();
    current.progress = Some(
        serde_json::from_value(serde_json::json!({
            "revision": 3,
            "escalated": false,
            "workerStatus": "failed",
            "toolCalls": 0,
            "execution": {"status": "model_failure", "kind": "network", "noActions": true}
        }))
        .unwrap(),
    );
    assert!(!current.valid(1, 10));
    assert!(current.valid(1, EXECUTION_EVIDENCE_VERSION));
    let mut conflicting = current.clone();
    conflicting.evidence = 1;
    assert!(!conflicting.valid(1, EXECUTION_EVIDENCE_VERSION));

    update(root, |state| {
        state.tickets[0].archive_receipt(Some(&current));
        state.tickets[0].receipt = Some(current.clone());
        Ok(())
    })
    .unwrap();
    let after = projection::snapshot(root).unwrap();
    assert_eq!(after.version, EXECUTION_EVIDENCE_VERSION);
    let row = &after.tickets[0];
    assert_eq!(row.receipt_history[0].receipt, old);
    assert_eq!(
        row.receipt
            .as_ref()
            .unwrap()
            .progress
            .as_ref()
            .unwrap()
            .execution,
        Some(WorkExecutionEvidence::ModelFailure {
            kind: ExternalModelFailureKind::Network,
            no_actions: true,
        })
    );
}

#[test]
fn claim_clears_the_receipt_left_by_a_follow_up_fallback() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    // 追加要求没送到，run 结束退回 Queued，上一 Run 的 receipt 还在。
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::Queued;
        ticket.receipt = Some(fallback_receipt());
        Ok(())
    })
    .unwrap();
    // 旧 claim 只写 Running + reserved_run_id 不清 receipt：写前校验拒绝。
    let refused = update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.reserved_run_id = Some(new_run_id().0);
        Ok(())
    });
    assert!(refused.is_err());
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].state,
        State::Queued
    );
    // 新 claim 顺手清掉 receipt 和 site_check，校验通过。
    update(root, |state| {
        begin_run(&mut state.tickets[0]);
        Ok(())
    })
    .unwrap();
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets[0].state, State::Running);
    assert!(state.tickets[0].receipt.is_none());
    assert_eq!(state.tickets[0].receipt_history.len(), 1);
    assert_eq!(
        state.tickets[0].receipt_history[0].receipt,
        fallback_receipt()
    );
    assert_eq!(state.version, 10);
    assert!(state.tickets[0].site_check.is_none());
    assert!(state.tickets[0].reserved_run_id.is_some());
}

#[test]
fn changed_receipts_and_rework_keep_distinct_original_snapshots() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    update(root, |state| {
        state.version = 9;
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.receipt = Some(fallback_receipt());
        Ok(())
    })
    .unwrap();
    let before = projection::snapshot(root).unwrap();
    assert_eq!(before.version, 9);
    assert!(before.tickets[0].receipt_history.is_empty());
    let ticket = before.tickets[0].clone();
    let mut revised = fallback_receipt();
    revised.evidence = 1;
    record(root, &ticket, State::NeedsReview, Some(revised.clone())).unwrap();
    super::super::auto::rework(root, &id, "Needs another check").unwrap();
    let state = projection::snapshot(root).unwrap();
    let row = &state.tickets[0];
    assert!(row.receipt.is_none());
    assert_eq!(row.receipt_history.len(), 2);
    assert_eq!(row.receipt_history[0].receipt, fallback_receipt());
    assert_eq!(row.receipt_history[1].receipt, revised);
    assert_ne!(row.receipt_history[0].id, row.receipt_history[1].id);
    assert_eq!(row.receipt_history[1].objective, "Check");
    assert!(row.objective.contains("Needs another check"));
    let view = super::super::projection::inspect_filtered(root, Some("photos")).unwrap();
    assert_eq!(
        view["tickets"][0]["receiptHistory"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn changing_queued_boundary_preserves_the_previous_brief_once() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    update(root, |state| {
        state.tickets[0].receipt = Some(fallback_receipt());
        Ok(())
    })
    .unwrap();
    super::super::auto::apply_boundary(root, &id, "Only read files").unwrap();
    update(root, |state| {
        begin_run(&mut state.tickets[0]);
        Ok(())
    })
    .unwrap();
    let state = projection::snapshot(root).unwrap();
    let ticket = &state.tickets[0];
    assert_eq!(ticket.receipt_history.len(), 1);
    assert_eq!(ticket.receipt_history[0].objective, "Check");
    assert_eq!(ticket.receipt_history[0].receipt, fallback_receipt());
    assert!(ticket.objective.contains("Only read files"));
}

// claim 时的 ticket：origin 为空，和生产的 claim 一致；追加的 quote 由 push_follow_up 单独写。
fn claimed_running_ticket(root: &Path) -> Ticket {
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.reserved_run_id = Some("run-00000000-0000-0000-0000-000000000001".into());
        Ok(())
    })
    .unwrap();
    projection::snapshot(root).unwrap().tickets[0].clone()
}

fn push_follow_up(root: &Path) {
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.origin.push(Quote {
            at_ms: ticket.updated_at_ms + 1,
            source: "follow-up".into(),
            text: "继续处理边界情况".into(),
            excerpt: None,
        });
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_undelivered_follow_up_sends_the_handoff_back_to_the_queue() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let ticket = claimed_running_ticket(root);
    assert!(ticket.origin.is_empty());
    push_follow_up(root);
    let status = record_after_run(
        root,
        &ticket,
        State::NeedsReview,
        Some(fallback_receipt()),
        0,
    )
    .unwrap();
    assert_eq!(status, State::Queued);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets[0].state, State::Queued);
    assert!(state.tickets[0].reserved_run_id.is_none());
    assert!(state.tickets[0].receipt.is_some());
}

#[test]
fn take_reports_only_token_counters_bound_to_the_stopped_run() {
    let mut receipt = fallback_receipt();
    assert!(receipt.token_stop_prefix().is_empty());
    receipt.progress = Some(
        serde_json::from_value(serde_json::json!({
            "revision": 4, "escalated": false, "workerStatus": "failed",
            "stopReason": "token_capped", "checks": "unverified", "toolCalls": 9,
            "execution": {"status":"token_budget", "limit":14081, "used":16857, "step":4}
        }))
        .unwrap(),
    );
    assert!(receipt.valid(1, EXECUTION_EVIDENCE_VERSION));
    assert!(!receipt.valid(1, EXECUTION_EVIDENCE_VERSION - 1));
    assert!(receipt.token_stop_prefix().contains("第 4 步"));
    receipt.progress.as_mut().unwrap().execution = None;
    assert_eq!(
        receipt.token_stop_prefix(),
        "用到了 token 上限，助手已停止。 "
    );
    receipt.progress.as_mut().unwrap().stop_reason =
        Some(crate::subagent::SubagentStopReason::CostCapped);
    assert!(receipt.token_stop_prefix().is_empty());
}

#[test]
fn a_delivered_follow_up_keeps_the_outcome() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let ticket = claimed_running_ticket(root);
    assert!(ticket.origin.is_empty());
    push_follow_up(root);
    let status = record_after_run(
        root,
        &ticket,
        State::NeedsReview,
        Some(fallback_receipt()),
        1,
    )
    .unwrap();
    assert_eq!(status, State::NeedsReview);
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].state,
        State::NeedsReview
    );
}

#[test]
fn approval_expiry_upgrades_only_the_affected_portfolio_and_survives_archival() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Run checks",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let old = fallback_receipt();
    update(root, |state| {
        state.version = EXECUTION_EVIDENCE_VERSION;
        state.tickets[0].receipt = Some(old.clone());
        Ok(())
    })
    .unwrap();
    assert_eq!(
        projection::snapshot(root).unwrap().version,
        EXECUTION_EVIDENCE_VERSION
    );
    let mut expired = old.clone();
    expired.progress = Some(
        serde_json::from_value(serde_json::json!({
            "revision": 3, "escalated": false, "workerStatus": "failed",
            "stopReason": "permission_denied", "reasonCode": "approval_expired"
        }))
        .unwrap(),
    );
    assert!(!expired.valid(1, EXECUTION_EVIDENCE_VERSION));
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::NeedsReview;
        ticket.archive_receipt(Some(&expired));
        ticket.receipt = Some(expired.clone());
        Ok(())
    })
    .unwrap();
    let saved = projection::snapshot(root).unwrap();
    assert_eq!(saved.version, APPROVAL_EXPIRY_VERSION);
    assert_eq!(saved.tickets[0].receipt_history[0].receipt, old);
    assert_eq!(
        projection::inspect(root).unwrap()["tickets"][0]["delivery"],
        "未通过验收，需核对 · 审批过期，未及时处理"
    );
    update(root, |state| {
        begin_run(&mut state.tickets[0]);
        Ok(())
    })
    .unwrap();
    let next = projection::snapshot(root).unwrap();
    assert_eq!(next.tickets[0].receipt_history[1].receipt, expired);
    assert_eq!(next.tickets[0].delivery(&next), "执行中，尚未验收");
    let mut proposal = plan::Proposal::parse(
        serde_json::json!({
            "project":"photos", "objective":"Create index", "deliverable":"file",
            "out_of_scope":[], "acceptanceCriteria":["file:new.txt exists"]
        }),
        "Create index",
    )
    .unwrap();
    proposal
        .attach_quote(capture(1, "entry", "Create index", "").unwrap())
        .unwrap();
    proposal
        .queue(
            root,
            &DeskView {
                scope: projection::desk_scope(root, "photos"),
                facts: false,
                topic: None,
                review: false,
            },
        )
        .unwrap();
    let mixed = projection::snapshot(root).unwrap();
    assert_eq!(mixed.version, plan::SCOPE_VERSION);
    assert_eq!(mixed.tickets[0].receipt_history[1].receipt, expired);
    assert_eq!(mixed.tickets[0].delivery(&mixed), "执行中，尚未验收");
}

#[test]
fn only_quoted_exclusions_and_explicit_guards_enter_the_new_contract() {
    let user = "帮我修好 demo 的 inventory.py，让测试通过，不要改测试文件，修完跑一遍 pytest";
    let mut proposal = plan::Proposal::parse(serde_json::json!({
        "project":"demo", "objective":"修好 inventory.py", "deliverable":"代码",
        "out_of_scope":["修改任何测试文件", "新增无关功能", "提交代码或推送", "protect-file:settings.toml"],
        "acceptanceCriteria":["file:inventory.py exists", "tests_passed:pytest -q"],
    }), user).unwrap();
    let legacy = proposal.delivery.clone();
    assert_eq!(legacy.frozen().len(), 4);
    proposal
        .attach_quote(capture(1, "request", user, "").unwrap())
        .unwrap();
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "demo").unwrap();
    let view = DeskView {
        scope: projection::desk_scope(root, "demo"),
        facts: false,
        topic: None,
        review: false,
    };
    let card = DispatchCard::proposal(root, &proposal, "draft", &view).unwrap();
    let shown = serde_json::json!(card);
    assert_eq!(
        shown["delivery"]["userExclusions"],
        serde_json::json!(["不要改测试文件"])
    );
    assert_eq!(
        shown["coverage"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["clause"].is_string())
            .count(),
        2
    );
    let id = card.confirm(root, Some(&view), false).unwrap().id;
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.version, plan::SCOPE_VERSION);
    let ticket = &state.tickets[0];
    assert_eq!(ticket.id, id);
    assert_eq!(
        ticket_contract(ticket, None).1,
        ["protect-tests:v1", "protect-file:settings.toml"]
    );
    let delivery = ticket.delivery.as_ref().unwrap();
    assert!(delivery.prompt(&ticket.objective).contains("新增无关功能"));
    assert!(!delivery.sources_match(&ticket.origin, plan::SCOPE_VERSION - 1));
    assert!(!delivery.sources_match(&[], plan::SCOPE_VERSION));
    let mut historical = ticket.clone();
    historical.delivery = Some(legacy);
    assert_eq!(ticket_contract(&historical, None).1.len(), 4);
    let next = DispatchCard::existing(root, &id, Some("别加无关功能")).unwrap();
    next.confirm(root, None, false).unwrap();
    let revised = projection::snapshot(root).unwrap();
    assert_eq!(
        ticket_contract(&revised.tickets[0], None).1,
        [
            "protect-tests:v1",
            "别加无关功能",
            "protect-file:settings.toml"
        ]
    );
    check_review_summary(&revised, &revised.tickets[0]);
    let mut fabricated = revised;
    let owner = fabricated.profile.clone();
    fabricated.version = APPROVAL_EXPIRY_VERSION;
    assert!(validate(&fabricated, &owner).is_err());
    fabricated.version = plan::SCOPE_VERSION;
    assert!(validate(&fabricated, &owner).is_ok());
    fabricated.tickets[0]
        .delivery
        .as_mut()
        .unwrap()
        .user_exclusions = Some(Vec::new());
    assert!(validate(&fabricated, &owner).is_err());
    update(root, |state| {
        begin_run(&mut state.tickets[0]);
        Ok(())
    })
    .unwrap();
    assert!(DispatchCard::existing(root, &id, Some("不要推送")).is_err());
}

fn check_review_summary(state: &Portfolio, original: &Ticket) {
    use crate::work_d0::control::protection::Outcome;
    let mut item = original.clone();
    item.state = State::NeedsReview;
    let (constraints, rules) = ticket_contract(&item, None);
    let intent = crate::work_d0::intent::GoalContract::from_work_spec(
        &item.objective,
        &item.acceptance_criteria,
        &constraints,
        &rules,
    )
    .unwrap()
    .revision()
    .0;
    item.receipt = Some(
        serde_json::from_value(serde_json::json!({
            "workId": 1, "workUid": "work", "runId":"run", "lifecycle": "submitted", "evidence":2,
            "progress": {
                "revision": 3, "escalated": false, "workerStatus": "success",
                "execution": {"status":"completed"}, "toolCalls": 2, "checks":"passed",
                "workspaceRevision": format!("git:{}", "b".repeat(40)),
                "checkResults": [
                    {"family": "file_exists", "status": "passed"},
                    {"family": "tests_passed", "status": "passed"}
                ],
                "prohibitions": [
                    {"clauseId": "must-not-1", "intent": intent, "outcome": "unchanged"},
                    {"clauseId": "must-not-2", "intent": intent, "outcome": "manual"},
                    {"clauseId": "must-not-3", "intent": intent, "outcome": "unchanged"}
                ]
            }
        }))
        .unwrap(),
    );
    assert!(item.receipt.as_ref().unwrap().valid(2, plan::SCOPE_VERSION));
    assert!(item.delivery(state).contains("执行记录里的自动检查都过了"));
    assert!(item.delivery(state).contains("尚未确认验收"));
    let rows = serde_json::json!(coverage::for_ticket(state, &item));
    let rows = rows.as_array().unwrap();
    assert!(
        rows.iter().any(|r| r["status"] == "manual"
            && r["requirement"].as_str().unwrap().contains("别加无关功能"))
    );
    assert!(
        rows.iter()
            .any(|r| r["status"] == "reported" && r["checkNumber"] == 2)
    );
    assert!(!rows.iter().any(|r| r["status"] == "verified"));
    check_long_brief(state, &item, intent);
    for outcome in [
        Outcome::Changed,
        Outcome::Deleted,
        Outcome::Unavailable,
        Outcome::Stale,
    ] {
        let mut bad = item.clone();
        bad.receipt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .prohibitions[0]
            .outcome = outcome;
        assert!(bad.manual_review(state).is_none());
        if outcome == Outcome::Changed {
            let rows = serde_json::json!(coverage::for_ticket(state, &bad));
            assert!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["status"] == "failed")
            );
        }
    }
    let mut stale = item.clone();
    let findings = &mut stale
        .receipt
        .as_mut()
        .unwrap()
        .progress
        .as_mut()
        .unwrap()
        .prohibitions;
    findings[1].intent += 1;
    assert!(stale.manual_review(state).is_none());
    for update in [
        serde_json::json!({"execution": null}),
        serde_json::json!({"workspaceRevision": null}),
        serde_json::json!({"toolCalls":0}),
        serde_json::json!({"checkResults":[]}),
        serde_json::json!({"checks":"failed"}),
        serde_json::json!({"escalated":true}),
    ] {
        let mut bad = item.clone();
        let mut current = serde_json::json!(bad.receipt);
        current["progress"]
            .as_object_mut()
            .unwrap()
            .extend(update.as_object().unwrap().clone());
        bad.receipt = Some(serde_json::from_value(current).unwrap());
        assert!(bad.manual_review(state).is_none());
    }
    item.receipt.as_mut().unwrap().lifecycle = "rejected".into();
    assert!(item.manual_review(state).is_none());
    assert!(item.delivery(state).contains("未通过验收"));
}

fn check_long_brief(state: &Portfolio, item: &Ticket, intent: u64) {
    let mut long = item.clone();
    // Four positive clauses from the quote and deliverable plus three frozen prohibitions.
    for total in [32, 33, 47] {
        long.objective = (0..total - 7)
            .map(|index| format!("条目{index}。"))
            .collect::<String>();
        let rows = serde_json::json!(coverage::for_ticket(state, &long));
        let shown = rows.as_array().unwrap();
        assert_eq!(shown.len(), total.min(33));
        let clauses = shown
            .iter()
            .filter(|row| row["clause"].is_string())
            .collect::<Vec<_>>();
        assert_eq!(clauses.len(), 3);
        for (i, expected) in ["reported", "manual", "reported"].iter().enumerate() {
            assert_eq!(clauses[i]["status"], *expected);
            assert_eq!(
                clauses[i]["clause"],
                format!("must-not-{} · 意图 v{intent}", i + 1)
            );
        }
        assert_eq!(clauses[1]["requirement"], "禁止事项 · 别加无关功能");
        if total == 32 {
            assert!(shown.iter().all(|row| row.get("omittedCount").is_none()));
        } else {
            assert_eq!(rows[32]["status"], "uncovered");
            assert_eq!(rows[32]["omittedCount"], total - 32);
            assert!(
                rows[32]["requirement"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("{} 条要求未展示", total - 32))
            );
        }
        assert_eq!(coverage::outstanding(state, &long), total);
    }
}
