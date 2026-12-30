use super::*;

fn row(status: ListStatus, index: usize) -> Item {
    status.row(format!("ticket/{index}"), format!("任务 {index}"), "细节")
}

#[test]
fn project_states_keep_unknown_distinct_and_order_action_first() {
    use serde_json::json;
    let cases = [
        (json!({"state":"needs_review"}), false, ListStatus::Review),
        (json!({"state":"failed"}), true, ListStatus::Failed),
        (json!({"state":"running"}), false, ListStatus::Working),
        (json!({"state":"queued"}), true, ListStatus::Waiting),
        (json!({"state":"queued"}), false, ListStatus::Blocked),
        (json!({"state":"accepted"}), false, ListStatus::Done),
        (json!({"state":"accepted_manual"}), false, ListStatus::Done),
        (json!({"state":"future"}), false, ListStatus::Unknown),
    ];
    for (ticket, actionable, expected) in cases {
        assert_eq!(project_status(Some(&ticket), actionable), expected);
    }
    assert_eq!(project_status(None, false), ListStatus::Unknown);
    assert!(ListStatus::Waiting < ListStatus::Review);
    assert!(ListStatus::Review < ListStatus::Working);
    assert!(ListStatus::Working < ListStatus::Blocked);
    assert!(ListStatus::Blocked < ListStatus::Failed);
    assert!(ListStatus::Failed < ListStatus::Done);
}

#[test]
fn running_caption_changes_at_most_once_per_fifteen_seconds() {
    let mut cache = SummaryCache::default();
    let start = Instant::now();
    let key = (true, "ticket".to_owned());
    assert_eq!(cache.caption(key.clone(), "1/40", start), "1/40");
    assert_eq!(
        cache.caption(key.clone(), "2/40", start + Duration::from_secs(14)),
        "1/40"
    );
    assert_eq!(
        cache.caption(key.clone(), "3/40", start + Duration::from_secs(15)),
        "3/40"
    );
    assert_eq!(
        cache.caption(key, "4/40", start + Duration::from_secs(16)),
        "3/40"
    );
}

#[test]
fn completed_collapse_preserves_counts_and_is_expandable() {
    let items = || -> Vec<Item> { (0..5).map(|i| row(ListStatus::Done, i)).collect() };
    assert_eq!(progress_counts(&items()).delivered, 5);
    let collapsed = visible_progress(items(), false);
    assert_eq!(collapsed.len(), 1);
    assert_eq!(collapsed[0].key, "progress/completed-toggle");
    assert_eq!(visible_progress(items(), true).len(), 6);
    assert_eq!(
        visible_progress((0..3).map(|i| row(ListStatus::Done, i)).collect(), false).len(),
        3
    );
}

#[test]
fn pending_card_matches_the_single_actionable_review() {
    assert!(pending_card(false, false).is_none());
    for (dispatch, private) in [(true, false), (false, true), (true, true)] {
        let items = vec![pending_card(dispatch, private).unwrap()];
        assert_eq!(progress_counts(&items).needs, 1);
        assert_eq!(items[0].key, "pending-card");
        assert_eq!(items[0].title.contains("私密简报"), private);
    }
}

#[test]
fn one_waiting_two_working_and_five_done_keep_full_counts() {
    let mut items = vec![row(ListStatus::Waiting, 0)];
    items.extend((1..3).map(|i| row(ListStatus::Working, i)));
    items.extend((3..8).map(|i| row(ListStatus::Done, i)));
    assert_eq!(
        progress_counts(&items),
        Counts {
            needs: 1,
            working: 2,
            delivered: 5
        }
    );
    let visible = visible_progress(items, false);
    assert_eq!(visible.len(), 4);
    assert_eq!(visible[0].tag, ListStatus::Waiting.label());
    assert_eq!(visible[3].key, "progress/completed-toggle");
}

#[test]
fn progress_title_counts_the_same_rows_as_the_list() {
    let items = vec![row(ListStatus::Waiting, 1)];
    let title = progress_title(crate::terminal_ui::locale::Locale::default(), &items);
    assert_eq!(title, "需要你 1 · 进行中 / 在做 0 · 近 7 天已交付 0");
    assert_eq!(
        progress_counts(&items),
        Counts {
            needs: 1,
            working: 0,
            delivered: 0
        }
    );
}

