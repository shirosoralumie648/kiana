//! Six synthetic comparisons through the production Fleet reviewer. An operator
//! must supply an isolated model configuration; this program never runs builders.
mod fixtures;

use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::auth::types::AuthContext;
use kiana_ai::models::store::InMemoryModelsStore;
use kiana_ai::types::ModelThinkingLevel;
use kiana_coding_agent::sdk_exports::{
    AgentSession, CreateAgentSessionOptions, CreateModelRuntimeOptions, DefaultResourceLoader,
    DefaultResourceLoaderOptions, ModelRuntime, ModelsPathOption, NoTools, SessionManager,
    SettingsManager, create_agent_session,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::role_charter::{RoleCharter, RoleCharterDeliverable, RoleCharterOverrides};
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::types::{ClauseId, ConfirmationRef, WorkUid};
use kiana_session::work_pm_v2::host_authority::session_authority;
use kiana_session::work_pm_v2::{
    EarsAcceptance, WorkInitiation, WorkPackage, WorkProject, WorkStrategy,
};
use serde_json::json;
use std::io::{IsTerminal, Read, Write};
use std::sync::Arc;
use std::time::Instant;

const PER_CALL: f64 = 0.09;
const TOTAL: f64 = 0.60;
const GOAL: &str = "Choose a candidate that passes normal, empty, and duplicate checks.";

async fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 5
        || args[1] != "--isolated-model-dir"
        || !["six", "edge"].contains(&args[4].as_str())
    {
        return Err(
            "usage: kiana-ultra-review-trial --isolated-model-dir DIR PROVIDER six|edge".into(),
        );
    }
    let (_root, session) = open_session(std::path::Path::new(&args[2]), &args[3]).await?;
    let issuer = session.session_id();
    let work = prepare_work(&session)?;
    let trials = if args[4] == "six" {
        fixtures::trials()
    } else {
        fixtures::edge_trials()
    };
    for trial in trials {
        let reviewer = WorkPackage {
            charter: RoleCharter {
                charter_id: "review".into(),
                issued_by: issuer.clone(),
                base_template: "reviewer".into(),
                domain_expertise: "Software engineering and regression testing".into(),
                mission: GOAL.into(),
                project_standards: vec![],
                watch_outs: vec![],
                frozen_interfaces: vec![],
                deliverable_and_checks: RoleCharterDeliverable {
                    artifacts: vec![],
                    required_checks: vec!["goal".into()],
                },
                overrides: RoleCharterOverrides {
                    max_turns: Some(1),
                    max_tokens: Some(2048),
                    max_budget_usd: Some(PER_CALL),
                    ..Default::default()
                },
            },
            task: format!("只读评审以下目标的独立方案，用中文给出理由。目标：{GOAL}"),
            max_budget_usd: PER_CALL,
            isolation: None,
        };
        let start = Instant::now();
        let (reviewer, decision) = work
            .review_fixture(trial.candidates, reviewer)
            .await
            .map_err(|_| format!("{} did not complete; trial stopped", trial.id))?;
        let elapsed = start.elapsed().as_millis();
        let snapshot = work
            .fleet()
            .inspect(reviewer)
            .map_err(|_| "missing reviewer usage")?;
        let record = json!({"case_id":trial.id, "preferred_agent":decision.preferred_agent,
            "rationale":decision.rationale, "falsified_hypotheses":decision.falsified_hypotheses,
            "citation_correct":null, "cost_usd":snapshot.cost_usd, "latency_ms":elapsed});
        writeln!(
            std::io::stdout().lock(),
            "{}",
            kiana_json::stringify_native(&record)
        )
        .map_err(|_| "cannot write trial record")?;
    }
    session.dispose();
    Ok(())
}

fn prepare_work(session: &AgentSession) -> Result<WorkProject, String> {
    let issuer = session.session_id();
    let mut authority = session_authority(session, issuer);
    authority.rules.max_turns = Some(1);
    authority.rules.max_tokens = Some(2048);
    authority.rules.max_budget_usd = Some(TOTAL);
    authority.rules.verification_checks.insert("goal".into());
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef("fixture".into()),
        edit: IntentEdit::Add {
            clause: VersionedClause::Clause {
                id: ClauseId("goal".into()),
                text: GOAL.into(),
            },
        },
    })
    .map_err(|_| "invalid trial goal")?;
    let work = WorkProject::new(
        session.work_fleet(authority.clone()),
        authority,
        WorkInitiation {
            work: WorkUid("ultra-review-trial".into()),
            goal,
            acceptance: vec![EarsAcceptance {
                id: ClauseId("goal".into()),
                statement: format!(
                    "At delivery the verifier shall check {GOAL:?} against test evidence."
                ),
            }],
            max_budget_usd: TOTAL,
            strategy: WorkStrategy::UltraWork,
        },
    )
    .map_err(|_| "cannot initiate trial")?;
    work.freeze_plan(Default::default())
        .map_err(|_| "cannot freeze trial")?;
    Ok(work)
}

