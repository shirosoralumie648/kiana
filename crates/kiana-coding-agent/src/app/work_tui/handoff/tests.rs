use super::*;
use serde_json::{Value, json};

#[test]
fn work_receipt_must_match_every_identity_before_merging_results() {
    let ticket = example();
    let matches =
        |t: &Value| receipt_matches(t, 1, "work-uid-12345678", 3, "submitted", "run-12345678");
    assert!(matches(&ticket));
    for (path, replacement) in [
        ("workId", json!(2)),
        ("workUid", json!("other-work")),
        ("runId", json!("other-run")),
        ("lifecycle", json!("accepted")),
    ] {
        let mut changed = ticket.clone();
        changed["receipt"][path] = replacement;
        assert!(!matches(&changed), "{path}");
    }
    let mut changed = ticket.clone();
    changed["receipt"]["progress"]["revision"] = json!(4);
    assert!(!matches(&changed));
    changed = ticket.clone();
    changed["outdated"] = json!(true);
    assert!(!matches(&changed));
    let checks = vec!["README 标题改成 Hi".to_owned()];
    assert!(brief_matches(
        &ticket,
        "把 README 标题改成 Hi 并跑测试",
        &checks
    ));
    assert!(!brief_matches(&ticket, "另一个目标", &checks));
    assert!(!brief_matches(
        &ticket,
        "把 README 标题改成 Hi 并跑测试",
        &["其他检查".into()]
    ));
}

#[test]
fn opinions_do_not_turn_an_assistant_claim_into_evidence() {
    let mut ticket = accepted();
    assert!(!card(&ticket, None, false).contains("你提过的意见"));
    ticket["opinions"] = json!([{"before":"迁移","after":"复用","note":"先复用"}]);
    let output = card(&ticket, None, false);
    assert!(output.contains("迁移 → 复用"));
    assert!(output.contains("待核：没有对应依据"));
    assert!(!output.contains("已采纳"));
}

fn example() -> Value {
    json!({
        "id": "01a2a67c-1111-2222-3333-444455556666",
        "project": "demo",
        "state": "needs_review",
        "delivery": "待核对，尚未确认验收",
        "outdated": false,
        "waitingFor": [],
        "objective": "把 README 标题改成 Hi 并跑测试",
        "checks": ["README 标题改成 Hi"],
        "coverage": [{
            "requirement": "README 标题改成 Hi",
            "status": "uncovered",
            "label": "未覆盖",
            "reason": "未找到可确定对应的条件，请补充明确检查或人工核对。"
        }],
        "activity": {
            "parent": null,
            "reports": [{"atMs": 1, "state": "needs_review", "read": false}]
        },
        "receipt": {
            "workId": 1,
            "workUid": "work-uid-12345678",
            "runId": "run-12345678",
            "revision": 3,
            "lifecycle": "submitted",
            "evidence": 0,
            "progress": {
                "revision": 3,
                "checks": "passed",
                "workspaceRevision": "git:9ebdd7b5deadbeef+dirty:95b20dc1cafebabe",
                "operations": {"writes": 0, "edits": 0, "commands": 0, "failed": 0},
                "checkResults": [{"family": "file_exists", "status": "passed"}]
            }
        }
    })
}

fn accepted() -> Value {
    let mut t = example();
    t["state"] = json!("accepted");
    t["delivery"] = json!("该次版本已通过验收");
    t["coverage"] = json!([{
        "requirement": "README 标题改成 Hi",
        "status": "verified",
        "label": "已验证",
        "reason": "所列条件已通过，证据仅对应本次交付的记录版本。"
    }]);
    t["receipt"]["progress"]["checks"] = json!("passed");
    t["receipt"]["progress"]["operations"] = json!({
        "writes": 1, "edits": 0, "commands": 1, "failed": 0
    });
    t["receipt"]["progress"]["checkResults"] =
        json!([{"family": "file_exists", "status": "passed"}]);
    t
}

fn failed() -> Value {
    let mut t = example();
    t["state"] = json!("failed");
    t["delivery"] = json!("未通过验收，需核对");
    t["coverage"] = json!([{
        "requirement": "README 标题改成 Hi",
        "status": "failed",
        "label": "对应检查失败",
        "reason": "请核对所列条件、文件和本次执行记录。"
    }]);
    t["receipt"]["progress"]["checks"] = json!("failed");
    t["receipt"]["progress"]["operations"] = json!({
        "writes": 1, "edits": 0, "commands": 1, "failed": 0
    });
    t["receipt"]["progress"]["checkResults"] =
        json!([{"family": "tests_passed", "status": "failed"}]);
    t
}

