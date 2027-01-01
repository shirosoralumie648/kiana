use super::*;

fn notice(id: u32, revision: u32, text: &str) -> AgendaReminderNotice {
    AgendaReminderNotice {
        id,
        revision,
        text: text.into(),
        local_time: "2042-03-07 08:00".into(),
        status: AgendaReminderStatus::Claimed,
    }
}

#[test]
fn a_reply_that_did_not_arrive_shows_next_to_a_due_reminder() {
    let mut reminders = Reminders::default();
    assert_eq!(reminders.banner(), None);
    assert!(!reminders.add_replies(Vec::new()));

    assert!(reminders.add_replies(vec!["alice 还没回信\x07 #1".into()]));
    assert_eq!(reminders.banner().unwrap(), "alice 还没回信 #1");
    reminders.shown = Some((Instant::now(), "待办提醒 #7".into()));
    assert_eq!(
        reminders.banner().unwrap(),
        "待办提醒 #7  ·  alice 还没回信 #1"
    );
    reminders.add_replies(vec!["bob 还没回信 #2".into()]);
    assert!(reminders.banner().unwrap().contains("2 件回信要看"));
}

fn agenda(items: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "items": items })
}

#[test]
fn broken_reply_file_does_not_hide_a_claimed_agenda_reminder() {
    let mut reminders = Reminders::default();
    let view = agenda(serde_json::json!([{
        "id": 7, "done": false, "text": "交报告",
        "reminder": { "revision": 2, "status": "claimed" }
    }]));
    assert!(reminders.apply_reply_result(Err("坏文件".into())));
    assert!(reminders.finish_poll(Ok(vec![notice(7, 2, "交报告")]), || Ok(view)));
    let banner = reminders.banner().unwrap();
    assert!(banner.contains("待办提醒 #7"), "{banner}");
    assert!(
        reminders
            .reply_error()
            .unwrap()
            .contains("回信记录读取失败")
    );
    assert_eq!(reminders.visible.len(), 1);
    assert!(reminders.apply_reply_result(Ok(vec![])));
    assert!(reminders.reply_error().is_none());
}

