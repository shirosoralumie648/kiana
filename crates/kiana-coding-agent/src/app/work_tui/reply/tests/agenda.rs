use super::*;

#[tokio::test(flavor = "current_thread")]
async fn only_direct_home_typing_can_add_a_reminder() {
    let dir = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut ui = desk_ui(dir.path()).await;
            let owner = ui.reminders.owner.clone().unwrap();
            let input = "明天九点提醒我开会";
            *ui.draft() = Editor::new(input);
            assert!(!ui.submit_typed_agenda(input, None).unwrap());
            ui.clear_home_draft();
            ui.draft().recall(input);
            assert!(!ui.submit_typed_agenda(input, None).unwrap());
            ui.clear_home_draft();
            ui.edit_chat(&format!("\x1b[200~{input}\x1b[201~"));
            assert!(!ui.submit_typed_agenda(input, None).unwrap());
            ui.clear_home_draft();
            for query in [
                "今天是谁提醒我开会的",
                "添加待办功能在哪里",
                "添加待办 怎么用",
                "提醒我一下刚才聊的内容",
            ] {
                ui.edit_chat(query);
                assert!(!ui.submit_typed_agenda(query, None).unwrap());
                ui.clear_home_draft();
            }
            for ambiguous in [
                "明天提醒我开会",
                "明天九点提醒我开会改到十点",
                "明天九点提醒我开会行不行",
            ] {
                ui.edit_chat(ambiguous);
                assert!(ui.key("\r").await.is_err());
                assert_eq!(ui.draft().text, ambiguous);
                ui.clear_home_draft();
            }
            for c in input.chars() {
                ui.key(&c.to_string()).await.unwrap();
            }
            assert_eq!(ui.session.desk_agenda(&owner).unwrap()["version"], 0);
            ui.key("\r").await.unwrap();
            assert!(ui.form.as_ref().unwrap().help.contains("09:00"));
            assert!(ui.form.as_ref().unwrap().help.contains("开会"));
            ui.key("\x1b").await.unwrap();
            assert!(ui.form.is_none());
            assert_eq!(ui.draft().text, input);
            ui.key("\r").await.unwrap();
            ui.key("\r").await.unwrap();
            assert_eq!(ui.draft().text, input);
            assert_eq!(ui.session.desk_agenda(&owner).unwrap()["version"], 0);
            ui.key("\r").await.unwrap();
            let frame = ui.render(100, 24, false);
            assert!(frame.contains("开会"));
            ui.finish_usage_review_paint((100, 24), true);
            ui.key(" ").await.unwrap();
            ui.key("\r").await.unwrap();
            let Page::Document(_, receipt) = &ui.page else {
                panic!("未显示待办回执");
            };
            assert!(receipt.contains(":work agenda remove 1"));
            let saved = ui.session.desk_agenda(&owner).unwrap();
            assert_eq!(saved["items"][0]["text"], "开会");
            assert_eq!(saved["items"][0]["reminder"]["status"], "pending");
            assert!(ui.pending.is_none());
            ui.session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn saving_needs_a_full_active_agenda_preview_at_this_size() {
    let dir = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut ui = desk_ui(dir.path()).await;
            let owner = ui.reminders.owner.clone().unwrap();
            let input = "明天九点提醒我核对所有会议记录和待办后再寄出合同";
            ui.edit_chat(input);
            ui.key("\r").await.unwrap();
            ui.key(" ").await.unwrap();
            assert!(ui.key("\r").await.is_err());
            let narrow = ui.render(31, 7, false);
            ui.finish_usage_review_paint((31, 7), true);
            assert!(narrow.contains("放大窗口"));
            assert!(ui.key("\r").await.is_err());
            let wide = ui.render(100, 24, false);
            assert!(wide.contains("核对所有会议记录和待办后再寄出合同"));
            ui.finish_usage_review_paint((100, 24), false);
            assert!(ui.key("\r").await.is_err());
            let shown = ui.render(100, 24, false);
            assert!(shown.contains("09:00"));
            ui.finish_usage_review_paint((100, 24), true);
            ui.usage_review_check_size((31, 7));
            assert!(ui.key("\r").await.is_err());
            assert_eq!(ui.draft().text, input);
            assert_eq!(ui.session.desk_agenda(&owner).unwrap()["version"], 0);
            ui.session.dispose();
        })
        .await;
}
