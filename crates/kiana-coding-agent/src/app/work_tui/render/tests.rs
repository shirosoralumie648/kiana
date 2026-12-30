use super::*;
use crate::terminal_ui::locale::Locale;

#[tokio::test(flavor = "current_thread")]
async fn conversation_home_is_opt_in_and_keeps_progress_entry() {
    use kiana_config::settings::{FingerprintExpectation, SettingsScope};
    let dir = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut ui = reply::tests::desk_ui(dir.path()).await;
            let settings = ui.session.settings_manager();
            ui.locale = Locale::Chinese;
            ui.theme = Theme::Plain;
            assert!(!ui.conversation_home());
            settings
                .set_value(
                    SettingsScope::Global,
                    "work.conversationHome",
                    true.into(),
                    &FingerprintExpectation::Any,
                )
                .unwrap();
            for (cols, rows) in [(80, 24), (120, 36), (200, 50)] {
                let screen = ui.render(cols, rows, false);
                assert!(screen.contains("今天想从哪件事开始"));
                assert!(!screen.contains("使用团队模板"));
                assert!(!screen.contains("任务总览"));
            }
            let screen = ui.render(120, 36, false);
            assert!(screen.contains("未选择模型"));
            assert!(screen.contains(&ui.locale.permission(ui.session.permission_mode())));
            ui.pending = Some(reply::Reply::pending_for_test());
            let screen = ui.render(120, 36, false);
            assert!(screen.contains("停止"));
            assert!(screen.contains("追加"));
            let job = ui.pending.take().unwrap().job;
            job.abort();
            assert!(job.await.unwrap_err().is_cancelled());

            install_home_tasks(&mut ui);
            check_home_layout(&mut ui);
            check_home_scroll(&mut ui);
            check_home_limit(&mut ui);
            for target in [
                home_row("pending-card", 0),
                home_row("ticket/task-1", 0),
                home_row("ticket/task-5", 4),
            ] {
                ui.pointer(target, 0, mouse::Gesture::Click).await.unwrap();
                assert!(ui.page == Page::Home);
            }
            let screen = ui.render(120, 36, true);
            let (target, x) = click_label(&ui, &screen, "交付 0");
            assert_eq!(target, home_row("ticket/task-0", 0));
            ui.begin_pointer_action();
            ui.pointer(target, x, mouse::Gesture::Click).await.unwrap();
            assert!(matches!(&ui.page, Page::Ticket(id) if id == "task-0"));
            ui.root(Page::Home);
            ui.key("\x1b2").await.unwrap();
            assert!(ui.page == Page::Progress);
            ui.root(Page::Home);
            settings
                .set_value(
                    SettingsScope::Global,
                    "work.conversationHome",
                    false.into(),
                    &FingerprintExpectation::Any,
                )
                .unwrap();
            assert!(!ui.conversation_home());
            ui.pointer(home_row("ticket/task-0", 0), 0, mouse::Gesture::Click)
                .await
                .unwrap();
            assert!(ui.page == Page::Home);
            assert!(ui.render(120, 36, false).contains("使用团队模板"));
            ui.session.dispose();
        })
        .await;
}

fn home_row(key: &str, slot: usize) -> Target {
    Target::HomeProgress {
        key: key.into(),
        slot,
        narrow: false,
    }
}

fn install_home_tasks(ui: &mut Ui) {
    use serde_json::json;
    let now = chrono::Utc::now().timestamp_millis();
    ui.portfolio["tickets"] = json!(
        (0..6)
            .map(|i| {
                json!({
                    "id":format!("task-{i}"), "objective":format!("交付 {i}"), "project":"画廊",
                    "state":match i { 0=>"needs_review",5=>"accepted",_=>"running" },
                    "updatedAtMs":now, "delivery":"正在整理"
                })
            })
            .collect::<Vec<_>>()
    );
    ui.progress = ui.progress_view.overview(&ui.board, &ui.portfolio);
}

fn check_home_layout(ui: &mut Ui) {
    for (width, height) in [(80, 24), (120, 36), (200, 50)] {
        let screen = ui.render(width, height, false);
        assert!(screen.contains("4 件在做 · 1 件等你"), "{screen}");
        assert!(screen.contains("正在整理"));
        for i in 0..5 {
            assert!(screen.contains(&format!("交付 {i}")), "{screen}");
        }
        assert!(!screen.contains("交付 5"));
    }
    ui.portfolio["tickets"][4]["state"] = "queued".into();
    ui.progress = ui.progress_view.overview(&ui.board, &ui.portfolio);
    assert!(ui.render(120, 36, false).contains("交付 4"));
    let narrow = ui.render(80, 24, false);
    assert!(!narrow.contains("交付 4"));
    assert!(narrow.contains("3 件在做 · 1 件等你"));
    assert_eq!(
        pointer::shortcut("Alt+2"),
        Some(Target::Command("progress"))
    );
    install_home_tasks(ui);
}

