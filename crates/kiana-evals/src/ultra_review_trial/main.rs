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
const MAX_OUTPUT: u64 = 512;
const GOAL: &str = "Choose a candidate that passes normal, empty, and duplicate checks.";

async fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    let args = parse_cli(&args)?;
    let (_root, session, unpriced) = open_session(
        std::path::Path::new(args.dir),
        args.provider,
        args.model_id,
        args.unpriced,
    )
    .await?;
    let issuer = session.session_id();
    let work = prepare_work(&session)?;
    let trials = if args.suite == "six" {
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
        let (reviewer, decision) = match work.review_fixture(trial.candidates, reviewer).await {
            Ok(result) => result,
            Err(failure) => {
                let report =
                    serde_json::to_value(&failure).map_err(|_| "cannot encode diagnostic")?;
                writeln!(
                    std::io::stderr().lock(),
                    "{}",
                    kiana_json::stringify_native(&report)
                )
                .map_err(|_| "cannot write diagnostic")?;
                return Err("review trial stopped".into());
            }
        };
        let elapsed = start.elapsed().as_millis();
        let snapshot = work
            .fleet()
            .inspect(reviewer)
            .map_err(|_| "missing reviewer usage")?;
        let budget = work
            .budget()
            .map_err(|_| "cannot read retained Work budget")?;
        let record = json!({"case_id":trial.id, "preferred_agent":decision.preferred_agent,
            "rationale":decision.rationale, "falsified_hypotheses":decision.falsified_hypotheses,
            "citation_correct":null, "cost_usd": if unpriced { None } else { Some(snapshot.cost_usd) },
            "pricing": if unpriced { "unpriced" } else { "priced" },
            "work_reserved_usd": budget.reserved_usd, "work_limit_usd": budget.limit_usd,
            "latency_ms":elapsed});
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

struct TrialArgs<'a> {
    dir: &'a str,
    provider: &'a str,
    model_id: &'a str,
    suite: &'a str,
    unpriced: bool,
}

fn parse_cli(args: &[String]) -> Result<TrialArgs<'_>, String> {
    if !(args.len() == 7 || args.len() == 8)
        || args[1] != "--isolated-model-dir"
        || args[4] != "--model-id"
        || !["gpt-6-luna", "codex/gpt-6-luna"].contains(&args[5].as_str())
        || !["six", "edge"].contains(&args[6].as_str())
        || (args.len() == 8 && (args[7] != "--accept-unpriced" || args[6] != "six"))
    {
        return Err("usage: kiana-ultra-review-trial --isolated-model-dir DIR PROVIDER --model-id MODEL six|edge [--accept-unpriced]".into());
    }
    Ok(TrialArgs {
        dir: &args[2],
        provider: &args[3],
        model_id: &args[5],
        suite: &args[6],
        unpriced: args.len() == 8,
    })
}

