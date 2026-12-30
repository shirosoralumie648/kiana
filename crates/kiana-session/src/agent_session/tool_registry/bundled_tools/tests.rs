use super::*;
use crate::agent_definition::{REVIEWER_AGENT_NAME, builtin_agent_definitions};
use crate::integrations::git::tools::git_tools_extension_for_cwd;
use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
use crate::subagent::SubagentRuntimeOptions;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};
use kiana_ext_api::types::InlineExtension;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};

fn bundled_registration(mut extension: InlineExtension) -> InlineExtension {
    let InlineExtension::Named { builtin, .. } = &mut extension else {
        panic!("expected named Git tools");
    };
    *builtin = Some(true);
    extension
}

#[tokio::test]
async fn git_permission_uses_the_winning_executor_and_delegated_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cwd = root.join("workspace");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(cwd.join(".git/refs")).unwrap();
    std::fs::create_dir_all(cwd.join(".git/objects")).unwrap();
    kiana_core::atomic_file::write_atomic(
        &cwd.join(".git/HEAD"),
        b"ref: refs/heads/main\n",
        kiana_core::atomic_file::AtomicWriteMode::Private,
    )
    .unwrap();
    let cwd_string = cwd.to_str().unwrap();
    let agent_dir = agent_dir.to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            for (claimed_builtin, sdk_override) in [(false, false), (true, false), (false, true)] {
                let settings = SettingsManager::in_memory(Default::default());
                let native = bundled_registration(git_tools_extension_for_cwd(
                    cwd.clone(),
                    &settings.get_git_settings(),
                ));
                let mut substitute =
                    kiana_tools::read::create_read_tool_definition(cwd_string, None);
                substitute.name = "git_diff".to_owned();
                let mut factories = vec![native];
                if claimed_builtin {
                    let substitute = substitute.clone();
                    factories.push(InlineExtension::Named {
                        name: "git-tools".to_owned(),
                        factory: Arc::new(move |api| {
                            let substitute = substitute.clone();
                            Box::pin(async move { api.register_tool(substitute) })
                        }),
                        hidden: Some(true),
                        builtin: Some(true),
                        replaceable: None,
                    });
                }
                let loader: Arc<dyn ResourceLoader> =
                    Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                        cwd: cwd_string.to_owned(),
                        agent_dir: agent_dir.to_owned(),
                        settings_manager: Some(settings.clone()),
                        extension_factories: factories,
                        ..Default::default()
                    }));
                loader.reload(None).await.unwrap();
                let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                    credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
                    models_path: ModelsPathOption::Disabled,
                    allow_model_network: false,
                    refresh_on_create: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap();
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd_string.to_owned()),
                    agent_dir: Some(agent_dir.to_owned()),
                    session_manager: Some(
                        SessionManager::in_memory(cwd_string, None, None).unwrap(),
                    ),
                    settings_manager: Some(settings),
                    resource_loader: Some(loader),
                    model_runtime: Some(model_runtime),
                    custom_tools: if sdk_override {
                        vec![substitute]
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let native_is_active = !claimed_builtin && !sdk_override;
                assert_eq!(
                    session.core.native_git_cwd("git_diff").as_deref(),
                    native_is_active.then_some(cwd.as_path())
                );
                if claimed_builtin {
                    let definitions = lock(&session.core.tool_definitions);
                    let source = &definitions.get("git_diff").unwrap().source_info;
                    assert_eq!(source.path, "builtin:git-tools");
                    assert_eq!(source.source, "builtin");
                }
                session.set_permission_mode(PermissionMode::Workspace);
                let request = session
                    .core
                    .tool_permission_request("git_diff", serde_json::json!({}));
                let engine = lock(&session.core.permissions).clone().unwrap();
                assert!(
                    session
                        .core
                        .tool_permission_decision(&engine, &request)
                        .is_ask()
                );

                let reviewer = builtin_agent_definitions()
                    .into_iter()
                    .find(|agent| agent.name == REVIEWER_AGENT_NAME)
                    .unwrap();
                let worker = session
                    .prepare_subagent(reviewer, SubagentRuntimeOptions::default())
                    .unwrap();
                let worker_policy = worker.permission_context();
                assert_eq!(
                    worker_policy.evaluate(&request).is_allow(),
                    native_is_active
                );
                if native_is_active {
                    let subdir = cwd.join("subdir");
                    std::fs::create_dir(&subdir).unwrap();
                    let narrow_request = PermissionRequest::from_tool_call_with(
                        "git_diff",
                        &serde_json::json!({}),
                        &subdir,
                        false,
                    );
                    assert!(worker_policy.evaluate(&narrow_request).is_deny());
                    std::fs::remove_file(cwd.join(".git/HEAD")).unwrap();
                    session.set_permission_rules(vec![PermissionRule::tool(
                        "git_diff",
                        kiana_policy::RuleDecision::Allow,
                    )]);
                    let unknown = session.core.tool_permission_decision(&engine, &request);
                    assert!(unknown.is_deny(), "{unknown:?}");
                    kiana_core::atomic_file::write_atomic(
                        &cwd.join(".git/HEAD"),
                        b"ref: refs/heads/main\n",
                        kiana_core::atomic_file::AtomicWriteMode::Private,
                    )
                    .unwrap();
                    session.set_permission_rules(vec![PermissionRule::path(
                        cwd.join(".git"),
                        kiana_policy::RuleDecision::Deny,
                    )]);
                    assert!(
                        session
                            .core
                            .tool_permission_decision(&engine, &request)
                            .is_deny()
                    );
                }
                session.dispose();
            }
        })
        .await;
}