fn files_extra() -> Extra {
    Extra {
        files: vec![ChangedFile {
            path: "README.md".into(),
            old_path: None,
            added: 2,
            removed: 1,
            counted: true,
            kind: FileKind::Modified,
        }],
        files_known: true,
        assistant: Some("我已经把标题改成 Hi，并跑了测试。".into()),
        terminal: Some(Terminal {
            status: "success".into(),
            stop_reason: None,
            error: None,
            reason: None,
            acceptance_failed: false,
        }),
        ..Extra::default()
    }
}

#[test]
fn example_first_screen_hides_internal_ids_and_reads_plainly() {
    let extra = Extra::default();
    let screen = card(&example(), Some(&extra), false);
    assert!(screen.contains("结论\n没做成：助手交回了结果，但项目还不能确认验收。"));
    assert!(screen.contains("改了什么\n文件改动尚无法确认"));
    assert!(screen.contains("怎么验证的\n自动检查：文件存在（通过）。"));
    assert!(screen.contains("风险\n"));
    assert!(screen.contains("要你做什么\n"));
    assert!(screen.contains("助手说\n"));
    assert!(screen.contains("技术细节（已收起，按 T 展开）"));
    for leaked in [
        "01a2a67c",
        "run-12345678",
        "work-uid-12345678",
        "git:9ebdd7b5",
        "workspaceRevision",
        "checkResults",
        "needs_review",
        "file_exists",
    ] {
        assert!(
            !screen.contains(leaked),
            "第一屏泄露了内部信息 {leaked}：\n{screen}"
        );
    }
}

#[test]
fn technical_details_are_collapsed_until_opened() {
    let extra = Extra::default();
    let closed = card(&example(), Some(&extra), false);
    let opened = card(&example(), Some(&extra), true);
    assert!(!closed.contains("01a2a67c-1111-2222-3333-444455556666"));
    assert!(opened.contains("技术细节（已展开，按 T 收起）"));
    assert!(opened.contains("01a2a67c-1111-2222-3333-444455556666"));
    assert!(opened.contains("run-12345678"));
    assert!(opened.contains("工作区版本"));
    assert!(opened.contains("git:9ebdd7b5"));
}

#[test]
fn assistant_words_stay_separate_from_the_verdict() {
    let mut extra = Extra::default();
    extra.assistant = Some("我把 README 改好了，测试也通过了。".into());
    let screen = card(&example(), Some(&extra), false);
    let conclusion_end = screen.find("\n\n改了什么").unwrap();
    assert!(!screen[..conclusion_end].contains("我把 README 改好了"));
    let said = screen.find("助手说\n").unwrap();
    assert!(screen[said..].contains("我把 README 改好了，测试也通过了。"));
}

#[test]
fn record_puts_raw_json_after_technical_details() {
    let extra = files_extra();
    let raw = "{\"id\":\"01a2a67c-1111-2222-3333-444455556666\"}";
    let text = record(&accepted(), Some(&extra), raw);
    let technical = text.find("技术细节（已展开，按 T 收起）").unwrap();
    let json = text.find("原始 JSON").unwrap();
    assert!(technical < json);
    assert!(text.ends_with(raw));
}

#[test]
fn accepted_ticket_fills_all_five_sections() {
    let extra = files_extra();
    let screen = card(&accepted(), Some(&extra), false);
    assert!(screen.contains("结论\n做成了：改了 1 个文件，自动检查通过。"));
    assert!(screen.contains("改了什么\nREADME.md  +2 −1"));
    assert!(screen.contains("怎么验证的\n自动检查：文件存在（通过）。"));
    assert!(!screen.contains("\n\n风险\n"));
    assert!(screen.contains("要你做什么\n"));
    assert!(screen.contains("管家推荐：按 A 收下。"));
}