async fn open_session(
    dir: &std::path::Path,
    provider: &str,
) -> Result<(tempfile::TempDir, AgentSession), String> {
    let config = std::fs::read_to_string(dir.join("models.json"))
        .map_err(|_| "cannot read isolated model configuration")?;
    let config = kiana_json::parse_native(&config).map_err(|_| "invalid model configuration")?;
    if !safe_config(&config, provider) {
        return Err(
            "model configuration must not contain auth, headers, environment or command values"
                .into(),
        );
    }
    let root = tempfile::tempdir().map_err(|_| "cannot create temporary workspace")?;
    let models_path = root.path().join("models.json");
    std::fs::write(&models_path, kiana_json::stringify_native(&config))
        .map_err(|_| "cannot prepare isolated model configuration")?;
    if std::io::stdin().is_terminal() {
        return Err("credential must be supplied through a private stdin pipe".into());
    }
    let mut credential = String::new();
    std::io::stdin()
        .take(8193)
        .read_to_string(&mut credential)
        .map_err(|_| "cannot read credential")?;
    if credential.len() > 8192
        || credential.trim().is_empty()
        || credential.trim().contains(['\r', '\n'])
    {
        return Err("invalid stdin credential".into());
    }
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(InMemoryCredentialStore::new())),
        auth_context: Some(Arc::new(IsolatedAuthContext)),
        models_path: ModelsPathOption::Path(models_path.to_string_lossy().into_owned()),
        models_store: Some(Arc::new(InMemoryModelsStore::new())),
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .map_err(|_| "model runtime unavailable")?;
    runtime
        .set_runtime_api_key(provider, credential.trim(), Default::default())
        .await
        .map_err(|_| "cannot set temporary credential")?;
    drop(credential);
    let model = runtime
        .get_model(provider, "gpt-6-luna")
        .ok_or("gpt-6-luna is not configured in the isolated model directory")?;
    // Refuse unpriced models: the native Work admission needs a usable price.
    if !(model.cost.input.is_finite()
        && model.cost.output.is_finite()
        && model.cost.input > 0.0
        && model.cost.output > 0.0)
    {
        return Err("model prices must be configured before the trial".into());
    }
    let cwd = root.path().to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(
        serde_json::from_value(json!({
            "compaction":{"enabled":false},"memory":{"enabled":false}
        }))
        .map_err(|_| "invalid settings")?,
    );
    #[expect(clippy::arc_with_non_send_sync, reason = "single-threaded trial")]
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd.clone(),
        agent_dir: cwd.clone(),
        settings_manager: Some(settings.clone()),
        no_extensions: true,
        no_skills: true,
        no_prompt_templates: true,
        no_themes: true,
        no_context_files: true,
        ..Default::default()
    }));
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd.clone()),
        model_runtime: Some(runtime),
        model: Some(model),
        thinking_level: Some(ModelThinkingLevel::Low),
        session_manager: Some(
            SessionManager::in_memory(&cwd, None, None).map_err(|_| "session error")?,
        ),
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
    .map_err(|_| "cannot start isolated session")?
    .session;
    Ok((root, session))
}

/// Deny provider discovery from the parent environment or filesystem.
struct IsolatedAuthContext;

#[async_trait::async_trait]
impl AuthContext for IsolatedAuthContext {
    async fn env(&self, _: &str) -> Option<String> {
        None
    }
    async fn file_exists(&self, _: &str) -> bool {
        false
    }
}

