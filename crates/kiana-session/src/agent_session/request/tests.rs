use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_agent_core::types::{AgentRequestUpdate, PrepareRequestContext, PrepareRequestFn};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

async fn test_session() -> (tempfile::TempDir, AgentSession) {
    let dir = tempfile::tempdir().expect("session directory");
    let cwd = dir.path().to_str().expect("UTF-8 directory").to_owned();
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(InMemoryCredentialStore::new())),
        models_path: ModelsPathOption::Disabled,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .expect("model runtime");
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd.clone()),
        model: Some(Model::default()),
        model_runtime: Some(runtime),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        session_manager: Some(
            SessionManager::in_memory(&cwd, None, None).expect("session manager"),
        ),
        no_tools: Some(NoTools::All),
        ..Default::default()
    })
    .await
    .expect("session")
    .session;
    (dir, session)
}

#[tokio::test]
async fn unchanged_agent_reuses_precheck_but_late_context_can_still_reject() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (_dir, session) = test_session().await;
            let core = &session.core;
            let (_, scope) = core.scoped_request_projection();
            let model = Model {
                provider: "local-test".into(),
                context_window: Some(32_000),
                max_tokens: Some(1024),
                ..Model::default()
            };
            let mut context = AgentContext::default();
            assert!(
                core.ensure_request_fits_context(&model, &mut context)
                    .await
                    .0
                    .is_none()
            );
            // Replay existing prompt notes before checking the stable path.
            core.attach_checked_contexts(&mut context, &model, &scope)
                .await;
            assert!(lock(&core.pending_stream_error).is_none());
            let mut stable = AgentContext::default();
            let recheck = core
                .attach_request_contexts(&mut stable, &model, &scope)
                .await;
            assert!(stable.messages.is_empty());
            assert!(!recheck);
            let mut changed = AgentContext::default();
            assert!(
                core.ensure_request_fits_context(&model, &mut changed)
                    .await
                    .0
                    .is_none()
            );
            lock(&core.pending_hook_contexts).push("x".repeat(200_000));
            core.attach_checked_contexts(&mut changed, &model, &scope)
                .await;
            assert!(changed.messages.len() > stable.messages.len());
            let error = lock(&core.pending_stream_error)
                .take()
                .expect("reject late overflow");
            assert_eq!(error.name, "ContextWindowExceeded");
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn request_without_a_model_keeps_queued_hook_context() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (_dir, session) = test_session().await;
            let core = &session.core;
            let hook = "<hook-context>queued hook context</hook-context>";
            lock(&core.pending_hook_contexts).push(hook.to_owned());
            let previous: PrepareRequestFn =
                Arc::new(|_, _| Box::pin(async { Some(AgentRequestUpdate::default()) }));
            let update = core
                .prepare_request_with_model(
                    PrepareRequestContext {
                        context: AgentContext::default(),
                        model: core.agent.model(),
                        thinking_level: core.agent.thinking_level(),
                    },
                    None,
                    Some(previous),
                    |_| None,
                )
                .await
                .expect("previous prepare update");
            assert!(update.model.is_none() && update.context.is_none());
            assert_eq!(*lock(&core.pending_hook_contexts), [hook]);
            session.dispose();
        })
        .await;
}