#[test]
fn changed_files_do_not_prove_acceptance() {
    let mut extra = files_extra();
    let mut row = accepted();
    row["state"] = json!("needs_review");
    assert!(text::conclusion(&row, Some(&extra)).contains("自动检查也通过了"));
    for status in ["unverified", "failed", ""] {
        row["receipt"]["progress"]["checkResults"][0]["status"] = json!(status);
        let line = text::conclusion(&row, Some(&extra));
        assert!(
            !line.contains("基本做成") && !line.contains("自动检查也通过了"),
            "{line}"
        );
    }
    row["receipt"]["progress"]["checkResults"][0]["status"] = json!("passed");
    row["receipt"]["lifecycle"] = json!("rejected");
    assert!(text::conclusion(&row, Some(&extra)).contains("项目验收没有通过"));
    row["receipt"]["progress"]["prohibitions"] = json!([{"outcome":"changed"}]);
    assert!(text::conclusion(&row, Some(&extra)).contains("受保护文件"));
    extra.first_protection_failure = Some("不通过：改了 test_inventory.py".into());
    assert!(text::conclusion(&row, Some(&extra)).contains("不通过：改了 test_inventory.py"));
}

#[test]
fn manual_confirmation_and_a_missing_run_have_distinct_explanations() {
    let confirmed = json!({"state":"accepted_manual"});
    let line = text::conclusion(&confirmed, None);
    assert!(line.contains("已人工确认收下") && !line.contains("自动检查通过"));
    assert!(!line.contains("由你确认"));
    let local = json!({"state":"accepted_manual", "activity":{"deskConfirmation":{"atMs":1}}});
    let reviewed = text::conclusion(&local, None);
    assert!(reviewed.contains("由你确认") && reviewed.contains("项目尚未验收"));
    let missing = json!({"state":"failed"});
    let answer = assistant_text(&missing, Some(&Extra::default()));
    assert!(answer.contains("没有可核对的执行记录") && !answer.contains("等执行进程退出"));
}

#[test]
fn only_explicit_completion_can_distinguish_pending_strict_checks_from_execution_failure() {
    let mut row = example();
    let mut extra = files_extra();
    extra.terminal.as_mut().unwrap().status = "failed".into();
    let p = &mut row["receipt"]["progress"];
    p["checks"] = json!("unverified");
    p["workerStatus"] = json!("failed");
    p["checkResults"][0]["status"] = json!("unverified");
    assert!(text::conclusion(&row, Some(&extra)).starts_with("没做成"));
    row["receipt"]["progress"]["execution"] = json!({"status":"completed"});
    let output = card(&row, Some(&extra), false);
    assert!(output.contains("助手已执行完") && !output.contains("检查原因后按 R 重试"));
    assert!(output.contains("本次没有已保存的工具步骤") && !output.contains("中断前"));
    let details = card(&row, Some(&extra), true);
    assert!(details.contains("执行状态：completed") && details.contains("执行者终态：failed"));
    let stale = Extra {
        files_error: true,
        ..Extra::default()
    };
    let unavailable = card(&row, Some(&stale), false);
    assert!(unavailable.contains("暂时无法核对原项目的本次执行记录"));
    assert!(!unavailable.contains("助手已执行完") && !unavailable.contains("按 L 核对答复"));
    row["receipt"]["progress"]["stopReason"] = json!("error");
    assert!(text::conclusion(&row, Some(&extra)).starts_with("没做成"));
}

#[test]
fn authoritative_rejection_precedes_the_worker_unverified_notice() {
    let mut row = example();
    row["receipt"]["lifecycle"] = json!("rejected");
    row["receipt"]["progress"]["checks"] = json!("unverified");
    row["receipt"]["progress"]["checkResults"][0]["status"] = json!("unverified");
    row["receipt"]["progress"]["reasonCode"] = json!("checks_unverifiable");
    assert_eq!(
        text::conclusion(&row, Some(&files_extra())),
        "没做成：项目验收没有通过。"
    );
    let stale = Extra {
        files_error: true,
        ..Extra::default()
    };
    let previous = text::conclusion(&row, Some(&stale));
    assert!(previous.contains("工单回执显示项目已拒绝本次交付"));
    assert!(previous.contains("暂时无法核对原项目的本次执行记录"));
    let previous = card(&accepted(), Some(&stale), false);
    assert!(previous.contains("工单回执显示该次交付已通过验收"));
    assert!(!previous.contains("管家推荐：按 A 收下"));
}