#[test]
fn progress_counts_match_the_list_in_twenty_random_states() {
    let tags = [
        ListStatus::Waiting,
        ListStatus::Review,
        ListStatus::Working,
        ListStatus::Blocked,
        ListStatus::Paused,
        ListStatus::Failed,
        ListStatus::Done,
        ListStatus::Unknown,
    ];
    let mut seed: u64 = 0x9e3779b97f4a7c15;
    for case in 0..20 {
        let mut items = Vec::new();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let len = (seed >> 33) as usize % 12;
        for index in 0..len {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let tag = tags[(seed >> 33) as usize % tags.len()];
            items.push(row(tag, case * 100 + index));
        }
        let expected = Counts {
            needs: items
                .iter()
                .filter(|item| item.tag.contains("需要你"))
                .count(),
            working: items
                .iter()
                .filter(|item| item.tag == ListStatus::Working.label())
                .count(),
            delivered: items.iter().filter(|item| item.tag == "+ 完成").count(),
        };
        let counts = progress_counts(&items);
        assert_eq!(counts, expected, "第 {case} 组状态不一致");
        let title = progress_title(crate::terminal_ui::locale::Locale::default(), &items);
        assert!(title.contains(&format!("需要你 {}", expected.needs)));
        assert!(title.contains(&format!("在做 {}", expected.working)));
        assert!(title.contains(&format!("近 7 天已交付 {}", expected.delivered)));
        assert!(expected.needs + expected.working + expected.delivered <= items.len());
    }
}

#[test]
fn unknown_portfolio_state_is_kept_when_overview_does_not_project_it() {
    use serde_json::json;
    let board: Board = serde_json::from_value(json!({
        "version": 1, "profile": "test", "revision": 0,
        "teams": [], "runs": [], "turns": [], "clocks": {}
    }))
    .unwrap();
    let portfolio = json!({"tickets": [
        {"id": "future", "project": "P", "objective": "O", "state": "future"},
        {"id": "returned", "project": "P", "state": "reworked"},
        {"id": "cancelled", "project": "P", "objective": "C", "state": "cancelled"},
        {"id": "missing", "project": "P"},
        {"id": "null", "project": "P", "state": null},
        {"id": "number", "project": "P", "state": 9}
    ]});
    assert!(
        kiana_session::personal_home::progress::overview(&board, &portfolio)
            .items
            .is_empty()
    );
    let rows = unknown_tickets(&portfolio);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].key, "ticket/future");
    assert_eq!(rows[0].tag, ListStatus::Unknown.label());
}

#[test]
fn summary_throttle_never_delays_a_transition_out_of_running() {
    use kiana_session::personal_home::progress::{Group, Item as ProgressItem, Progress};
    use serde_json::json;
    let board: Board = serde_json::from_value(json!({
        "version": 1, "profile": "test", "revision": 0,
        "teams": [], "runs": [], "turns": [], "clocks": {}
    }))
    .unwrap();
    let mut cache = SummaryCache::default();
    let now = Instant::now();
    let mut progress = Progress {
        items: vec![ProgressItem {
            group: Group::Working,
            id: "t".into(),
            project: true,
            title: "T".into(),
            detail: "working".into(),
            at: 0,
        }],
        ..Default::default()
    };
    let running = json!({"tickets": [{"id": "t", "state": "running"}]});
    cache.apply(&mut progress, &board, &running, now);
    progress.items[0].detail = "new progress".into();
    cache.apply(
        &mut progress,
        &board,
        &running,
        now + Duration::from_secs(1),
    );
    assert_eq!(progress.items[0].detail, "working");
    progress.items[0].group = Group::Action;
    progress.items[0].detail = "needs review".into();
    let review = json!({"tickets": [{"id": "t", "state": "needs_review"}]});
    cache.apply(&mut progress, &board, &review, now + Duration::from_secs(2));
    assert_eq!(progress.items[0].detail, "needs review");
    progress.items[0].group = Group::Working;
    progress.items[0].detail = "restarted".into();
    cache.apply(
        &mut progress,
        &board,
        &running,
        now + Duration::from_secs(3),
    );
    assert_eq!(progress.items[0].detail, "restarted");
}

#[test]
fn counts_ignore_translated_labels_and_disclosure_controls() {
    let mut item = row(ListStatus::Working, 0);
    item.tag = "需要你".into();
    let mut items = vec![item];
    items.extend((1..6).map(|i| row(ListStatus::Done, i)));
    let expanded = visible_progress(items, true);
    assert_eq!(
        progress_counts(&expanded),
        Counts {
            needs: 0,
            working: 1,
            delivered: 5
        }
    );
}

#[test]
fn only_an_open_site_question_offers_a_reply() {
    use serde_json::json;
    let question = json!({
        "state": "needs_review", "outdated": false, "waitingFor": [],
        "receipt": {"progress":{"escalated":true}, "runId":null}
    });
    assert_eq!(project_status(Some(&question), true), ListStatus::Waiting);
    for (key, value) in [
        ("state", json!("queued")),
        ("state", json!("running")),
        ("outdated", json!(true)),
        ("waitingFor", json!(["other"])),
        (
            "receipt",
            json!({"progress":{"escalated":true},"runId":"finished"}),
        ),
        ("receipt", json!({"progress":{"escalated":false}})),
    ] {
        let mut changed = question.clone();
        changed[key] = value;
        assert!(!projects::has_question(&changed));
    }
}

