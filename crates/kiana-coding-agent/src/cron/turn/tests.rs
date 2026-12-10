use super::*;
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxCore, RegisterFauxProviderOptions, create_faux_core, faux_assistant_message,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::{
    ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
};
use kiana_config::models::runtime::CreateModelRuntimeOptions;

async fn fixture_model() -> (ModelRuntime, FauxCore) {
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
            Default::default(),
        )))
    })
    .await
    .unwrap();
    let faux = create_faux_core(RegisterFauxProviderOptions {
        provider: Some("cron-fixture".into()),
        ..Default::default()
    });
    let model = faux.get_model(None).unwrap();
    let streams = faux.clone();
    runtime
        .register_provider(
            faux.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(faux.api().into()),
                api_key: Some("fixture-key".into()),
                stream_simple: Some(Arc::new(move |model, context, options| {
                    streams.stream_simple(model, context, options)
                })),
                models: Some(vec![ProviderModelConfig::Chat(ProviderChatModelConfig {
                    base: ProviderModelConfigBase {
                        id: model.id.clone(),
                        name: model.name.clone(),
                        input: model.input.clone(),
                        ..Default::default()
                    },
                    context_window: model.context_window.unwrap_or(128_000) as f64,
                    max_tokens: model.max_tokens.unwrap_or(16_000) as f64,
                    ..Default::default()
                })]),
                ..Default::default()
            },
        )
        .unwrap();
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    (runtime, faux)
}