#[test]
fn failed_ticket_explains_why_and_offers_row_actions() {
    let mut extra = files_extra();
    extra.terminal = Some(Terminal {
        status: "failed".into(),
        stop_reason: Some("turn_capped".into()),
        error: Some("acceptance criteria failed".into()),
        reason: None,
        acceptance_failed: true,
    });
    extra.assistant = None;
    let screen = card(&failed(), Some(&extra), false);
    assert!(screen.contains("结论\n没做成：自动检查没有通过：测试命令。"));
    assert!(screen.contains("改了什么\nREADME.md  +2 −1"));
    assert!(screen.contains("怎么验证的\n自动检查：测试命令（未通过）。"));
    assert!(screen.contains("未通过的要求：README 标题改成 Hi。"));
    assert!(screen.contains("风险\n"));
    let next = screen.find("要你做什么\n").unwrap();
    assert!(screen[next..].contains("按 R 重试"));
    assert!(screen[next..].contains("按 S 换人"));
    assert!(!screen[next..].contains("管家推荐：按 D 标成完成"));
    assert!(screen[next..].contains("按 L 看记录"));
    assert!(screen[next..].contains("已经做好的部分也会重做"));
}

#[test]
fn token_stop_leads_with_the_real_model_step_without_hiding_a_rejected_delivery() {
    let mut row = failed();
    row["receipt"]["lifecycle"] = json!("rejected");
    let p = &mut row["receipt"]["progress"];
    p["toolCalls"] = json!(9);
    p["workerTokens"] = json!(17000);
    p["leadTokens"] = json!(1919);
    p["workerStatus"] = json!("failed");
    p["stopReason"] = json!("token_capped");
    p["execution"] = json!({"status":"token_budget","limit":14081,"used":16857,"step":4});
    let mut extra = files_extra();
    extra.terminal.as_mut().unwrap().status = "failed".into();
    extra.terminal.as_mut().unwrap().stop_reason = Some("token_capped".into());
    extra.first_protection_failure = Some("受保护文件 test_inventory.py 被修改。".into());
    let screen = card(&row, Some(&extra), true);
    assert!(screen.starts_with("结论\n用到了 token 上限，停在第 4 步。"));
    assert!(screen.contains("计入助手独立额度 16857 token，上限 14081 token"));
    assert!(screen.contains("助手总用量（token）：17000"));
    assert!(screen.contains("规划用量（token）：1919"));
    assert!(!screen.contains("第 9 步"));
    assert!(screen.contains("没做成：受保护文件 test_inventory.py 被修改。"));
    assert!(screen.contains("测试命令（未通过）"));
    assert!(screen.contains("README.md  +2 −1"));
    assert!(screen.contains("已有改动不会自动撤销"));
    assert!(!screen.contains("按 D 标成完成"));
}

#[test]
fn a_stop_code_alone_never_identifies_the_budget_pool_or_the_model_step() {
    let mut row = example();
    let p = &mut row["receipt"]["progress"];
    p["workerStatus"] = json!("failed");
    p["stopReason"] = json!("token_capped");
    p["toolCalls"] = json!(9);
    p["checks"] = json!("unverified");
    p["reasonCode"] = json!("checks_unverifiable");
    for execution in [
        Value::Null,
        json!({"status":"token_budget","limit":30,"used":20,"step":4}),
        json!({"status":"token_budget","limit":20,"used":30,"step":0}),
    ] {
        row["receipt"]["progress"]["execution"] = execution;
        let line = text::conclusion(&row, None);
        assert!(line.starts_with("用到了 token 上限，助手已停止。"));
        assert!(!line.contains("第 ") && !line.contains("独立上限"));
        assert!(!line.contains("独立额度"));
    }
    row["receipt"]["progress"]["stopReason"] = json!("model_length_capped");
    assert!(!text::conclusion(&row, None).contains("token 上限"));
}