fn click_label(ui: &Ui, screen: &str, label: &str) -> (Target, usize) {
    // A plain frame erases each terminal row before writing its contents.
    let (y, prefix) = screen
        .split("\x1b[2K")
        .skip(1)
        .enumerate()
        .find_map(|(y, line)| line.split_once(label).map(|(prefix, _)| (y, prefix)))
        .expect("visible label");
    let pos = mouse::Pointer::click_at(visible_width(prefix), y);
    let (target, x) = ui.hits.target(pos).expect("action on the displayed label");
    (target.clone(), x)
}

fn check_home_limit(ui: &mut Ui) {
    ui.portfolio["tickets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id":"task-6", "objective":"交付 6", "project":"画廊", "state":"running",
            "updatedAtMs":chrono::Utc::now().timestamp_millis(), "delivery":"正在整理"
        }));
    ui.progress = ui.progress_view.overview(&ui.board, &ui.portfolio);
    for (cols, rows) in [(80, 24), (120, 36), (200, 50)] {
        let screen = ui.render(cols, rows, true);
        assert!(screen.contains("5 件在做 · 1 件等你"));
        assert!(screen.contains("交付 4"));
        assert!(!screen.contains("交付 5") && !screen.contains("交付 6"));
        let (target, _) = click_label(ui, &screen, "交付 4");
        assert_eq!(
            target,
            Target::HomeProgress {
                key: "ticket/task-4".into(),
                slot: 4,
                narrow: cols == 80
            }
        );
    }

    // Done sorts before unknown. The fifth visible row must survive the two
    // delivered rows that precede it in the complete progress list.
    ui.portfolio["tickets"][4]["state"] = "accepted".into();
    ui.portfolio["tickets"][6]["state"] = "future".into();
    ui.progress = ui.progress_view.overview(&ui.board, &ui.portfolio);
    let full = ui.progress_items();
    assert!(progress::is_delivered(&full[4]) && progress::is_delivered(&full[5]));
    assert_eq!(full[6].key, "ticket/task-6");
    let screen = ui.render(120, 36, true);
    assert!(!screen.contains("交付 4") && !screen.contains("交付 5"));
    assert_eq!(
        click_label(ui, &screen, "交付 6").0,
        home_row("ticket/task-6", 4)
    );
    assert!(!ui.render(80, 24, true).contains("交付 6"));
    install_home_tasks(ui);
}

fn check_home_scroll(ui: &mut Ui) {
    ui.history = (0..40)
        .map(|i| (format!("问题 {i}"), format!("答复 {i}")))
        .collect();
    ui.offset = 10;
    ui.render(120, 36, false);
    assert_eq!(ui.offset, 10);
    let (_, total, height) = ui.chat_size.unwrap();
    let first = total - height - ui.offset;
    ui.progress.items[2].detail = "更新内容".repeat(48);
    assert!(ui.render(120, 36, false).contains("更新内容"));
    assert_eq!(ui.chat_size.unwrap().2, height);
    assert_eq!(ui.offset, 10);
    ui.progress.items.retain(|row| row.id != "task-4");
    ui.render(120, 36, false);
    let (_, total, height) = ui.chat_size.unwrap();
    assert_eq!(total - height - ui.offset, first);
    ui.history.clear();
    ui.offset = 0;
    install_home_tasks(ui);
}

#[test]
fn work_title_prefers_pending_and_can_be_disabled() {
    assert_eq!(
        Locale::Chinese.work_title(true, 2, true, 3).as_deref(),
        Some("Kiana · 需要你 2")
    );
    assert_eq!(
        Locale::Chinese.work_title(true, 0, true, 2).as_deref(),
        Some("Kiana · 在做 · 2 分钟")
    );
    assert_eq!(
        Locale::Chinese.work_title(true, 0, false, 0).as_deref(),
        Some("Kiana · 做完了")
    );
    assert_eq!(Locale::Chinese.work_title(false, 2, true, 3), None);
    assert_eq!(
        Locale::English.work_title(true, 1, false, 0).as_deref(),
        Some("Kiana · Needs you 1")
    );
}
