//! The transform and the final projection must share one session-thread dispatch.

use super::*;

#[tokio::test]
async fn context_transform_and_final_conversion_share_one_session_task() {
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_ai::auth::credential_store::InMemoryCredentialStore;
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().to_str().unwrap();
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                models_path: ModelsPathOption::Disabled,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                model_runtime: Some(runtime),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let core = &session.core;
            let tasks = Arc::new(Mutex::new(Vec::new()));
            let transforms = Arc::clone(&tasks);
            core.agent
                .set_transform_context(Some(Arc::new(move |mut messages, signal| {
                    assert!(!signal.unwrap().is_cancelled());
                    lock(&transforms).push(("transform", tokio::task::id()));
                    messages.extend(input());
                    Box::pin(async move { messages })
                })));
            let conversions = Arc::clone(&tasks);
            core.agent.set_convert_to_llm(Arc::new(move |messages| {
                assert_eq!(messages, [input(), input()].concat());
                lock(&conversions).push(("convert", tokio::task::id()));
                convert_to_llm(&messages)
            }));
            core.install_context_hooks(register_core(core), SessionThreadBridge::bind());
            let transform = core.agent.transform_context().unwrap();
            let result = transform(input(), Some(CancellationToken::new())).await;
            assert_eq!(result, [input(), input()].concat());
            let cancelled = CancellationToken::new();
            cancelled.cancel();
            assert_eq!(transform(input(), Some(cancelled)).await, input());
            let seen = lock(&tasks);
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0].0, "transform");
            assert_eq!(seen[1].0, "convert");
            assert_eq!(
                seen[0].1, seen[1].1,
                "avoid dispatching the transcript twice"
            );
        })
        .await;
}