#[test]
fn timeout_card_says_where_it_stopped_and_what_was_saved() {
    let mut t = example();
    t["state"] = json!("failed");
    t["receipt"]["progress"]["operations"] = json!({
        "writes": 1, "edits": 0, "commands": 1, "failed": 0
    });
    let mut extra = files_extra();
    extra.steps = vec![
        Step {
            tool: "write".into(),
            label: "写入文件",
            ok: true,
            status: "succeeded".into(),
            tool_call_id: Some("call-1".into()),
            args_sha256: "args-hash".into(),
            output_sha256: "out-hash".into(),
        },
        Step {
            tool: "bash".into(),
            label: "运行命令",
            ok: false,
            status: "timed_out".into(),
            tool_call_id: Some("call-2".into()),
            args_sha256: "args-hash-2".into(),
            output_sha256: "out-hash-2".into(),
        },
    ];
    extra.terminal = Some(Terminal {
        status: "timed_out".into(),
        stop_reason: Some("time_capped".into()),
        error: None,
        reason: None,
        acceptance_failed: false,
    });
    let screen = card(&t, Some(&extra), false);
    assert!(screen.contains("结论\n没做成：助手超时了，没能在规定时间内做完。"));
    assert!(screen.contains("做到了哪一步，已保存：共 2 步（写入文件 1 次、运行命令 1 次）。"));
    assert!(!screen.contains("args-hash"));
}

#[test]
fn feedback_hint_requires_a_complete_safe_current_receipt() {
    let mut ticket = accepted();
    ticket["receipt"]["lifecycle"] = json!("accepted");
    let collapsed = card(&ticket, None, false);
    assert!(collapsed.contains("实际使用遇到问题？按 B"));
    let expanded = card(&ticket, None, true);
    assert!(expanded.contains("原 Work 所属会话"));
    assert!(!expanded.contains("/work run-annotate"));
    assert!(!expanded.contains("填写预期"));
    for (field, value) in [
        ("workUid", json!(null)),
        ("workUid", json!("123")),
        ("runId", json!(null)),
        ("runId", json!("run-1\n/work clear")),
    ] {
        let mut bad = ticket.clone();
        bad["receipt"][field] = value;
        assert!(!card(&bad, None, true).contains("实际使用遇到问题"));
    }
    let mut missing_revision = ticket.clone();
    missing_revision["receipt"]["progress"]["revision"] = json!(null);
    assert!(!card(&missing_revision, None, true).contains("实际使用遇到问题"));
    let mut unknown_outdated = ticket.clone();
    unknown_outdated["outdated"] = json!(null);
    assert!(!card(&unknown_outdated, None, true).contains("实际使用遇到问题"));
    let mut invalid_work = ticket.clone();
    invalid_work["receipt"]["workId"] = json!(0);
    assert!(!card(&invalid_work, None, true).contains("实际使用遇到问题"));
    let mut mismatch = ticket.clone();
    mismatch["receipt"]["lifecycle"] = json!("submitted");
    assert!(!card(&mismatch, None, true).contains("实际使用遇到问题"));
    let mut outdated = ticket.clone();
    outdated["outdated"] = json!(true);
    assert!(!card(&outdated, None, true).contains("实际使用遇到问题"));
    assert!(!card(&example(), None, true).contains("实际使用遇到问题"));
}

#[test]
fn failed_or_no_tool_calls_never_recommend_completion() {
    for (state, status, calls) in [
        ("failed", "failed", 1),
        ("needs_review", "failed", 1),
        ("needs_review", "success", 0),
    ] {
        let mut ticket = example();
        ticket["state"] = json!(state);
        ticket["receipt"]["progress"]["workerStatus"] = json!(status);
        ticket["receipt"]["progress"]["toolCalls"] = json!(calls);
        let screen = card(&ticket, None, false);
        assert!(!screen.contains("管家推荐：按 D 标成完成"));
        assert!(screen.contains("管家推荐：检查原因后按 R 重试"));
    }
    let mut extra = files_extra();
    extra.terminal.as_mut().unwrap().status = "failed".into();
    let screen = card(&example(), Some(&extra), false);
    assert!(screen.contains("管家推荐：检查原因后按 R 重试"));
}

#[test]
fn missing_tool_or_operation_counts_do_not_imply_no_work() {
    for (calls, operations) in [
        (
            Value::Null,
            json!({"writes": 0, "edits": 0, "commands": 0, "failed": 0}),
        ),
        (json!(1), Value::Null),
        (json!(1), json!({})),
        (json!(1), json!({"writes": 0})),
    ] {
        let mut ticket = example();
        ticket["receipt"]["progress"]["toolCalls"] = calls;
        ticket["receipt"]["progress"]["operations"] = operations;
        let screen = card(&ticket, None, false);
        let next = &screen[screen.find("要你做什么\n").unwrap()..];
        assert!(next.contains("先按 L 看记录"));
        assert!(!screen.contains("没有改任何文件"));
        assert!(!screen.contains("测试也没跑"));
        assert!(!next.contains("助手没有改文件也没有跑测试"));
        assert!(!next.contains("管家推荐：按 D 标成完成"));
    }
}

