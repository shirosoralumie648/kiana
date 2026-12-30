use super::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use kiana_tui::text::strip_terminal_sequences;
use std::sync::Arc;

fn message(text: &str, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_owned()),
        timestamp,
    }))
}

async fn follower_ui(cwd: &str, path: &str) -> Ui {
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
            Default::default(),
        )))
    })
    .await
    .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.into()),
        agent_dir: Some(cwd.into()),
        session_manager: Some(SessionManager::open_read_only(path, None, None).unwrap()),
        model_runtime: Some(runtime),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        skip_default_model_discovery: true,
        memory_enabled_override: Some(false),
        no_tools: Some(NoTools::All),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    Ui::new(
        session,
        Launch {
            cwd: cwd.into(),
            work: false,
            local_project: true,
            messages: vec![],
            images: vec![],
            benchmark: false,
            inline: false,
        },
        false,
    )
}

fn frame(ui: &mut Ui) -> String {
    ui.hits = Hits::new(119, 30);
    strip_terminal_sequences(&ui.render(120, 30, false))
}

#[tokio::test(flavor = "current_thread")]
async fn idle_follower_renders_external_message_within_one_second() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let cwd = root.path().to_str().unwrap();
            let mut writer = SessionManager::create(cwd, Some(cwd), None).unwrap();
            writer.append_message(message("原有记录", 1)).unwrap();
            let path = writer.get_session_file().unwrap().to_owned();
            let mut ui = follower_ui(cwd, &path).await;
            ui.theme = Theme::Plain;
            let before = frame(&mut ui);
            assert!(before.contains("原有记录"));
            assert!(before.contains("正在另一个窗口使用 · 只读跟随 · 输入 /takeover 接手"));
            assert!(!before.contains("Session file is busy") && !before.contains(".jsonl"));
            assert!(ui.ensure_writable().unwrap_err().contains("不能发送或审批"));

            // 刚轮询完就写入，让空闲窗口按真实唤醒期限等到下一次刷新。
            assert!(!ui.poll_follower().await);
            let started = Instant::now();
            writer.append_message(message("另一窗口刚写入", 2)).unwrap();
            let wake = ui.follower.next_deadline().unwrap();
            assert!(ui.next_deadline(Instant::now()).unwrap() <= wake);
            let deadline = started + Duration::from_secs(1);
            let after = tokio::time::timeout_at(deadline.into(), async {
                tokio::time::sleep_until(wake.into()).await;
                assert!(ui.poll_follower().await);
                frame(&mut ui)
            })
            .await
            .expect("跟随窗口一秒内未完成刷新");
            assert!(Instant::now() < deadline);
            assert_eq!(after.matches("原有记录").count(), 1);
            assert_eq!(after.matches("另一窗口刚写入").count(), 1);
            assert!(ui.session.is_read_only());
            ui.session.dispose();
        })
        .await;
}
