//! In-process evaluation inbox built entirely in a fresh temporary session.
//! It never accepts a caller-supplied user session or reads model credentials.

use std::sync::Arc;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_coding_agent::sdk_exports::{
    CreateModelRuntimeOptions, DefaultResourceLoader, DefaultResourceLoaderOptions, ModelRuntime,
    ModelsPathOption, NoTools, ResourceLoader, SessionManager, SettingsManager,
};
use kiana_config::settings::env::EffectiveEnv;
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_services::{
    AgentSessionServices, CreateAgentSessionFromServicesOptions, SessionRuntimeExtensions,
    create_agent_session_from_services_with_continuity_default,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::work_engine::{
    EventSubscription, ExternalEvent, ExternalEventReceipt, SubscriptionSpec, WorkEngineError,
    WorkEventInbox,
};
use tokio_util::sync::CancellationToken;

/// A delivery result is not a processing receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Inserted,
    Duplicate,
    Silent,
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("evaluation was cancelled before delivery")]
    Cancelled,
    #[error("evaluation session setup: {0}")]
    Setup(String),
    #[error(transparent)]
    Inbox(#[from] WorkEngineError),
}

/// A Work inbox whose owner, configuration, and data live under a private
/// temporary root created by this constructor. No model or tools are configured.
/// This entry does not attach to an already-running `work auto` process.
pub struct EvaluationInbox {
    inbox: WorkEventInbox,
    session: AgentSession,
    _root: tempfile::TempDir,
}

impl EvaluationInbox {
    /// Create a fresh local Work and its inbox; no subscription is confirmed.
    pub async fn new() -> Result<Self, DeliveryError> {
        let root = tempfile::tempdir().map_err(setup)?;
        let cwd = root.path().join("workspace");
        let agent = root.path().join("agent");
        let sessions = root.path().join("sessions");
        std::fs::create_dir_all(&cwd).map_err(setup)?;
        std::fs::create_dir_all(&agent).map_err(setup)?;
        let cwd = cwd
            .to_str()
            .ok_or_else(|| DeliveryError::Setup("invalid workspace path".into()))?
            .to_owned();
        let agent = agent
            .to_str()
            .ok_or_else(|| DeliveryError::Setup("invalid agent path".into()))?
            .to_owned();
        let sessions = sessions
            .to_str()
            .ok_or_else(|| DeliveryError::Setup("invalid session path".into()))?;
        let manager = SessionManager::create(&cwd, Some(sessions), None).map_err(setup)?;
        let settings =
            SettingsManager::in_memory_isolated(cwd.clone().into(), agent.clone().into())
                .ok_or_else(|| DeliveryError::Setup("evaluation paths must be absolute".into()))?;
        let loader = DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.clone(),
            agent_dir: agent.clone(),
            settings_manager: Some(settings.clone()),
            no_extensions: true,
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        });
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(InMemoryCredentialStore::new())),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            // Private catalog mode avoids consulting the user's saved cloud origin.
            // Refresh is disabled; this address is never contacted.
            catalog_base_url: Some("https://127.0.0.1".into()),
            ..Default::default()
        })
        .await
        .map_err(setup)?;
        let loader: Box<dyn ResourceLoader> = Box::new(loader);
        let services = AgentSessionServices {
            cwd,
            agent_dir: agent,
            model_runtime: runtime,
            settings_manager: settings,
            effective_env: Some(Arc::new(EffectiveEnv::default())),
            resource_loader: Arc::from(loader),
            diagnostics: Vec::new(),
        };
        let options = CreateAgentSessionFromServicesOptions {
            services,
            session_manager: manager,
            session_start_event: None,
            model: None,
            thinking_level: None,
            scoped_models: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: Some(NoTools::All),
            custom_tools: Vec::new(),
            loop_guard: None,
            budget_config: None,
            budget_overrides: None,
            loop_guard_overrides: None,
        };
        let extensions = SessionRuntimeExtensions {
            skip_default_model_discovery: true,
            memory_enabled_override: Some(false),
            ..Default::default()
        };
        let continuity = ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: false,
            ..ContinuityOptions::new(root.path().join("continuity"))
        };
        let session = create_agent_session_from_services_with_continuity_default(
            options,
            extensions,
            Some(continuity),
        )
        .await
        .map_err(setup)?
        .session;
        session
            .with_session_manager_mut(|manager| {
                manager.append_message(AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text("evaluation".into()),
                    timestamp: 1,
                })))
            })
            .map_err(setup)?;
        session.refresh_context();
        let engine = session.work_engine();
        let work = engine.create("evaluation", Vec::new()).await?;
        engine.focus(work.work_id).await?;
        let uid = engine
            .active_work_uid()
            .await?
            .ok_or_else(|| DeliveryError::Setup("missing Work identity".into()))?;
        let inbox = engine.open_external_event_inbox(&uid).await?;
        Ok(Self {
            inbox,
            session,
            _root: root,
        })
    }

    /// The evaluation driver must explicitly create and confirm its own subscription.
    pub async fn draft(&self, spec: SubscriptionSpec) -> Result<EventSubscription, DeliveryError> {
        Ok(self.inbox.create_subscription(spec).await?)
    }

    pub async fn confirm(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<EventSubscription, DeliveryError> {
        Ok(self.inbox.confirm_subscription(id, revision).await?)
    }

    pub async fn pause(&self, id: &str, revision: u64) -> Result<EventSubscription, DeliveryError> {
        Ok(self.inbox.pause_subscription(id, revision).await?)
    }

    pub async fn pending(&self, id: &str) -> Result<Vec<ExternalEvent>, DeliveryError> {
        Ok(self.inbox.pending(id).await?)
    }

    pub async fn receipts(&self, id: &str) -> Result<Vec<ExternalEventReceipt>, DeliveryError> {
        Ok(self.inbox.receipts(id).await?)
    }

    /// Cancellation is checked before the transaction, not polled afterward.
    /// The caller must continue awaiting; if the future is dropped, its outcome
    /// may be unknown and the caller must reconcile before retrying.
    pub async fn deliver(
        &self,
        id: &str,
        revision: u64,
        event: ExternalEvent,
        notify: bool,
        cancel: &CancellationToken,
    ) -> Result<Delivery, DeliveryError> {
        if cancel.is_cancelled() {
            return Err(DeliveryError::Cancelled);
        }
        if !notify {
            return Ok(Delivery::Silent);
        }
        Ok(if self.inbox.deliver(id, revision, event).await? {
            Delivery::Inserted
        } else {
            Delivery::Duplicate
        })
    }
}

impl Drop for EvaluationInbox {
    fn drop(&mut self) {
        self.session.dispose();
    }
}

fn setup(error: impl std::fmt::Display) -> DeliveryError {
    DeliveryError::Setup(error.to_string())
}

#[cfg(test)]
#[path = "work_event_bridge/tests.rs"]
mod tests;