/// Accept only the small, auditable subset needed for this one model.
fn safe_config(value: &serde_json::Value, provider: &str) -> bool {
    fn keys(value: &serde_json::Value, allowed: &[&str]) -> bool {
        value
            .as_object()
            .is_some_and(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
    }
    if provider.is_empty()
        || provider.len() > 64
        || !provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || !keys(value, &["providers"])
    {
        return false;
    }
    let Some(providers) = value["providers"].as_object() else {
        return false;
    };
    if providers.len() != 1 {
        return false;
    }
    let Some(config) = providers.get(provider) else {
        return false;
    };
    if !keys(config, &["baseUrl", "api", "models"]) {
        return false;
    }
    let Some(endpoint) = config["baseUrl"]
        .as_str()
        .and_then(|s| reqwest::Url::parse(s).ok())
    else {
        return false;
    };
    if !matches!(endpoint.scheme(), "http" | "https")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || !["/", "/v1", "/v1/"].contains(&endpoint.path())
    {
        return false;
    }
    if !matches!(
        config["api"].as_str(),
        Some("openai-completions" | "openai-responses")
    ) {
        return false;
    }
    let Some(models) = config["models"].as_array() else {
        return false;
    };
    if models.len() != 1 {
        return false;
    }
    let model = &models[0];
    if !keys(
        model,
        &[
            "id",
            "name",
            "reasoning",
            "input",
            "contextWindow",
            "maxTokens",
            "cost",
        ],
    ) || model["id"] != "gpt-6-luna"
        || model.get("name").is_some_and(|v| v != "gpt-6-luna")
        || model.get("reasoning").is_some_and(|v| !v.is_boolean())
        || model.get("input").is_some_and(|v| v != &json!(["text"]))
    {
        return false;
    }
    for key in ["contextWindow", "maxTokens"] {
        if model
            .get(key)
            .is_some_and(|v| !v.as_u64().is_some_and(|n| n > 0))
        {
            return false;
        }
    }
    let cost = &model["cost"];
    if !keys(cost, &["input", "output", "cacheRead", "cacheWrite"]) {
        return false;
    }
    ["input", "output"].iter().all(|key| {
        cost[*key]
            .as_f64()
            .is_some_and(|n| n.is_finite() && n > 0.0)
    }) && ["cacheRead", "cacheWrite"].iter().all(|key| {
        cost.get(*key)
            .is_none_or(|v| v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0))
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = tokio::task::LocalSet::new().run_until(run()).await {
        if writeln!(std::io::stderr().lock(), "{error}").is_err() {
            std::process::exit(2);
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_configuration_rejects_embedded_credentials_and_unknown_fields() {
        let valid = json!({"providers":{"trial":{"baseUrl":"https://example.invalid/v1", "api":"openai-completions", "models":[{"id":"gpt-6-luna", "cost":{"input":1.0,"output":1.0}}]}}});
        assert!(safe_config(&valid, "trial"));
        for endpoint in [
            "https://user:secret@example.invalid/v1",
            "https://example.invalid/v1?token=secret",
            "https://example.invalid/secret",
        ] {
            let mut invalid = valid.clone();
            invalid["providers"]["trial"]["baseUrl"] = json!(endpoint);
            assert!(!safe_config(&invalid, "trial"));
        }
        for field in ["apiKey", "auth", "headers", "samplingParams", "baseUrl"] {
            let mut invalid = valid.clone();
            invalid["providers"]["trial"]["models"][0][field] = json!("secret");
            assert!(!safe_config(&invalid, "trial"));
        }
    }

    /// Constructs the actual Work and freezes its plan without a provider,
    /// model request, candidate, or synthetic executor.
    #[tokio::test(flavor = "current_thread")]
    async fn offline_work_prerequisites_accept_the_trial_contract() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let root = tempfile::tempdir().unwrap();
                let cwd = root.path().to_string_lossy().into_owned();
                let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                    credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                    models_store: Some(Arc::new(InMemoryModelsStore::new())),
                    models_path: ModelsPathOption::Disabled,
                    allow_model_network: false,
                    refresh_on_create: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap();
                let settings = SettingsManager::in_memory(Default::default());
                #[expect(clippy::arc_with_non_send_sync, reason = "single-threaded test")]
                let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                    cwd: cwd.clone(),
                    agent_dir: cwd.clone(),
                    settings_manager: Some(settings.clone()),
                    no_extensions: true,
                    no_skills: true,
                    no_prompt_templates: true,
                    no_themes: true,
                    no_context_files: true,
                    ..Default::default()
                }));
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.clone()),
                    agent_dir: Some(cwd.clone()),
                    model_runtime: Some(runtime),
                    skip_default_model_discovery: true,
                    no_tools: Some(NoTools::All),
                    session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                    settings_manager: Some(settings),
                    resource_loader: Some(loader),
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
                .unwrap()
                .session;
                let work = prepare_work(&session).expect("trial prerequisites must be accepted");
                assert!(work.plan().is_some());
                session.dispose();
            })
            .await;
    }
}
