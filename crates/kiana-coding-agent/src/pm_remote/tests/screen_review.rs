use super::review::ReviewChoice;
use super::*;

#[test]
fn review_card_shows_criteria_conclusion_reason_and_actions() {
    let view = json!({
        "conversation": [],
        "tickets": [{
            "taskId": "pm-r-0", "project": "gallery", "device": "runner",
            "state": "needs_review", "attention": "needs_review",
            "objective": "写入文件", "acceptanceCriteria": ["file:README.md exists", "测试通过"],
            "reasonCode": "checks_unverifiable", "reason": "验收条件无法检查",
            "receipt": {"workId": 42, "runId": "run-1", "checks": "unverified",
                "checkResults": [{"family": "file_exists", "status": "passed"}, {"family": "tests_passed", "status": "failed"}]}
        }]
    });
    let list = rows(&view, 2);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].review, Some(("pm-r-0".into(), ReviewChoice::Open)));
    let mut ui = Ui {
        view,
        draft: Editor::default(),
        page: 2,
        selected: 0,
        scroll: 0,
        notice: String::new(),
        confirm: None,
        pending_criteria_for: None,
        pending_rework_for: None,
        review_for: None,
        hits: Hits::new(1, 1),
        theme: Theme::detect(),
    };
    assert!(ui.activate().is_none());
    assert_eq!(ui.review_for.as_deref(), Some("pm-r-0"));
    let card = ui.items();
    assert_eq!(card.len(), 3);
    let details = &card[0].details;
    assert!(details.contains("执行端结论：未验证"));
    assert!(details.contains("原因类别：验收条件无法检查（checks_unverifiable）"));
    assert!(details.contains("file:README.md exists · 通过"));
    assert!(details.contains("测试通过 · 未通过"));
    assert!(details.contains("执行结果未在设备上复查"));

    // Cancel closes the card without an action.
    ui.selected = 2;
    assert!(ui.activate().is_none());
    assert!(ui.review_for.is_none());
    assert_eq!(ui.page, 2);

    // Accept submits a confirmed manual acceptance for the exact ticket.
    ui.selected = 0;
    assert!(ui.activate().is_none());
    ui.selected = 0;
    let action = ui.activate().expect("accept action");
    let Action::Review {
        task_id,
        decision,
        reason,
        confirmed,
        ..
    } = action
    else {
        panic!("expected review action");
    };
    assert_eq!(task_id, "pm-r-0");
    assert_eq!(decision, ReviewDecision::Accept);
    assert_eq!(reason, None);
    assert!(confirmed);

    // Rework moves to the compose page and sends the entered sentence.
    ui.select_page(2);
    ui.selected = 0;
    assert!(ui.activate().is_none());
    assert_eq!(ui.review_for.as_deref(), Some("pm-r-0"));
    ui.selected = 1;
    assert!(ui.activate().is_none());
    assert_eq!(ui.page, 0);
    assert_eq!(ui.pending_rework_for.as_deref(), Some("pm-r-0"));
    assert!(
        ui.activate().is_none(),
        "empty rework reason must not submit"
    );
    ui.draft.text = "请补充测试".into();
    let action = ui.activate().expect("rework action");
    let Action::Review {
        decision,
        reason,
        confirmed,
        ..
    } = action
    else {
        panic!("expected rework action");
    };
    assert_eq!(decision, ReviewDecision::Rework);
    assert_eq!(reason.as_deref(), Some("请补充测试"));
    assert!(confirmed);
}

#[test]
fn state_labels_distinguish_manual_acceptance_and_rework() {
    let view = json!({"tickets": [
        {"taskId":"a","project":"gallery","state":"accepted_manual","objective":"一","acceptanceCriteria":[]},
        {"taskId":"b","project":"gallery","state":"reworked","objective":"二","acceptanceCriteria":[]}
    ]});
    let list = rows(&view, 1);
    assert!(list[0].title.contains("已验收（人工）"));
    assert!(list[1].title.contains("已退回返工"));
}
