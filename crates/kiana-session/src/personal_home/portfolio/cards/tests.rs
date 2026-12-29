//! The desktop and browser share these trust and receipt boundaries.
use super::super::origin;
use super::super::queue::{Request, queue_request};
use super::*;
use crate::subagent::follow_up::FollowUpInbox;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn a_local_hint_never_confers_a_new_binding_or_enters_the_desk() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let project = root.join("local-only-dir");
    fs::create_dir(&project).unwrap();
    link(root, &project, "photos").unwrap();
    let file = directory(root).join("project-paths.json");
    let index = fs::read(&file).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(
        terminal_location(root, "photos").unwrap(),
        project.canonicalize().unwrap()
    );
    for view in [inspect(root).unwrap(), overview(root).unwrap()] {
        assert!(!kiana_json::stringify(&view).contains("local-only-dir"));
    }
    // Older profiles have just the opaque binding. Explicit re-link restores it.
    fs::remove_file(&file).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    link(root, &project, "photos").unwrap();
    assert_eq!(fs::read(&file).unwrap(), index);
    let original = root.join("saved");
    fs::rename(&project, &original).unwrap();
    fs::create_dir(&project).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    fs::remove_dir(&project).unwrap();
    fs::rename(original, &project).unwrap();
    unlink(root, &project, "photos").unwrap();
    assert!(terminal_location(root, "photos").is_err());
    assert!(!fs::read_to_string(file).unwrap().contains("local-only-dir"));
}

#[test]
fn a_rejected_review_key_never_replaces_the_users_contract() {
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
    let card = DispatchCard::existing(root, &id, None).unwrap();
    let original = card.confirm(root, None, true).unwrap().review_key.unwrap();
    let stale = DispatchCard::existing(root, &id, None).unwrap();
    let batch = || review_batch(root, &[(&id, project.path())]).unwrap();
    assert_eq!(batch()[0].review_key, original);
    // Simulate another writer changing the reviewed contract before launch.
    update(root, |state| {
        state.tickets[0].objective = "Check something else".into();
        Ok(())
    })
    .unwrap();
    assert_ne!(batch()[0].review_key, original);
    assert!(stale.confirm(root, None, true).is_err());
    let row = &overview(root).unwrap()["tickets"][0];
    assert_eq!(row["activity"]["confirmRequested"], true);
    assert_eq!(row["state"], "queued");
}

#[test]
fn failure_acknowledgement_and_retry_never_rewrite_the_original_verdict() {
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
    for state in [State::Running, State::Failed] {
        update(root, |data| {
            let t = &mut data.tickets[0];
            t.state = state;
            t.updated_at_ms += 1;
            Ok(())
        })
        .unwrap();
    }
    let original = projection::snapshot(root).unwrap().tickets[0].clone();
    let view = || inspect(root).unwrap()["tickets"][0]["activity"].clone();
    let activity = view();
    assert!(activity["startedAtMs"].is_number());
    assert_eq!(
        activity["reports"],
        json!([{"state":"failed","read":false,"atMs":original.updated_at_ms}])
    );
    assert_eq!(view(), activity);
    assert!(acknowledge(root, &id, "accepted").is_err());
    acknowledge(root, &id, "failed").unwrap();
    acknowledge(root, &id, "failed").unwrap();
    assert_eq!(view()["reports"][0]["read"], true);
    let card = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
    let card_json = serde_json::to_value(&card).unwrap();
    assert!(card_json["ticket"].is_null());
    assert_eq!(card_json["parent"], id);
    assert!(
        card_json["objective"]
            .as_str()
            .unwrap()
            .contains("Try again")
    );
    assert_eq!(card_json["origin"][0]["source"], "follow-up");
    assert_eq!(card_json["origin"][0]["text"], "Try again");
    assert!(card_json["origin"][0]["atMs"].as_u64().unwrap() > 0);
    assert!(card_json["origin"][0].get("excerpt").is_none());
    assert_eq!(projection::snapshot(root).unwrap().tickets.len(), 1);
    let retry = card.confirm(root, None, false).unwrap();
    assert_ne!(retry.id, id);
    assert!(retry.review_key.is_some());
    assert!(retry.parallel_ids.is_empty());
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 2);
    assert_eq!(state.tickets[0], original);
    let ticket = &state.tickets[1];
    assert_eq!(ticket.state, State::Queued);
    assert_eq!(ticket.acceptance_criteria, original.acceptance_criteria);
    assert_eq!(ticket.origin[0].text, "Try again");
    assert_eq!(state.activity[&retry.id].parent.as_ref(), Some(&id));
    let activity = view();
    assert_eq!(
        activity["reports"],
        json!([{"state":"failed","read":true,"atMs":original.updated_at_ms}])
    );
    assert!(activity.get("confirmRequested").is_none());
}