#[test]
fn manual_acceptance_has_a_seven_day_display_window_and_no_project_verdict() {
    use kiana_session::personal_home::progress::Group;
    use serde_json::json;
    let board: Board = serde_json::from_value(json!({
        "version": 1, "profile": "test", "revision": 0,
        "teams": [], "runs": [], "turns": [], "clocks": {}
    }))
    .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let ticket = |id: &str, at: i64, delivery: &str| {
        json!({
            "state":"accepted_manual", "id":id, "objective":"交付", "project":"P",
            "updatedAtMs":at, "delivery":delivery, "receipt":{"lifecycle":"submitted"}
        })
    };
    let current = "由你确认收下，项目尚未验收，后续依赖仍需等待";
    let legacy = "旧的人工收下记录，无法核对项目验收";
    let portfolio = json!({"tickets":[
        ticket("new", now, current),
        ticket("legacy", now - 86_400_000, legacy),
        ticket("expired", now - 8 * 86_400_000, legacy)
    ]});
    let projection = ViewState::default().overview(&board, &portfolio);
    assert!(unknown_tickets(&portfolio).is_empty());
    assert_eq!(projection.items.len(), 2);
    for (row, (id, detail)) in projection
        .items
        .iter()
        .zip([("new", current), ("legacy", legacy)])
    {
        assert_eq!(row.id, id);
        assert!(row.group == Group::Delivered);
        assert_eq!(row.detail, detail);
    }
    assert_eq!(projection.action, 0);
    assert_eq!(projection.working, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn work_keys_preview_the_selected_row_and_never_send_a_reply_from_an_unbound_desk() {
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_session::workspace_home::{self, WorkspaceHome};
    use serde_json::json;
    let dir = kiana_test_support::temp::TempProject::new();
    let root = workspace_home::root(dir.root(), None);
    let desk = kiana_session::personal_home::prepare_desk(&root).unwrap();
    let home = WorkspaceHome::prepare(&root, &desk).unwrap();
    let cwd = desk.to_string_lossy().into_owned();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(dir.agent_dir().to_string_lossy().into_owned()),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                session_manager: Some(home.open(&cwd).unwrap()),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                skip_default_model_discovery: true,
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            session.work_engine().open_pm_home().unwrap();
            let mut ui = Ui::new(session.clone(), projects::Local::new(None)).unwrap();
            ui.theme = Theme::Plain;
            let at = chrono::Utc::now().timestamp_millis();
            let mut tickets = (0..7)
                .map(|i| {
                    json!({
                        "id": format!("t{i}"), "objective":format!("目标{i}"), "project":"P",
                        "state": if i < 2 {"running"} else {"accepted"},
                        "delivery": "任务进度", "updatedAtMs":at
                    })
                })
                .collect::<Vec<_>>();
            tickets.push(json!({
                "id":"q", "objective":"核对交付范围", "project":"P", "state":"needs_review",
                "outdated":false, "waitingFor":[], "delivery":"待确认", "updatedAtMs":at - 180_000,
                "receipt":{"progress":{"escalated":true}, "runId":null}
            }));
            ui.portfolio["tickets"] = json!(tickets);
            ui.progress = ui.progress_view.overview(&ui.board, &ui.portfolio);
            let screen = ui.render(120, 36, false);
            assert!(screen.contains("需要你处理"), "{screen}");
            assert!(!screen.contains("暂无需要处理的任务"));
            ui.key("\x1b2").await.unwrap();
            assert_eq!(ui.selected, "ticket/q");
            assert_eq!(ui.items().len(), 4);
            assert!(ui.items()[0].detail.contains("已等 3 分钟"));
            for (cols, rows) in [(80, 24), (120, 36), (200, 50)] {
                let screen = ui.render(cols, rows, false);
                for label in [
                    "需要你 1",
                    "在做 2",
                    "近 7 天已交付 5",
                    "核对交付范围",
                    "已完成 · 展开 5 件",
                ] {
                    assert!(screen.contains(label), "{screen}");
                }
            }
            for key in ["r", " "] {
                assert!(ui.key(key).await.unwrap_err().contains("未授权"));
                assert!(ui.page == Page::Progress);
                assert!(ui.form.is_none());
                assert!(!ui.local.busy());
            }
            ui.key("\x1b[B").await.unwrap();
            assert_eq!(ui.selected, "ticket/t0");
            ui.key(" ").await.unwrap();
            assert!(ui.render(80, 24, false).contains("任务预览"));
            ui.key("\x1b").await.unwrap();
            assert_eq!(ui.selected, "ticket/t0");
            ui.key(" ").await.unwrap();
            ui.key("\r").await.unwrap();
            assert!(matches!(&ui.page, Page::Ticket(id) if id == "t0"));
            ui.key("\x1b").await.unwrap();
            ui.key(" ").await.unwrap();
            ui.progress.items.retain(|r| r.id != "t0");
            assert!(ui.key("\r").await.is_err());
            assert!(ui.page == Page::Progress);
            session.dispose();
        })
        .await;
}
