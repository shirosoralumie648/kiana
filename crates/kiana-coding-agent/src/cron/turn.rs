//! 为一次定时触发建立受限会话，限制上下文、工具、回合数与等待时间。

mod context_report;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::budget::BudgetConfig;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::layers::ConfigPaths;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{Settings, SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::source_info::{PathMetadata, SourceOrigin, SourceScope};
use kiana_resources::loader::{
    DefaultResourceLoader, DefaultResourceLoaderOptions, ResourceExtensionPath,
    ResourceExtensionPaths,
};
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;

use super::context::validate_context_sources;
use super::runner::{CronTurnHost, CronTurnRequest};
use super::security_fs::{validate_directory, validate_file};

const TURN_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_TURNS: u64 = 8;
const MAX_CONTEXT_BYTES: usize = 64 * 1024;
const READ_TOOLS: &[&str] = &["read", "grep", "find", "ls"];

/// Creates a fresh, in-memory session for every unattended turn.
pub struct CronSessionHost {
    agent_dir: PathBuf,
    ledger_root: Option<PathBuf>,
    model_runtime: ModelRuntime,
    session_defaults: Settings,
    sandbox_settings: serde_json::Value,
    settings_policy: SettingsLoadPolicy,
    config_paths: Option<ConfigPaths>,
}

impl CronSessionHost {
    /// Capture model defaults and services. Standalone hosts do not persist evidence
    /// unless configured with [`Self::with_ledger_root`].
    pub fn new(
        agent_dir: PathBuf,
        model_runtime: ModelRuntime,
        defaults: &Settings,
        sandbox_settings: serde_json::Value,
    ) -> Self {
        Self {
            agent_dir,
            ledger_root: None,
            model_runtime,
            session_defaults: Settings {
                default_provider: defaults.default_provider.clone(),
                default_model: defaults.default_model.clone(),
                default_thinking_level: defaults.default_thinking_level,
                ..Settings::default()
            },
            sandbox_settings,
            settings_policy: SettingsLoadPolicy {
                read_only: true,
                ..SettingsLoadPolicy::default()
            },
            config_paths: None,
        }
    }

    /// Require context evidence to be saved in this scheduler ledger before the turn.
    pub fn with_ledger_root(mut self, root: PathBuf) -> Self {
        self.ledger_root = Some(root);
        self
    }

    pub(crate) fn with_settings_source(mut self, settings: &SettingsManager) -> Self {
        self.settings_policy.skip_user_project_local =
            settings.load_policy().skip_user_project_local;
        self.config_paths = settings.watch_source().map(|source| source.paths);
        self
    }