#[test]
fn completed_rework_preserves_each_original_until_confirmation() {
    for status in [State::Accepted, State::NeedsReview, State::Failed] {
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
        if status == State::Accepted {
            // An accepted ticket must have a recorded accepted run. A failed
            // write must not persist an unsupported verdict.
            let before = projection::snapshot(root).unwrap().tickets;
            assert!(
                update(root, |state| {
                    state.tickets[0].state = State::Accepted;
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(projection::snapshot(root).unwrap().tickets, before);
        }
        update(root, |state| {
            state.tickets[0].state = status;
            if status == State::Accepted {
                state.tickets[0].receipt = Some(Receipt {
                    work_id: 1,
                    work_uid: "work-uid".into(),
                    run_id: Some("run-1".into()),
                    lifecycle: "accepted".into(),
                    evidence: 0,
                    phase: None,
                    progress: None,
                });
            }
            state.tickets[0].device = Some(DeviceScope {
                write: false,
                execute: false,
                network: false,
            });
            Ok(())
        })
        .unwrap();
        let original = projection::snapshot(root).unwrap().tickets[0].clone();
        let discarded = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        drop(discarded);
        assert_eq!(
            projection::snapshot(root).unwrap().tickets,
            vec![original.clone()]
        );
        let card = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        let duplicate = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        let retry = card.confirm(root, None, false).unwrap();
        assert!(duplicate.confirm(root, None, false).is_err());
        let state = projection::snapshot(root).unwrap();
        assert_eq!(state.tickets.len(), 2);
        assert_eq!(state.tickets[0], original);
        assert_eq!(state.tickets[1].device, original.device);
        assert_eq!(state.activity[&retry.id].parent.as_ref(), Some(&id));
    }
}

#[test]
fn change_summary_counts_only_builtin_successes_without_private_arguments() {
    let evidence = |tool, host, status| {
        serde_json::from_value(json!({
            "seq":1,"tool":tool,"hostBuiltin":host,"status":status,"arguments":{"path":"private"},
            "argsSha256":"a","outputSha256":"b"
        }))
        .unwrap()
    };
    let summary = activity::Operations::from_evidence(&[
        evidence("write", true, "succeeded"),
        evidence("edit", false, "succeeded"),
        evidence("bash", true, "failed"),
        evidence("bash", true, "succeeded"),
    ]);
    assert_eq!(
        json!(summary),
        json!({"writes":1,"edits":0,"commands":1,"failed":1})
    );
    assert!(summary.valid(4));
    assert!(!summary.valid(2));
}

#[test]
fn queued_follow_up_appends_only_the_new_quote_and_rejects_a_stale_card() {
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
    let original = projection::snapshot(root).unwrap().tickets[0].clone();
    let card = DispatchCard::existing(root, &id, Some("同时检查 README")).unwrap();
    let stale = DispatchCard::existing(root, &id, Some("顺便跑测试")).unwrap();
    let confirmed = card.confirm(root, None, false).unwrap();
    assert_eq!(confirmed.id, id);
    assert!(confirmed.review_key.is_some());
    assert!(confirmed.parallel_ids.is_empty());
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    let ticket = &state.tickets[0];
    assert_eq!(ticket.state, State::Queued);
    assert_eq!(ticket.objective, original.objective);
    assert_eq!(ticket.acceptance_criteria, original.acceptance_criteria);
    assert_eq!(ticket.created_at_ms, original.created_at_ms);
    assert_eq!(ticket.origin.len(), 1);
    assert_eq!(ticket.origin[0].source, "follow-up");
    assert_eq!(ticket.origin[0].text, "同时检查 README");
    assert!(ticket.origin[0].at_ms > 0);
    assert!(stale.confirm(root, None, false).is_err());
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        1
    );
}

#[test]
fn running_follow_up_appends_only_and_does_not_launch() {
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
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.updated_at_ms += 1;
        Ok(())
    })
    .unwrap();
    let before = projection::snapshot(root).unwrap().tickets[0].clone();
    let card = DispatchCard::existing(root, &id, Some("继续处理边界情况")).unwrap();
    let confirmed = card.confirm(root, None, true).unwrap();
    assert_eq!(confirmed.id, id);
    assert!(confirmed.review_key.is_none());
    assert!(confirmed.parallel_ids.is_empty());
    assert_eq!(confirmed.follow_up_origin_len, Some(1));
    assert!(!confirmed.follow_up_duplicate);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    let ticket = &state.tickets[0];
    assert_eq!(ticket.state, State::Running);
    assert_eq!(ticket.objective, before.objective);
    assert_eq!(ticket.origin.len(), 1);
    assert_eq!(ticket.origin[0].source, "follow-up");
    assert_eq!(ticket.origin[0].text, "继续处理边界情况");
    assert!(ticket.updated_at_ms >= before.updated_at_ms);
    let row = &inspect(root).unwrap()["tickets"][0];
    assert!(row["activity"].get("confirmRequested").is_none());
}

