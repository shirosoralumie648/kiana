//! Freeze one actual D2 projection per case. Appended history is scripted,
//! including the B interruption, so every arm starts with the same bytes.
//! No model answer, credential, or local extension is loaded here.
use super::{Case, CorrectionCase};
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::models::store::InMemoryModelsStore;
use kiana_ai::providers::faux::{
    FauxModelDefinition, FauxProviderHandle, FauxResponseStep, RegisterFauxProviderOptions,
    faux_assistant_message, faux_provider_with,
};
use kiana_ai::types::TranscriptContext;
use kiana_coding_agent::sdk_exports::{
    AgentSession, CreateAgentSessionOptions, CreateModelRuntimeOptions, DefaultResourceLoader,
    DefaultResourceLoaderOptions, ModelRuntime, ModelsPathOption, NoTools, SessionManager,
    SettingsManager, create_agent_session,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::work_engine::HistoryOverlay;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(super) async fn capture(case: &Case) -> Result<TranscriptContext, String> {
    let (_root, faux, session) = open_session().await?;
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
    let observed = observe_requests(&faux);
    session
        .prompt(case.ask.clone(), Default::default())
        .await
        .map_err(|e| e.to_string())?;
    session.dispose();
    captured_context(&observed)
}

fn observe_requests(faux: &FauxProviderHandle) -> Arc<Mutex<Option<TranscriptContext>>> {
    let observed = Arc::new(Mutex::new(None));
    let slot = observed.clone();
    faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        // The callback cannot return an error. Leave poison set for captured_context.
        if let Ok(mut request) = slot.lock() {
            *request = Some(input.context);
        }
        async { faux_assistant_message("recorded", Default::default()) }
    })]);
    observed
}

fn captured_context(
    observed: &Mutex<Option<TranscriptContext>>,
) -> Result<TranscriptContext, String> {
    observed
        .lock()
        .map_err(|_| "provider request capture lock poisoned".to_string())?
        .take()
        .ok_or_else(|| "no provider request captured".into())
}

async fn open_session() -> Result<(tempfile::TempDir, FauxProviderHandle, AgentSession), String> {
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
    Ok((root, faux, session))
}

pub(super) struct CorrectionCapture {
    pub(super) projection: TranscriptContext,
    pub(super) handoff: Option<Value>,
    pub(super) handoff_error: Option<String>,
    pub(super) work_history: Option<Value>,
}

/// Capture the same D2 projection plus the real Work rework handoff and
/// execution history produced after the correction message.
pub(super) async fn capture_correction(case: &CorrectionCase) -> Result<CorrectionCapture, String> {
    let (_root, faux, session) = open_session().await?;
    let engine = session.work_engine();
    let a = engine
        .create_with_contract(
            &case.goal,
            vec![case.ask.clone()],
            vec![],
            vec![case.constraint.clone()],
        )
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
    let observed = observe_requests(&faux);
    session
        .prompt(case.ask.clone(), Default::default())
        .await
        .map_err(|e| e.to_string())?;
    let projection = captured_context(&observed)?;
    let uid = engine
        .active_work_uid()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no active work uid".to_string())?;
    let (handoff, handoff_error) = match engine
        .rework(a.work_id, Some(case.correction.clone()))
        .await
    {
        Ok(()) => match engine.rework_handoff(&uid).await {
            Ok(Some(handoff)) => (
                Some(serde_json::to_value(&handoff).map_err(|e| e.to_string())?),
                None,
            ),
            Ok(None) => (None, Some("rework handoff unavailable".to_string())),
            Err(error) => (None, Some(error.to_string())),
        },
        Err(error) => (None, Some(error.to_string())),
    };
    let work_history = engine
        .history(&uid, &HistoryOverlay::default(), None)
        .await
        .ok()
        .and_then(|history| serde_json::to_value(&history).ok());
    session.dispose();
    Ok(CorrectionCapture {
        projection,
        handoff,
        handoff_error,
        work_history,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_distinguishes_missing_request_from_poisoned_record() {
        let observed = Mutex::new(Some(TranscriptContext::default()));
        assert_eq!(
            captured_context(&observed),
            Ok(TranscriptContext::default())
        );
        assert_eq!(
            captured_context(&observed),
            Err("no provider request captured".to_string())
        );
        let result = std::panic::catch_unwind(|| {
            let mut record = observed.lock().expect("healthy before simulated panic");
            *record = Some(TranscriptContext::default());
            panic!("interrupted writer");
        });
        assert!(result.is_err());
        assert_eq!(
            captured_context(&observed),
            Err("provider request capture lock poisoned".to_string())
        );
    }
}
