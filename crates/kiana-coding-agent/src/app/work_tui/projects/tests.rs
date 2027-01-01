use super::*;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_session::personal_home::{
    self,
    portfolio::{self, ProjectQuestion},
};
use kiana_test_support::temp::TempProject;
use serde_json::json;
use std::cell::RefCell;

/// Records only the desktop boundary. No model, project runner or network.
#[derive(Default)]
struct Answers(RefCell<Vec<(String, String, String, String)>>);

#[async_trait::async_trait(?Send)]
impl DeskExecutor for Answers {
    fn projects(&self) -> Vec<String> {
        vec!["gallery".into()]
    }
    fn dispatch_policy(
        &self,
        alias: &str,
        sources: &[String],
    ) -> Option<kiana_server::daemon::DispatchPolicy> {
        assert_eq!(alias, "gallery");
        assert!(sources.is_empty());
        Some(kiana_server::daemon::DispatchPolicy {
            mode: "ask".into(),
            engagement: "direct".into(),
            budget: "10000".into(),
            project_pm_budget: 10000,
        })
    }
    async fn report_site(&self, _: &str) -> bool {
        panic!("reply must not request a site report")
    }
    fn review(&self, _: &[String]) -> Option<Vec<BatchStep>> {
        panic!("reply must not open a batch review")
    }
    async fn execute(&self, _: &[String], _: &[BatchStep]) -> bool {
        panic!("reply must not launch a batch")
    }
    async fn question(&self, id: &str, alias: &str) -> Option<ProjectQuestion> {
        Some(ProjectQuestion {
            id: id.into(),
            project: alias.into(),
            key: id.replace('-', "")[..24].to_owned(),
            question: "核对哪一份报告？".into(),
        })
    }
    async fn answer(&self, id: &str, alias: &str, key: &str, answer: &str) -> bool {
        self.0
            .borrow_mut()
            .push((id.into(), alias.into(), key.into(), answer.into()));
        false
    }
}