fn model_is_unpriced(cost: &kiana_ai::types::ModelCost) -> bool {
    [cost.input, cost.output, cost.cache_read, cost.cache_write]
        .into_iter()
        .all(|n| n == 0.0)
        && cost.tiers.as_ref().is_none_or(|tiers| {
            tiers.iter().all(|tier| {
                [tier.input, tier.output, tier.cache_read, tier.cache_write]
                    .into_iter()
                    .all(|n| n == 0.0)
            })
        })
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
        session
            .work_fleet_for_review_trial(authority.clone())
            .map_err(|_| "cannot create isolated review transport")?,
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
    model_id: &str,
    accept_unpriced: bool,
) -> Result<(tempfile::TempDir, AgentSession, bool), String> {
    let config = std::fs::read_to_string(dir.join("models.json"))
        .map_err(|_| "cannot read isolated model configuration")?;
    let config = kiana_json::parse_native(&config).map_err(|_| "invalid model configuration")?;
    if !safe_config(&config, provider, model_id, accept_unpriced) {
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
    let (model, unpriced) = validate_resolved_model(&runtime, provider, model_id, accept_unpriced)?;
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
    let selected_model = model.clone();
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
    if session.model().as_ref() != Some(&selected_model) {
        return Err("session did not retain the selected model".into());
    }
    Ok((root, session, unpriced))
}

fn validate_resolved_model(
    runtime: &ModelRuntime,
    provider: &str,
    model_id: &str,
    accept_unpriced: bool,
) -> Result<(kiana_ai::types::Model, bool), String> {
    let model = runtime
        .get_model(provider, model_id)
        .ok_or("the selected model is not configured in the isolated model directory")?;
    if model.provider != provider
        || model.id != model_id
        || model.api != "openai-completions"
        || model.sampling_params.is_some()
        || model.sampling_params_by_thinking_level.is_some()
        || !["max_tokens", "max_completion_tokens"].contains(
            &kiana_ai::api::openai_completions::get_compat(&model)
                .max_tokens_field
                .as_str(),
        )
        || !model
            .max_tokens
            .is_some_and(|limit| (1..=MAX_OUTPUT).contains(&limit))
    {
        return Err("resolved model differs from the selected route or output limit".into());
    }
    let unpriced = model_is_unpriced(&model.cost);
    if unpriced != accept_unpriced
        || (!unpriced
            && !(model.cost.input.is_finite()
                && model.cost.output.is_finite()
                && model.cost.input > 0.0
                && model.cost.output > 0.0))
    {
        return Err("model pricing does not match the selected pricing mode".into());
    }
    // Match the same first-match rule used by resolve_subagent_model, so a
    // model ID or display-name collision cannot silently change the provider.
    let route = format!("{provider}/{model_id}");
    let first = runtime
        .get_models(None)
        .into_iter()
        .find(|candidate| {
            candidate.id == route
                || format!("{}/{}", candidate.provider, candidate.id) == route
                || candidate.name == route
        })
        .ok_or("selected route cannot be resolved")?;
    if first != model {
        return Err("selected route is ambiguous".into());
    }
    Ok((model, unpriced))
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
fn safe_config(
    value: &serde_json::Value,
    provider: &str,
    model_id: &str,
    accept_unpriced: bool,
) -> bool {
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
        || !["gpt-6-luna", "codex/gpt-6-luna"].contains(&model_id)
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
    if !matches!(config["api"].as_str(), Some("openai-completions")) {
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
    ) || model["id"] != model_id
        || model.get("name").is_some_and(|v| v != model_id)
        || model.get("reasoning").is_some_and(|v| !v.is_boolean())
        || model.get("input").is_some_and(|v| v != &json!(["text"]))
    {
        return false;
    }
    if !model["maxTokens"]
        .as_u64()
        .is_some_and(|n| (1..=MAX_OUTPUT).contains(&n))
        || model
            .get("contextWindow")
            .is_some_and(|v| !v.as_u64().is_some_and(|n| n > 0))
    {
        return false;
    }
    if accept_unpriced {
        return model.get("cost").is_none();
    }
    let cost = &model["cost"];
    if !keys(cost, &["input", "output", "cacheRead", "cacheWrite"]) {
        return false;
    }
    let Some(input) = cost["input"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
    else {
        return false;
    };
    let Some(output) = cost["output"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
    else {
        return false;
    };
    let cache =
        ["cacheRead", "cacheWrite"].map(|key| cost.get(key).map_or(Some(0.0), |v| v.as_f64()));
    if cache
        .iter()
        .any(|n| !n.is_some_and(|n| n.is_finite() && n >= 0.0))
    {
        return false;
    }
    input > 0.0 && output > 0.0
}

fn main() {
    // A panic payload or Rust's default hook may contain a local path or
    // provider text. Never print either in this isolated diagnostic process.
    std::panic::set_hook(Box::new(|_| {
        if writeln!(
            std::io::stderr().lock(),
            r#"{{"stage":"internal","category":"panic"}}"#
        )
        .is_err()
        {
            std::process::exit(2);
        }
    }));
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            if writeln!(
                std::io::stderr().lock(),
                r#"{{"stage":"startup","category":"runtime_unavailable"}}"#
            )
            .is_err()
            {
                std::process::exit(2);
            }
            std::process::exit(1);
        }
    };
    if let Err(error) = runtime.block_on(tokio::task::LocalSet::new().run_until(run())) {
        if writeln!(std::io::stderr().lock(), "{error}").is_err() {
            std::process::exit(2);
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