#[test]
fn completed_checks_with_manual_exclusions_are_not_an_acceptance_verdict() {
    let mut t = example();
    t["receipt"]["evidence"] = json!(2);
    let mut extra = files_extra();
    t["delivery"] =
        json!("做完了，执行记录里的自动检查都过了。还有一条禁止事项请你看一眼，项目尚未确认验收。");
    t["coverage"] = json!([
        {"status":"reported","requirement":"修完跑一遍 pytest","checkNumber":1},
        {"status":"manual","requirement":"禁止事项 · 别加无关功能"},
        {"status":"uncovered","requirement":"改对逻辑"}
    ]);
    let p = &mut t["receipt"]["progress"];
    p["workerStatus"] = json!("success");
    p["execution"] = json!({"status":"completed"});
    p["prohibitions"] = json!([{"outcome":"unchanged"},{"outcome":"manual"}]);
    p["toolCalls"] = json!(2);
    p["checkResults"] = json!([{"family":"tests_passed","status":"passed"}]);
    let screen = card(&t, Some(&extra), false);
    assert!(screen.contains("做完了，执行记录里的自动检查都过了"));
    assert!(screen.contains("项目尚未确认验收"));
    assert!(screen.contains("请你核对：禁止事项 · 别加无关功能"));
    assert!(screen.contains("尚未确认的要求：改对逻辑。"));
    assert!(!screen.contains("没做成") && !screen.contains("自动验收通过"));
    assert!(!offers_confirmation(&t));
    t["canReviewDelivery"] = json!(true);
    assert!(offers_confirmation(&t));
    assert!(card(&t, Some(&extra), false).contains("按 D 核对并收下"));
    t["coverage"][2]["omittedCount"] = json!(1);
    assert!(!offers_confirmation(&t));
    t["coverage"][2]["omittedCount"] = json!(null);
    t["assignment"] = json!({"run":"team"});
    assert!(!offers_confirmation(&t));
    t["assignment"] = json!(null);
    for outcome in [
        "changed",
        "created",
        "deleted",
        "stale",
        "missing_baseline",
        "unavailable",
    ] {
        t["receipt"]["progress"]["prohibitions"][0]["outcome"] = json!(outcome);
        assert!(!offers_confirmation(&t));
        assert!(!text::conclusion(&t, Some(&extra)).contains("自动检查都过了"));
    }
    t["receipt"]["progress"]["prohibitions"][0]["outcome"] = json!("unchanged");
    extra.terminal.as_mut().unwrap().status = "timed_out".into();
    assert!(!text::conclusion(&t, Some(&extra)).contains("自动检查都过了"));
    t["receipt"]["lifecycle"] = json!("rejected");
    assert!(!text::conclusion(&t, None).contains("自动检查都过了"));
}

#[test]
fn waiting_reasons_fit_narrow_cards_without_revealing_hidden_ids() {
    use crate::terminal_ui::style::wrap;
    use kiana_tui::text::visible_width;
    let id = "01a2a67c-1111-2222-3333-444455556667";
    for reason in [
        "前置 1 · 项目尚未验收",
        "Prerequisite 1 · Project acceptance pending",
    ] {
        let mut ticket = json!({"state":"queued", "outdated":false, "waitingFor":[id],
            "waitingDetails": format!("{reason}\n/work portfolio")});
        let closed = card(&ticket, None, false);
        assert!(closed.contains(reason) && !closed.contains(id));
        let open = card(&ticket, None, true);
        let lines = wrap(&open, 24);
        assert!(lines.iter().all(|line| visible_width(line) <= 24));
        assert!(lines.concat().contains(id));
        assert!(open.contains("/work portfolio") && !details::ticket_ready(&ticket));
        ticket["waitingFor"] = json!([]);
        assert!(!card(&ticket, None, false).contains(reason));
    }
}
