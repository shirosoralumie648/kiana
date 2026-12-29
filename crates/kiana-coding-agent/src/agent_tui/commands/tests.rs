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
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
use tokio::task::LocalSet;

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

async fn test_session(root: &std::path::Path) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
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
    let mut model = faux.get_model(None).unwrap().clone();
    model.input = vec![ModelInputModality::Text];
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir.to_string_lossy().into_owned()),
        model: Some(model),
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: false,
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

fn test_runtime(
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

fn git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} 失败: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_commit(dir: &std::path::Path) {
    git(dir, &["init", "-q"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "-A"]);
    git(
        dir,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
}

#[tokio::test(flavor = "current_thread")]
async fn ultra_command_rejects_attachments_like_the_composer_path() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = test_session(dir.path()).await;
            let runtime = test_runtime(&session, dir.path());
            let mut rpc = Rpc::detached_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.images.push(json!({}));
            assert_eq!(
                ui.command(&mut rpc, "/ultra 修搜索").await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(!ui.ultra.visible());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ultra_command_rejects_attachments_even_when_a_view_already_exists() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = test_session(dir.path()).await;
            init_commit(std::path::Path::new(&session.session_cwd()));
            let runtime = test_runtime(&session, dir.path());
            let mut rpc = Rpc::detached_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.command(&mut rpc, "/ultra 修搜索").await.unwrap();
            assert!(ui.ultra.visible());
            ui.images.push(json!({}));
            assert_eq!(
                ui.command(&mut rpc, "/ultra 另一个目标").await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(ui.ultra.visible());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn submit_drops_an_older_correction_when_replacement_preparation_fails() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = test_session(dir.path()).await;
            let runtime = test_runtime(&session, dir.path());
            let (mut rpc, reader) = Rpc::duplex_for_test(runtime);
            let mut reader = tokio::io::BufReader::new(reader);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );

            async fn submit(ui: &mut Ui, rpc: &mut Rpc, input: &str) -> Result<(), String> {
                ui.draft = Editor::new(input);
                ui.submit(rpc).await
            }

            async fn assert_no_request(reader: &mut tokio::io::BufReader<tokio::io::DuplexStream>) {
                let mut bytes = [0u8; 64];
                assert!(futures::FutureExt::now_or_never(reader.read(&mut bytes)).is_none());
            }

            let old = r#"/correct {"goal":"整理整份周报","replaced":"只列提纲"}"#;
            let missing_reference =
                r#"/correct {"goal":"只列问题","replaced":"整篇改写","keep":["gone#1"]}"#;
            let missing_replaced = r#"/correct {"goal":"只列问题"}"#;
            let empty_goal = r#"/correct {"goal":"  ","replaced":"整篇改写"}"#;
            for invalid in [missing_reference, missing_replaced, empty_goal] {
                submit(&mut ui, &mut rpc, old).await.unwrap();
                assert!(submit(&mut ui, &mut rpc, invalid).await.is_err());
                assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
                assert_no_request(&mut reader).await;
            }

            let latest = r#"/correct {"goal":"只列问题","replaced":"整理整份周报"}"#;
            submit(&mut ui, &mut rpc, latest).await.unwrap();
            submit(&mut ui, &mut rpc, "/correct sources").await.unwrap();
            submit(&mut ui, &mut rpc, "/correct send").await.unwrap();
            let mut line = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                reader.read_until(b'\n', &mut line),
            )
            .await
            .expect("内存 RPC 请求应及时到达")
            .unwrap();
            let request: serde_json::Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(request["type"], "prompt");
            assert!(
                request["message"]
                    .as_str()
                    .unwrap()
                    .contains("当前目标：只列问题")
            );
            assert!(
                !request["message"]
                    .as_str()
                    .unwrap()
                    .contains("当前目标：整理整份周报")
            );
            ui.events.event(&json!({"type":"agent_settled"}));
            assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
            assert_no_request(&mut reader).await;

            submit(&mut ui, &mut rpc, old).await.unwrap();
            submit(&mut ui, &mut rpc, "/correct cancel").await.unwrap();
            assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
            assert_no_request(&mut reader).await;

            submit(&mut ui, &mut rpc, old).await.unwrap();
            ui.images.push(json!({}));
            assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
            ui.images.clear();
            assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
            assert_no_request(&mut reader).await;

            submit(&mut ui, &mut rpc, old).await.unwrap();
            session.with_session_manager_mut(|manager| {
                manager
                    .append_custom_entry("test.history_changed", None)
                    .unwrap();
            });
            assert!(submit(&mut ui, &mut rpc, "/correct send").await.is_err());
            assert_no_request(&mut reader).await;
            session.dispose();
        })
        .await;
}
