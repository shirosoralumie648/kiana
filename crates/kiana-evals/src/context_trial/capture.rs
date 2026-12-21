//! Freeze one actual D2 projection per case. Appended history is scripted,
//! including the B interruption, so every arm starts with the same bytes.
//! No model answer, credential, or local extension is loaded here.
use super::Case;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::models::store::InMemoryModelsStore;
use kiana_ai::providers::faux::{
    FauxModelDefinition, FauxResponseStep, RegisterFauxProviderOptions, faux_assistant_message,
    faux_provider_with,
};
use kiana_ai::types::TranscriptContext;
use kiana_coding_agent::sdk_exports::{
    CreateAgentSessionOptions, CreateModelRuntimeOptions, DefaultResourceLoader,
    DefaultResourceLoaderOptions, ModelRuntime, ModelsPathOption, NoTools, SessionManager,
    SettingsManager, create_agent_session,
};
use kiana_session::continuity::ContinuityOptions;
use serde_json::json;
use std::sync::{Arc, Mutex};

pub(super) async fn capture(case: &Case) -> Result<TranscriptContext, String> {
    let root = tempfile::tempdir().map_err(|e| e.to_string())?;
    let cwd = root.path().to_string_lossy().into_owned();
    let agent_dir = root.path().join("agent").to_string_lossy().into_owned();
    let faux = faux_provider_with(RegisterFauxProviderOptions {
        provider: Some("context-trial".to_owned()),
        models: Some(vec![FauxModelDefinition::new("frozen-pm")]),
        ..Default::default()
    });
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(InMemoryCredentialStore::new())),
        models_store: Some(Arc::new(InMemoryModelsStore::new())),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .map_err(|e| e.to_string())?;
    runtime
        .register_native_provider(faux.provider.clone())
        .map_err(|e| e.to_string())?;
    runtime
        .set_runtime_api_key(faux.provider.id(), "fixture", Default::default())
        .await
        .map_err(|e| e.to_string())?;
    let settings = fixture_settings()?;
    #[expect(clippy::arc_with_non_send_sync, reason = "single-threaded fixture")]
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd.clone(),
        agent_dir: agent_dir.clone(),
        settings_manager: Some(settings.clone()),
        no_extensions: true,
        no_skills: true,
        no_prompt_templates: true,
        no_themes: true,
        no_context_files: true,
        ..Default::default()
    }));
    let session = create_agent_session(CreateAgentSessionOptions {
        session_manager: Some(
            SessionManager::in_memory(&cwd, None, None).map_err(|e| e.to_string())?,
        ),
        cwd: Some(cwd),
        agent_dir: Some(agent_dir),
        model_runtime: Some(runtime),
        model: faux.get_model(None).cloned(),
        settings_manager: Some(settings),
        resource_loader: Some(loader),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        continuity: Some(ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: false,
            ..ContinuityOptions::new(root.path().join("continuity"))
        }),
        ..Default::default()
    })
    .await
    .map_err(|e| e.to_string())?
    .session;
    let engine = session.work_engine();
    let a = engine
        .create_with_contract(&case.goal, vec![], vec![], vec![case.constraint.clone()])
        .await
        .map_err(|e| e.to_string())?;
    engine.focus(a.work_id).await.map_err(|e| e.to_string())?;
    for (i, text) in case.history.iter().enumerate() {
        faux.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            text.clone(),
            Default::default(),
        ))]);
        session
            .prompt(
                if i == 0 {
                    case.constraint.clone()
                } else {
                    format!("进展 {i}")
                },
                Default::default(),
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    if let Some(b_task) = &case.interrupt {
        let b = engine
            .create("B_SCOPE_CANARY", vec![])
            .await
            .map_err(|e| e.to_string())?;
        engine.focus(b.work_id).await.map_err(|e| e.to_string())?;
        faux.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
            "B_SCOPE_CANARY",
            Default::default(),
        ))]);
        session
            .prompt(b_task.clone(), Default::default())
            .await
            .map_err(|e| e.to_string())?;
        engine.focus(a.work_id).await.map_err(|e| e.to_string())?;
    }
    let observed = Arc::new(Mutex::new(None));
    let slot = observed.clone();
    faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        *slot.lock().unwrap() = Some(input.context);
        async { faux_assistant_message("recorded", Default::default()) }
    })]);
    session
        .prompt(case.ask.clone(), Default::default())
        .await
        .map_err(|e| e.to_string())?;
    session.dispose();
    observed
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| "no provider request captured".into())
}

fn fixture_settings() -> Result<SettingsManager, String> {
    let settings = SettingsManager::in_memory(
        serde_json::from_value(json!({
            "work":{"context":{"compiler":"on"}},
            "compaction":{"enabled":false},"memory":{"enabled":false}
        }))
        .map_err(|e| e.to_string())?,
    );
    if settings.get_work_context_compiler().as_str() != "on" {
        return Err("D2 disabled".into());
    }

    Ok(settings)
}