#[tokio::test]
async fn running_follow_up_reaches_running_worker() {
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
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.updated_at_ms += 1;
        Ok(())
    })
    .unwrap();
    let seen = projection::snapshot(root).unwrap().tickets[0].origin.len();
    let wake = Arc::new(tokio::sync::Notify::new());
    let woken = Arc::clone(&wake);
    let inbox = Arc::new(FollowUpInbox::new().with_ack(move |_| woken.notify_one()));
    let watcher = super::super::follow_up::watch(
        root.to_path_buf(),
        id.clone(),
        seen,
        Arc::clone(&inbox),
        None,
    );
    let confirmed = DispatchCard::existing(root, &id, Some("继续处理边界情况"))
        .unwrap()
        .confirm(root, None, true)
        .unwrap();
    assert_eq!(confirmed.follow_up_origin_len, Some(1));
    assert!(!confirmed.follow_up_duplicate);
    let messages = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let messages = inbox.drain();
            if !messages.is_empty() {
                break messages;
            }
            wake.notified().await;
        }
    })
    .await
    .expect("follow-up never reached the running worker");
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("用户追加要求"));
    assert!(messages[0].contains("继续处理边界情况"));
    assert!(inbox.drain().is_empty());
    watcher.stop().await;
}

#[test]
fn follow_up_dedupes_the_same_text_across_timestamps() {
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
    let quote = |at_ms: u64, text: &str| Quote {
        at_ms,
        source: "follow-up".into(),
        text: text.into(),
        excerpt: None,
    };
    // Queued：时间戳不同的同一句话不重复添加。
    assert!(matches!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(1, "排队时追加要求")
        ))
        .unwrap(),
        FollowUp::Appended
    ));
    assert!(matches!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(2, "排队时追加要求")
        ))
        .unwrap(),
        FollowUp::Appended
    ));
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        1
    );
    // Running：返回 duplicate 而不是再加一条。
    update(root, |state| {
        state.tickets[0].state = State::Running;
        Ok(())
    })
    .unwrap();
    match update(root, |state| {
        apply_follow_up(state, 0, quote(3, "运行中追加要求"))
    })
    .unwrap()
    {
        FollowUp::Running {
            origin_len,
            duplicate,
        } => {
            assert_eq!(origin_len, 2);
            assert!(!duplicate);
        }
        FollowUp::Appended => panic!("running follow-up must report the running branch"),
    }
    match update(root, |state| {
        apply_follow_up(state, 0, quote(4, "运行中追加要求"))
    })
    .unwrap()
    {
        FollowUp::Running {
            origin_len,
            duplicate,
        } => {
            assert_eq!(origin_len, 2);
            assert!(duplicate);
        }
        FollowUp::Appended => panic!("running follow-up must report the running branch"),
    }
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        2
    );
    // 旧卡在工单结束后不能把结果重新排队。
    update(root, |state| {
        state.tickets[0].state = State::NeedsReview;
        Ok(())
    })
    .unwrap();
    assert!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(5, "运行中追加要求")
        ))
        .is_err()
    );
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets[0].state, State::NeedsReview);
    assert_eq!(state.tickets[0].origin.len(), 2);
}

#[test]
fn cancelled_follow_up_is_rejected() {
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
    cancel(root, &id).unwrap();
    let error = DispatchCard::existing(root, &id, Some("再试一次"))
        .err()
        .unwrap();
    assert!(error.contains("取消"), "{error}");
    assert!(
        projection::snapshot(root).unwrap().tickets[0]
            .origin
            .is_empty()
    );
}