    async fn create_turn_session(&self, request: &CronTurnRequest) -> Result<CronSession, String> {
        if !request.workdir.is_absolute() {
            return Err("Cron turn requires an absolute UTF-8 workdir".to_owned());
        }
        let workspace_root = request
            .workdir
            .canonicalize()
            .map_err(|error| format!("cannot resolve Cron workdir: {error}"))?;
        let workdir = workspace_root
            .to_str()
            .ok_or("Cron turn requires an absolute UTF-8 workdir")?;
        let agent_dir = self
            .agent_dir
            .to_str()
            .ok_or("Cron agent directory must be UTF-8")?;
        let settings = self.turn_settings(workdir, agent_dir);
        let session_manager = SessionManager::in_memory(workdir, None, None)
            .map_err(|error| format!("cannot create Cron session ledger: {error}"))?;
        #[allow(clippy::arc_with_non_send_sync)]
        let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: workdir.to_owned(),
            agent_dir: agent_dir.to_owned(),
            settings_manager: Some(settings.clone()),
            no_extensions: true,
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        }));
        if !request.skills.is_empty() {
            let skill_paths = read_skill_paths(&self.agent_dir, &request.skills)?;
            loader
                .extend_resources(ResourceExtensionPaths {
                    skill_paths,
                    ..Default::default()
                })
                .map_err(|error| format!("cannot load Cron skills: {error}"))?;
        }
        let model = request
            .model
            .as_deref()
            .map(|name| self.resolve_model(name))
            .transpose()?;
        let result = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(workdir.to_owned()),
            agent_dir: Some(agent_dir.to_owned()),
            settings_manager: Some(settings),
            session_manager: Some(session_manager),
            resource_loader: Some(loader),
            model_runtime: Some(self.model_runtime.clone()),
            model,
            no_tools: Some(NoTools::All),
            tools: Some(READ_TOOLS.iter().map(|name| (*name).to_owned()).collect()),
            budget_config: Some(
                BudgetConfig::new()
                    .with_max_turns(MAX_TURNS)
                    .with_max_wall_clock(TURN_TIMEOUT),
            ),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .map_err(|error| format!("cannot create isolated Cron session: {error}"))?;
        // The tool allowlist and workspace boundary still apply if managed policy
        // selects a different permission mode for this session.
        result.session.confine_tools_to_root(workspace_root);
        Ok(CronSession(result.session))
    }

    fn resolve_model(&self, name: &str) -> Result<kiana_ai::types::Model, String> {
        self.model_runtime
            .get_available_snapshot()
            .into_iter()
            .find(|model| {
                model.id == name
                    || name
                        .strip_prefix(&model.provider)
                        .and_then(|suffix| suffix.strip_prefix('/'))
                        == Some(model.id.as_str())
            })
            .ok_or_else(|| format!("unknown Cron model {name:?}"))
    }

    fn turn_settings(&self, cwd: &str, agent_dir: &str) -> SettingsManager {
        let project_trusted = !self.settings_policy.skip_user_project_local
            && matches!(ProjectTrustStore::new(agent_dir).get(cwd), Ok(Some(true)));
        let options = SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        };
        let settings = match self.config_paths.as_ref() {
            Some(paths) => SettingsManager::create_with_config_paths_and_policy(
                cwd,
                agent_dir,
                options,
                paths,
                self.settings_policy,
            ),
            None => SettingsManager::create_with_policy_and_options(
                cwd,
                agent_dir,
                self.settings_policy,
                options,
            ),
        };
        let mut overrides = serde_json::json!({
            "permissions": { "mode": "read-only" },
            "sandbox": self.sandbox_settings,
            "continuity": false,
            "cacheWarming": "off",
            "telemetry": { "enabled": false }
        });
        let resolved = settings.resolved();
        let defaults = serde_json::json!({
            "defaultProvider": self.session_defaults.default_provider,
            "defaultModel": self.session_defaults.default_model,
            "defaultThinkingLevel": self.session_defaults.default_thinking_level,
        });
        for (key, value) in defaults.as_object().into_iter().flatten() {
            if !value.is_null() && resolved.value().get(key).is_none() {
                overrides[key] = value.clone();
            }
        }
        settings.set_cli_overrides(overrides);
        settings
    }
}

struct CronSession(AgentSession);

impl Drop for CronSession {
    fn drop(&mut self) {
        self.0.dispose();
    }
}

#[async_trait(?Send)]
impl CronTurnHost for CronSessionHost {
    async fn execute_cron_turn(&self, request: &CronTurnRequest) -> Result<(), String> {
        execute_cron_turn(self, request).await
    }
}

