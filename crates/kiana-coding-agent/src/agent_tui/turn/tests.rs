use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_ai::types::ModelInputModality;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::rc::Rc;
use tokio::io::AsyncReadExt;
use tokio::task::LocalSet;

const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1,
    39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn launch_for(cwd: &str) -> Launch {
    Launch {
        cwd: cwd.to_owned(),
        work: false,
        local_project: true,
        messages: Vec::new(),
        images: Vec::new(),
        benchmark: false,
        inline: false,
    }
}

async fn turn_session(
    root: &std::path::Path,
    input: Option<Vec<ModelInputModality>>,
) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let agent_dir_str = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    settings.set_project_trusted(true);
    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(std::sync::Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();
    let skip = input.is_none();
    let model = input.map(|input| {
        let mut model = faux.get_model(None).unwrap().clone();
        model.input = input;
        model
    });
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir_str),
        model,
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: skip,
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

fn turn_runtime(
    session: &AgentSession,
    root: &std::path::Path,
) -> Rc<kiana_session::agent_session_runtime::AgentSessionRuntime> {
    let services = AgentSessionServices {
        cwd: session.session_cwd(),
        agent_dir: root.join("agent").to_string_lossy().into_owned(),
        model_runtime: session.model_runtime().clone(),
        settings_manager: session.settings_manager(),
        effective_env: None,
        resource_loader: session.resource_loader(),
        diagnostics: Vec::new(),
    };
    Rc::new(
        kiana_session::agent_session_runtime::AgentSessionRuntime::new(
            session.clone(),
            services,
            std::sync::Arc::new(|_| unreachable!()),
            Vec::new(),
            None,
        ),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn text_model_rejects_images_before_any_prompt_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(dir.path(), Some(vec![ModelInputModality::Text])).await;
            std::fs::write(dir.path().join("ws").join("pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            let error = ui.send(&mut rpc, "看 @pic.png").await.unwrap_err();
            assert_eq!(
                error,
                "当前模型不支持图片。请换用支持图片的模型，或去掉图片附件。"
            );
            assert!(!ui.events.active());
            assert!(ui.retry.request.is_none());
            let mut buf = [0u8; 64];
            assert!(futures::FutureExt::now_or_never(reader.read(&mut buf)).is_none());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn image_model_sends_the_expanded_image_without_inlining_base64() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(
                dir.path(),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            std::fs::write(dir.path().join("ws").join("pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.send(&mut rpc, "看 @pic.png").await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let n = reader.read(&mut buf).await.unwrap();
            let request: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(request["type"], "prompt");
            assert_eq!(request["images"].as_array().unwrap().len(), 1);
            let message = request["message"].as_str().unwrap();
            assert!(message.contains("看 @pic.png"));
            assert!(!message.contains("iVBOR"));
            assert!(ui.events.active());
            assert!(ui.retry.request.is_some());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn accepts_images_requires_a_selected_model_with_image_input() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let text_only = turn_session(
                &dir.path().join("text"),
                Some(vec![ModelInputModality::Text]),
            )
            .await;
            assert!(!files::accepts_images(&text_only));
            let with_image = turn_session(
                &dir.path().join("image"),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            assert!(files::accepts_images(&with_image));
            let no_model = turn_session(&dir.path().join("none"), None).await;
            assert!(readonly_commands::selected_model(&no_model).is_none());
            assert!(!files::accepts_images(&no_model));
            text_only.dispose();
            with_image.dispose();
            no_model.dispose();
        })
        .await;
}

#[test]
fn image_check_covers_existing_and_expanded_images() {
    assert!(files::check_images(false, 0, 1, false).is_err());
    assert!(files::check_images(false, 1, 0, false).is_err());
    assert!(files::check_images(false, 1, 1, true).is_ok());
    assert!(files::check_images(false, 0, 0, false).is_ok());
    assert!(files::check_images(true, 1, 0, false).is_ok());
}

#[test]
fn attachment_notice_keeps_missing_and_skipped_together() {
    let missing = vec!["@nope".to_owned()];
    let skipped = vec!["@bin.dat（不是文本文件）".to_owned()];
    let notice = attachment_notice(&missing, &skipped).expect("notice");
    assert!(notice.contains("没找到 @nope，已按原文发送。"));
    assert!(notice.contains("没附上 @bin.dat（不是文本文件）。"));
    assert_eq!(attachment_notice(&[], &[]), None);
}

#[tokio::test(flavor = "current_thread")]
async fn action_picker_preserves_resource_command_arguments() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(dir.path(), Some(vec![ModelInputModality::Text])).await;
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.resources
                .push(Choice::new("skill:check", "/skill:check", ""));
            ui.picker = Some(Picker::Actions);
            ui.query = Editor::new("skill:check 参数");
            ui.picker_key(&mut rpc, "\r").await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let n = reader.read(&mut buf).await.unwrap();
            let request: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(request["type"], "prompt");
            assert_eq!(request["message"], "/skill:check 参数");
            assert!(ui.picker.is_none());
            session.dispose();
        })
        .await;
}