#[test]
fn blocked_panel_rechecks_visible_without_claiming_new_reminders() {
    let now = Instant::now();
    let mut reminders = Reminders {
        owner: Some("owner".into()),
        ..Default::default()
    };
    reminders.visible.push((now, notice(7, 2, "旧提醒")));
    reminders.shown = Some((now, "旧提醒".into()));
    assert!(
        reminders.refresh_blocked(now, || Ok(agenda(serde_json::json!([{
            "id": 7, "done": false, "text": "改期了",
            "reminder": { "revision": 3, "status": "pending" }
        }]))))
    );
    assert!(reminders.visible.is_empty());
    assert!(reminders.banner().is_none());
    assert!(reminders.pending.is_none());
    assert!(reminders.next.is_none());

    // A still-valid banner schedules another check in five seconds even
    // though ordinary claiming is disabled while a panel is open.
    reminders.visible.push((now, notice(8, 4, "另一项")));
    assert_eq!(
        reminders.next_deadline(now, false, true),
        Some(now + Duration::from_secs(5))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn completed_claim_waits_for_panel_and_slow_reply_does_not_block_it() {
    let (release, waiting) = tokio::sync::oneshot::channel::<()>();
    let mut agenda = Some(tokio::spawn(async { vec![notice(7, 2, "交报告")] }));
    let mut reply = Some(tokio::spawn(async move { waiting.await }));
    while !agenda.as_ref().unwrap().is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(take_finished(false, &mut agenda).is_none());
    assert!(agenda.is_some());
    assert!(take_finished(false, &mut reply).is_none());
    let notices = take_finished(true, &mut agenda).unwrap().await.unwrap();
    assert_eq!(notices[0].id, 7);
    assert!(take_finished(true, &mut reply).is_none());
    release.send(()).unwrap();
    reply.take().unwrap().await.unwrap().unwrap();
}

#[test]
fn visible_banner_reads_current_text_without_resetting_its_deadline() {
    let started = Instant::now();
    let mut visible = vec![(started, notice(7, 2, "旧标题"))];
    let mut shown = Some((started, "待办提醒 #7 · 2042-03-07 08:00 · 旧标题".into()));
    let view = agenda(serde_json::json!([{
        "id": 7,
        "done": false,
        "text": "新标题",
        "reminder": { "revision": 2, "status": "claimed" }
    }]));

    assert!(refresh_banner(&mut visible, &mut shown, &view));
    assert_eq!(visible[0].0, started);
    assert_eq!(visible[0].1.text, "新标题");
    let (shown_at, label) = shown.as_ref().unwrap();
    assert_eq!(*shown_at, started);
    assert!(label.contains("新标题"), "{label}");
    assert!(!label.contains("旧标题"), "{label}");
    assert!(!refresh_banner(&mut visible, &mut shown, &view));
}

#[test]
fn edited_or_removed_sibling_turns_a_multi_notice_back_into_current_single_text() {
    let started = Instant::now();
    let mut visible = vec![
        (started, notice(7, 2, "旧的七")),
        (started, notice(8, 3, "旧的八")),
    ];
    let mut shown = Some((started, "2 项待办到时 · :work agenda 查看 · #7 #8".into()));
    let view = agenda(serde_json::json!([
        {
            "id": 7,
            "done": false,
            "text": "新的七",
            "reminder": { "revision": 2, "status": "claimed" }
        },
        {
            "id": 8,
            "done": true,
            "text": "新的八",
            "reminder": { "revision": 3, "status": "claimed" }
        }
    ]));

    assert!(refresh_banner(&mut visible, &mut shown, &view));
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].1.text, "新的七");
    let (_, label) = shown.as_ref().unwrap();
    assert_eq!(label, "待办提醒 #7 · 2042-03-07 08:00 · 新的七");
}

#[test]
fn stale_revision_or_disabled_reminder_clears_the_banner() {
    for item in [
        serde_json::json!({
            "id": 7, "done": false, "text": "新标题",
            "reminder": { "revision": 3, "status": "claimed" }
        }),
        serde_json::json!({
            "id": 7, "done": false, "text": "新标题",
            "reminder": { "revision": 2, "status": "missed" }
        }),
        serde_json::json!({ "id": 7, "done": false, "text": "新标题" }),
    ] {
        let started = Instant::now();
        let mut visible = vec![(started, notice(7, 2, "旧标题"))];
        let mut shown = Some((started, "旧横幅".into()));
        assert!(refresh_banner(
            &mut visible,
            &mut shown,
            &agenda(serde_json::json!([item]))
        ));
        assert!(visible.is_empty());
        assert!(shown.is_none());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn reminder_and_reply_error_remain_visible_in_both_work_homes() {
    use kiana_config::settings::{FingerprintExpectation, SettingsScope};
    let dir = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut ui = reply::tests::desk_ui(dir.path()).await;
            let settings = ui.session.settings_manager();
            ui.reminders.shown = Some((Instant::now(), "待办提醒 #7 · 交报告".into()));
            ui.reminders.reply_failed = true;
            for enabled in [false, true] {
                settings
                    .set_value(
                        SettingsScope::Global,
                        "work.conversationHome",
                        enabled.into(),
                        &FingerprintExpectation::Any,
                    )
                    .unwrap();
                for (cols, rows) in [(80, 24), (120, 36)] {
                    let screen = ui.render(cols, rows, false);
                    assert!(
                        screen.contains("待办提醒 #7"),
                        "home={enabled}, {cols}x{rows}"
                    );
                    assert!(
                        screen.contains("回信记录读取失败"),
                        "home={enabled}, {cols}x{rows}"
                    );
                }
            }
            ui.session.dispose();
        })
        .await;
}