#[test]
fn queued_handoffs_store_origin_quotes_and_reject_invalid_ones() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let request = |origin: Vec<Quote>| Request {
        delivery: None,
        device: None,
        alias: "photos",
        objective: "Check",
        checks: vec!["file:index.txt exists".into()],
        incoming: None,
        after: vec![],
        view: None,
        team: None,
        origin,
    };
    let quote = Quote {
        at_ms: 123,
        source: "entry-1".into(),
        text: "把标题改成蓝色".into(),
        excerpt: None,
    };
    let id = queue_request(root, request(vec![quote.clone()])).unwrap();
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.version, 8);
    assert_eq!(state.tickets[0].origin, vec![quote.clone()]);

    let same = queue_request(root, request(vec![quote.clone()])).unwrap();
    assert_eq!(same, id);
    assert_eq!(projection::snapshot(root).unwrap().tickets.len(), 1);
    let extra = Quote {
        at_ms: 456,
        source: "entry-2".into(),
        text: "同时把宽度设为 10".into(),
        excerpt: None,
    };
    let same = queue_request(root, request(vec![quote.clone(), extra.clone()])).unwrap();
    assert_eq!(same, id);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    assert_eq!(state.tickets[0].origin, vec![quote, extra]);

    let path = crate::personal_home::directory(root).join("portfolio.json");
    let before = fs::read(&path).unwrap();
    let invalid = Quote {
        at_ms: 1,
        source: "".into(),
        text: "x".into(),
        excerpt: None,
    };
    assert!(queue_request(root, request(vec![invalid])).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn origin_quotes_keep_time_source_redaction_and_verbatim_excerpts() {
    let timestamp = "2026-12-26T08:30:00+08:00";
    let at = origin::message_time(timestamp);
    assert_eq!(
        at,
        u64::try_from(
            chrono::DateTime::parse_from_rfc3339(timestamp)
                .unwrap()
                .timestamp_millis()
        )
        .unwrap()
    );
    assert_eq!(origin::message_time("not a timestamp"), 0);

    let quote = origin::capture(
        at,
        "entry-1",
        "  请修好登录，token=sk-xyz123，然后跑测试  ",
        "修复登录",
    )
    .unwrap();
    assert_eq!(quote.at_ms, at);
    assert_eq!(quote.source, "entry-1");
    assert_eq!(quote.excerpt, None);
    assert!(quote.text.starts_with("请修好登录"));
    assert!(quote.text.ends_with("然后跑测试"));
    assert!(quote.text.contains("[redacted]"));
    assert!(!quote.text.contains("sk-xyz123"));
    assert_eq!(quote.text, quote.text.trim());

    assert!(origin::capture(at, "entry-1", " \n\t ", "task").is_none());
    assert!(origin::capture(at, "", "hello", "task").is_none());
    assert!(origin::capture(at, "bad\nsource", "hello", "task").is_none());

    let filler = "这是一段与任务无关的说明文字。".repeat(300);
    let target = "manifest.json 的 ready 字段必须为 true。";
    let long = format!("{filler}{target}{filler}");
    let selected = origin::capture(
        at,
        "entry-2",
        &long,
        "生成 manifest.json，ready 必须为 true",
    )
    .unwrap();
    let before = filler.chars().count();
    let target_chars = target.chars().count();
    let expected = format!(
        "截取第 {}–{} 个字符（原文共 {} 个字符）",
        before + 1,
        before + target_chars,
        before * 2 + target_chars
    );
    assert_eq!(selected.text, target);
    assert_eq!(selected.excerpt.as_deref(), Some(expected.as_str()));
    assert!(long.contains(&selected.text));
    assert!(selected.text.len() <= 4096);

    let plain = "甲".repeat(5000);
    let fallback = origin::capture(at, "entry-3", &plain, "zzz").unwrap();
    assert_eq!(fallback.text, "甲".repeat(1365));
    assert_eq!(
        fallback.excerpt.as_deref(),
        Some("截取第 1–1365 个字符（原文共 5000 个字符）")
    );
}

#[test]
fn execution_prompt_appends_verbatim_quotes_with_conflict_rule() {
    assert_eq!(origin::append_prompt("任务".into(), &[]), "任务");
    let quote = Quote {
        at_ms: 0,
        source: "entry-1".into(),
        text: "原文内容".into(),
        excerpt: Some("截取第 1–4 个字符（原文共 8 个字符）".into()),
    };
    let prompt = origin::append_prompt("任务书".into(), &[quote]);
    assert!(prompt.starts_with("任务书\n\n用户原话"));
    assert!(prompt.contains("以原话为准"));
    assert!(prompt.contains("在结果中指出"));
    assert!(prompt.contains("时间：时间未知"));
    assert!(prompt.contains("出处：entry-1"));
    assert!(prompt.contains("截取第 1–4 个字符（原文共 8 个字符）"));
    assert!(prompt.ends_with("\n原文内容"));
    let timed = origin::append_prompt(
        "任务书".into(),
        &[Quote {
            at_ms: 1,
            source: "s".into(),
            text: "x".into(),
            excerpt: None,
        }],
    );
    assert!(timed.contains("时间："));
    assert!(!timed.contains("时间未知"));
}