#[tokio::test]
async fn cron_turn_has_separate_history_workdir_and_read_only_tool_permissions() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let root_path = root.path().canonicalize().unwrap();
            let main_workdir = root_path.join("main");
            let job_workdir = root_path.join("job");
            std::fs::create_dir(&main_workdir).unwrap();
            std::fs::create_dir(&job_workdir).unwrap();
            let (runtime, faux) = fixture_model().await;
            let host = CronSessionHost::new(
                root.path().to_owned(),
                runtime,
                &Settings::default(),
                serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
            );
            let mut request = CronTurnRequest {
                job_id: "daily".into(),
                prompt: "Review the job workspace".into(),
                skills: Vec::new(),
                model: Some(format!("{}/faux-1", faux.provider())),
                context_from: Vec::new(),
                workdir: main_workdir,
                script_output: None,
                execution_id: "fixture".into(),
                slot: 1,
            };
            let main = host.create_turn_session(&request).await.unwrap();
            main.0.set_session_name("main session");
            let before = main.0.session_manager().get_entries();

            request.workdir = job_workdir;
            let job = host.create_turn_session(&request).await.unwrap();
            assert_ne!(job.0.session_id(), main.0.session_id());
            assert_eq!(PathBuf::from(job.0.session_cwd()), request.workdir);
            assert_eq!(
                job.0.permission_mode(),
                Some(kiana_policy::PermissionMode::ReadOnly)
            );
            let active_tools = job.0.get_active_tool_names();
            assert!(active_tools.contains(&"read".to_owned()));
            assert!(
                active_tools
                    .iter()
                    .all(|tool| READ_TOOLS.contains(&tool.as_str()))
            );
            assert!(job.0.session_manager().get_session_file().is_none());

            let policy = job.0.permission_evaluator();
            for tool in READ_TOOLS {
                use kiana_policy::{PermissionDecision, PermissionRequest};

                let outside = PermissionRequest::from_tool_call(
                    tool,
                    &serde_json::json!({"path": root.path()}),
                    request.workdir.clone(),
                );
                let inside = PermissionRequest::from_tool_call(
                    tool,
                    &serde_json::json!({"path": "."}),
                    request.workdir.clone(),
                );
                assert!(matches!(
                    policy(&outside),
                    Some(PermissionDecision::Deny { .. })
                ));
                assert!(matches!(
                    policy(&inside),
                    Some(PermissionDecision::Allow { .. })
                ));
            }

            request.context_from = vec!["/etc/passwd".into()];
            assert!(
                execute_cron_turn(&host, &request)
                    .await
                    .unwrap_err()
                    .contains("context_from")
            );
            request.context_from.clear();
            faux.set_responses(vec![
                faux_assistant_message("Done", Default::default()).into(),
            ]);
            execute_cron_turn(&host, &request).await.unwrap();
            assert_eq!(faux.state().call_count(), 1);
            assert_eq!(main.0.session_manager().get_entries(), before);
            assert!(main.0.messages().is_empty());
        })
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn cron_turn_applies_managed_settings_and_runs_trusted_audit_hooks() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let root_path = root.path().canonicalize().unwrap();
            let agent_dir = root_path.join("agent");
            let workdir = root_path.join("job");
            let system_dir = root_path.join("system");
            std::fs::create_dir(&agent_dir).unwrap();
            std::fs::create_dir(&system_dir).unwrap();
            std::fs::create_dir_all(workdir.join(".kiana")).unwrap();

            let paths = ConfigPaths {
                managed_settings: system_dir.join("managed-settings.json"),
                enterprise_settings: system_dir.join("enterprise-settings.json"),
                system_dir,
                user_settings: agent_dir.join("settings.json"),
            };
            let managed = serde_json::json!({"permissions": {"mode": "default"}});
            let audit_hook = |event: &str, command: &str| {
                serde_json::json!({
                    "hooks": {(event): [{"hooks": [{"type": "command", "command": command}]}]}
                })
            };
            // System hooks are administrative without the managed-only restriction
            // applied when Managed or Enterprise defines any hooks.
            for (path, settings) in [
                (paths.managed_settings.clone(), managed),
                (
                    paths.system_dir.join("settings.json"),
                    audit_hook("SessionStart", "touch managed-audit"),
                ),
                (
                    paths.user_settings.clone(),
                    audit_hook("SessionEnd", "touch user-audit"),
                ),
                (
                    workdir.join(".kiana/settings.json"),
                    audit_hook("SessionStart", "touch project-audit"),
                ),
            ] {
                std::fs::write(path, kiana_json::stringify(&settings)).unwrap();
            }

            let (runtime, faux) = fixture_model().await;
            let session_settings = SettingsManager::create_with_config_paths(
                root_path.to_str().unwrap(),
                agent_dir.to_str().unwrap(),
                SettingsManagerCreateOptions::default(),
                &paths,
            );
            // An unreadable trust decision must not enable the project's hook.
            std::fs::write(agent_dir.join("trust.json"), "invalid trust file").unwrap();
            let host = CronSessionHost::new(
                agent_dir,
                runtime,
                &Settings::default(),
                serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
            )
            .with_settings_source(&session_settings);
            let request = CronTurnRequest {
                job_id: "audit".into(),
                prompt: "Review the job workspace".into(),
                skills: Vec::new(),
                model: Some(format!("{}/faux-1", faux.provider())),
                context_from: Vec::new(),
                workdir: workdir.clone(),
                script_output: None,
                execution_id: "fixture".into(),
                slot: 1,
            };
            let session = host.create_turn_session(&request).await.unwrap();
            let settings = session.0.settings_manager();
            assert_eq!(
                settings.resolved().origin("permissions.mode"),
                Some(kiana_config::settings::layers::ConfigLayerSource::Managed)
            );
            assert_eq!(
                session.0.permission_mode(),
                Some(kiana_policy::PermissionMode::Default)
            );
            assert!(!settings.is_project_trusted());
            let outside = root_path.join("outside.txt");
            std::fs::write(&outside, "outside the Cron workdir").unwrap();
            let error = session
                .0
                .execute_tool_for_host("read", serde_json::json!({"path": outside}), None)
                .await
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("path leaves the authorized Space")
            );
            drop(session);

            faux.set_responses(vec![
                faux_assistant_message("Done", Default::default()).into(),
            ]);
            execute_cron_turn(&host, &request).await.unwrap();
            assert!(workdir.join("managed-audit").is_file());
            assert!(workdir.join("user-audit").is_file());
            assert!(!workdir.join("project-audit").exists());
        })
        .await;
}
