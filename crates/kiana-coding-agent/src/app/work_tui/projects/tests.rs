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