async fn desk(dir: &TempProject, answers: Rc<Answers>) -> (Ui, String) {
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_session::workspace_home::{self, WorkspaceHome};
    let root = workspace_home::root(dir.agent_dir(), None);
    let desk = personal_home::prepare_desk(&root).unwrap();
    let home = WorkspaceHome::prepare(&root, &desk).unwrap();
    let cwd = desk.to_string_lossy().into_owned();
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
    portfolio::link(&root, dir.project_dir(), "gallery").unwrap();
    let enqueue = |goal| {
        portfolio::enqueue(
            &root,
            "gallery",
            goal,
            vec!["file:report.txt exists".into()],
        )
        .unwrap()
    };
    let id = enqueue("核对报告");
    enqueue("另一个任务");
    let path = personal_home::directory(&root).join("portfolio.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let running = saved["tickets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["id"] != id)
        .unwrap();
    running["state"] = json!("running");
    let question = saved["tickets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["id"] == id)
        .unwrap();
    question["state"] = json!("needs_review");
    question["receipt"] = json!({
        "workId":1, "workUid":"review-work", "runId":null,
        "lifecycle":"open", "evidence":0, "progress":{"revision":1, "escalated":true}
    });
    write_atomic(
        &path,
        kiana_json::stringify(&saved).as_bytes(),
        AtomicWriteMode::Private,
    )
    .unwrap();
    let mut ui = Ui::new(session, Local::new(Some(answers))).unwrap();
    ui.key("\x1b2").await.unwrap();
    assert_eq!(ui.selected, format!("ticket/{id}"));
    (ui, id)
}

async fn complete(ui: &mut Ui) -> Result<bool> {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !ui
            .local
            .task
            .as_ref()
            .expect("project request")
            .is_finished()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("no completion from local project");
    ui.poll_project().await
}

#[tokio::test(flavor = "current_thread")]
async fn reply_requires_a_current_question_and_an_explicit_confirmation() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = TempProject::new();
            let answers = Rc::new(Answers::default());
            let (mut ui, id) = desk(&dir, answers.clone()).await;

            ui.key("r").await.unwrap();
            ui.key("\x1b[B").await.unwrap();
            assert_ne!(ui.selected, format!("ticket/{id}"));
            assert_eq!(complete(&mut ui).await.unwrap_err(), STALE);
            assert!(ui.page == Page::Progress && ui.form.is_none());

            ui.key("\x1b[A").await.unwrap();
            ui.key(" ").await.unwrap();
            complete(&mut ui).await.unwrap();
            assert!(ui.render(80, 24, false).contains("核对哪一份报告"));
            assert!(ui.form.is_none());
            ui.key("r").await.unwrap();
            ui.key("A").await.unwrap();
            ui.key("\r").await.unwrap();
            let Page::Site(preview) = &mut ui.page else {
                panic!("missing review")
            };
            preview.at -= Duration::from_secs(121);
            assert!(ui.key("y").await.unwrap_err().contains("过期"));
            assert!(!ui.local.busy());
            ui.key("\x1b").await.unwrap();

            ui.key("r").await.unwrap();
            complete(&mut ui).await.unwrap();
            assert!(ui.form.is_some());
            ui.key("B").await.unwrap();
            ui.key("\r").await.unwrap();
            assert!(ui.form.is_none());
            assert!(answers.0.borrow().is_empty());
            assert!(!ui.local.busy());
            ui.key("y").await.unwrap();
            complete(&mut ui).await.unwrap();
            assert!(ui.page == Page::Progress);
            assert!(ui.message.contains("核对现场回执"));
            assert!(!ui.message.contains("项目验收通过"));
            assert_eq!(
                answers.0.borrow().as_slice(),
                &[(
                    id.clone(),
                    "gallery".into(),
                    id.replace('-', "")[..24].to_owned(),
                    "B".into()
                )]
            );
            ui.session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn running_reply_only_appends_after_a_full_review_and_never_launches() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = TempProject::new();
            let (mut ui, original) = desk(&dir, Rc::new(Answers::default())).await;
            ui.key("\x1b[B").await.unwrap();
            let row = ui.progress_running().unwrap().clone();
            let id = row["id"].as_str().unwrap();
            let ticket = Ticket::capture(&ui, &row).unwrap();
            let mut progress = row.clone();
            progress["toolProgress"] = json!({"status":"running","current":4,"total":8});
            assert!(ticket.same_task(&progress));
            let mut missing = row.clone();
            missing
                .as_object_mut()
                .unwrap()
                .retain(|key, _| key != "toolProgress");
            assert!(Ticket::capture(&ui, &missing).unwrap().same_task(&progress));
            assert!(Ticket::capture(&ui, &progress).unwrap().same_task(&missing));
            progress["state"] = json!("queued");
            assert!(!ticket.same_task(&progress));

            ui.key("r").await.unwrap();
            ui.key("A").await.unwrap();
            ui.key("\r").await.unwrap();
            assert!(ui.page == Page::Dispatch);
            assert!(ui.key("\r").await.is_err());
            ui.render(24, 8, false);
            assert!(!ui.card_painted);
            assert!(ui.key("\r").await.is_err());
            ui.key("\x1b").await.unwrap();
            assert_eq!(ui.progress_running(), Some(&row));

            ui.key("r").await.unwrap();
            ui.key("B").await.unwrap();
            let auth = ui.local.executor.take();
            assert!(ui.key("\r").await.is_err());
            assert!(ui.form.is_some());
            ui.local.executor = auth;
            ui.key("\r").await.unwrap();
            let screen = ui.render(80, 24, false);
            assert!(screen.contains("另一个任务") && screen.contains("留言"));
            assert!(screen.contains("任务执行中") && screen.contains("发给当前助手"));
            assert!(!screen.contains("尚未启动") && !screen.contains("账号频道"));
            assert!(ui.card_painted);
            let auth = ui.local.executor.take();
            assert!(ui.key("\r").await.is_err());
            ui.local.executor = auth;
            assert!(!ui.local.busy());
            assert_eq!(ui.progress_running(), Some(&row));

            ui.key("r").await.unwrap();
            ui.key("C").await.unwrap();
            ui.key("\r").await.unwrap();
            assert!(ui.render(80, 24, false).contains("仅给当前助手追加要求"));
            ui.key("\r").await.unwrap();
            assert!(ui.page == Page::Progress);
            assert!(ui.local.busy());
            assert!(ui.message.contains("正在等助手确认"));
            ui.local.stop().await;
            ui.key("\x1b[A").await.unwrap();
            assert_eq!(ui.selected, format!("ticket/{original}"));
            ui.finish_running_reply(id, true);
            assert!(ui.message.is_empty());
            ui.message = "切换后的新提示".into();
            ui.finish_running_reply(id, false);
            assert_eq!(ui.message, "切换后的新提示");
            ui.key("\x1b[B").await.unwrap();
            ui.finish_running_reply(id, true);
            assert_eq!(ui.message, "切换后的新提示");
            ui.message.clear();
            ui.finish_running_reply(id, false);
            assert!(ui.message.contains("未收到助手确认"));
            ui.message.clear();
            ui.finish_running_reply(id, true);
            assert!(ui.message.contains("助手已收到"));
            let snapshot = ui.session.desk_overview().unwrap();
            let rows = snapshot["tickets"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            let updated = rows.iter().find(|r| r["id"] == id).unwrap();
            assert_eq!(updated["state"], "running");
            assert_eq!(updated["origin"].as_array().unwrap().len(), 1);
            assert_eq!(updated["origin"][0]["source"], "follow-up");
            assert_eq!(updated["origin"][0]["text"], "C");
            assert!(updated["activity"]["confirmRequested"].is_null());
            assert!(rows.iter().find(|r| r["id"] == original).unwrap()["origin"].is_null());

            ui.key("r").await.unwrap();
            ui.key("C").await.unwrap();
            ui.key("\r").await.unwrap();
            ui.render(80, 24, false);
            ui.key("\r").await.unwrap();
            assert!(ui.message.contains("没有重复添加"));
            assert!(!ui.local.busy());
            ui.session.dispose();
        })
        .await;
}
