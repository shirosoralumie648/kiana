use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::sync::Arc;
use tokio::task::LocalSet;

async fn session_with_skill(root: &std::path::Path, name: &str, frontmatter: &str) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    let skill_dir = agent_dir.join("skills").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n\nBody\n"),
    )
    .unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let agent_dir_str = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "thread-local resource loader"
    )]
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd_str.clone(),
        agent_dir: agent_dir_str.clone(),
        settings_manager: Some(settings.clone()),
        ..Default::default()
    }));
    loader.reload(None).await.unwrap();

    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();

    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir_str),
        model: faux.get_model(None).cloned(),
        model_runtime: Some(model_runtime),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::Builtin),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.bind_extensions(Default::default()).await;
    session
}

#[tokio::test(flavor = "current_thread")]
async fn skill_hook_row_shows_script_and_enter_approves() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = session_with_skill(
                dir.path(),
                "hooked",
                "name: hooked\ndescription: x\nhooks:\n  PostToolUse:\n    - matcher: bash\n      hooks:\n        - type: command\n          command: cat > skill-post.json",
            )
            .await;
            session.activate_skill("hooked").expect("activate skill");
            let cwd = session.session_cwd();
            let mut ui = Ui::new(
                session.clone(),
                Launch {
                    cwd,
                    work: false,
                    local_project: true,
                    messages: Vec::new(),
                    images: Vec::new(),
                    benchmark: false,
                    inline: false,
                },
                false,
            );
            let rows = ui.hook_rows();
            let row = rows
                .iter()
                .find(|choice| choice.hint.contains("技能 hooked"))
                .expect("skill hook row");
            assert!(row.hint.contains("pendingApproval"), "{}", row.hint);
            assert!(
                row.hint.contains("脚本：cat > skill-post.json"),
                "{}",
                row.hint
            );
            assert!(row.id.starts_with("hooks:approve:"), "{}", row.id);

            let reply = ui.toggle_hook(&row.id).await.expect("approve skill hook");
            assert!(reply.contains("已同意该钩子"), "{reply}");
            let rows = ui.hook_rows();
            let row = rows
                .iter()
                .find(|choice| choice.hint.contains("技能 hooked"))
                .expect("approved skill hook row");
            assert!(!row.id.starts_with("hooks:approve:"), "{}", row.id);
            assert!(!row.hint.contains("pendingApproval"), "{}", row.hint);
            let trust = session.settings_manager().resolved().value()["hookTrust"].clone();
            assert!(
                trust.as_array().is_some_and(|hashes| !hashes.is_empty()),
                "{trust}"
            );
            session.dispose();
        })
        .await;
}