/// Execute an unattended turn in a new session with a bounded lifetime.
pub async fn execute_cron_turn(
    host: &CronSessionHost,
    request: &CronTurnRequest,
) -> Result<(), String> {
    tokio::time::timeout(TURN_TIMEOUT, async {
        let context = load_context(host.agent_dir.join("sessions"), &request.context_from).await?;
        if let Some(root) = host.ledger_root.clone() {
            persist_context_evidence(root, request, context.report.clone()).await?;
        }
        // Session boundary events need an engine even with an empty extension set.
        let _extension_host = crate::app::extension_host::require_host()?;
        let session = host.create_turn_session(request).await?;
        for skill in &request.skills {
            session
                .0
                .activate_skill(skill)
                .map_err(|error| format!("cannot activate Cron skill {skill:?}: {error}"))?;
        }
        session.0.run_session_start_hook("startup").await;
        let result = session
            .0
            .prompt_scheduled(
                render_prompt(request, &context.render()),
                PromptOptions {
                    source: Some(kiana_ext_api::events::InputSource::Extension),
                    expand_prompt_templates: Some(false),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| format!("Cron turn failed: {error}"));
        session.0.run_session_end_hook("shutdown").await;
        result
    })
    .await
    .map_err(|_| {
        format!(
            "Cron turn exceeded its {}s deadline",
            TURN_TIMEOUT.as_secs()
        )
    })?
}

async fn load_context(
    root: PathBuf,
    sources: &[String],
) -> Result<super::context::LoadedContext, String> {
    validate_context_sources(sources)?;
    if sources.is_empty() {
        return Ok(super::context::LoadedContext::empty(MAX_CONTEXT_BYTES));
    }
    let sources = sources.to_vec();
    tokio::task::spawn_blocking(move || {
        context_report::load_context_report_with_budget(&root, &sources, MAX_CONTEXT_BYTES)
    })
    .await
    .map_err(|error| format!("cannot load Cron context: {error}"))?
}

async fn persist_context_evidence(
    root: PathBuf,
    request: &CronTurnRequest,
    report: super::ContextReport,
) -> Result<(), String> {
    use super::store::{ContextEvidence, CronStore, ExecutionStatus, FileCronStore};
    let id = request.execution_id.clone();
    let job_id = request.job_id.clone();
    let slot = request.slot;
    let report = serde_json::to_value(report)
        .map_err(|_| "cannot encode Cron context evidence".to_string())?;
    tokio::task::spawn_blocking(move || {
        let store = FileCronStore::new(root)
            .map_err(|_| "cannot open Cron execution ledger".to_string())?;
        let saved = store
            .update_execution(&id, |execution| {
                if execution.status != ExecutionStatus::Running
                    || execution.job_id != job_id
                    || execution.slot != slot
                {
                    return None;
                }
                execution.context_evidence = Some(ContextEvidence { version: 1, report });
                Some(())
            })
            .map_err(|_| "cannot write Cron context evidence".to_string())?;
        saved.ok_or_else(|| "Cron execution is no longer running".to_string())
    })
    .await
    .map_err(|e| format!("cannot persist Cron context evidence: {e}"))?
}

fn render_prompt(request: &CronTurnRequest, context: &str) -> String {
    let mut prompt = request.prompt.clone();
    for (tag, value) in [
        ("cron-workdir", request.workdir.to_str().unwrap_or_default()),
        ("cron-session-context", context),
        (
            "managed-script-output",
            request.script_output.as_deref().unwrap_or_default(),
        ),
    ] {
        if !value.trim().is_empty() {
            super::runner::append_xml_data(&mut prompt, tag, value);
        }
    }
    prompt
}

fn read_skill_paths(
    agent_dir: &Path,
    names: &[String],
) -> Result<Vec<ResourceExtensionPath>, String> {
    let root = agent_dir.join("skills");
    let metadata = std::fs::symlink_metadata(&root)
        .and_then(|metadata| validate_directory(&metadata))
        .map_err(|error| format!("cannot read user Cron skills: {error}"));
    metadata?;
    names
        .iter()
        .map(|name| {
            kiana_session_core::session_manager::assert_valid_session_id(name)
                .map_err(|_| format!("invalid Cron skill name {name:?}"))?;
            let dir = root.join(name);
            let nested =
                std::fs::symlink_metadata(&dir).and_then(|metadata| validate_directory(&metadata));
            let path = match nested {
                Ok(()) => dir.join("SKILL.md"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    root.join(format!("{name}.md"))
                }
                Err(error) => return Err(format!("cannot read Cron skill {name:?}: {error}")),
            };
            std::fs::symlink_metadata(&path)
                .and_then(|metadata| validate_file(&metadata))
                .map_err(|error| format!("cannot read Cron skill {name:?}: {error}"))?;
            Ok(ResourceExtensionPath {
                path: path
                    .to_str()
                    .ok_or("Cron skill path must be UTF-8")?
                    .to_owned(),
                metadata: PathMetadata {
                    source: "user".to_owned(),
                    scope: SourceScope::User,
                    origin: SourceOrigin::TopLevel,
                    base_dir: None,
                    package_root: None,
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
