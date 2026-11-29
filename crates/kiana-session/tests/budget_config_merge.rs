use std::rc::Rc;
use std::sync::{Arc, Mutex};

use kiana_agent_core::budget::BudgetConfig;
use kiana_agent_core::loop_guard::{
    DetectorThreshold, LoopDetectorKind, LoopGuard, LoopGuardConfig, LoopGuardHandle,
};
use kiana_ai::providers::faux::{RegisterFauxProviderOptions, create_faux_core};
use kiana_config::settings::SettingsManager;
use kiana_resources::loader::DefaultResourceLoaderOptions;
use kiana_session::agent_session_services::{
    BudgetOverrides, CreateAgentSessionFromServicesOptions, CreateAgentSessionServicesOptions,
    LoopGuardOverrides, create_agent_session_from_services, create_agent_session_services,
    merge_budget_config, merge_loop_guard_config,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};

async fn session_configs(
    settings: Value,
    budget_config: Option<BudgetConfig>,
    budget_overrides: Option<BudgetOverrides>,
    loop_guard: Option<LoopGuardHandle>,
    loop_guard_overrides: Option<LoopGuardOverrides>,
) -> (Option<BudgetConfig>, Option<LoopGuardHandle>) {
    tokio::task::LocalSet::new()
        .run_until(async {
            let engine = Rc::new(kiana_extensions::engine::JsEngine::new().expect("JS engine"));
            kiana_extensions::engine::install(&engine).expect("engine prelude");
            kiana_extensions::runner::context::install(&engine).expect("context.js");
            kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).expect("dispatch.js");

            let workspace = tempfile::tempdir().expect("temporary workspace");
            let cwd = workspace.path().to_str().expect("Unicode workspace path");
            let settings_manager =
                SettingsManager::in_memory(serde_json::from_value(settings).expect("settings"));
            let services = create_agent_session_services(CreateAgentSessionServicesOptions {
                cwd: cwd.to_owned(),
                agent_dir: Some(
                    workspace
                        .path()
                        .join("agent")
                        .to_string_lossy()
                        .into_owned(),
                ),
                settings_manager: Some(settings_manager),
                resource_loader_options: Some(DefaultResourceLoaderOptions {
                    no_extensions: true,
                    no_skills: true,
                    no_prompt_templates: true,
                    no_themes: true,
                    no_context_files: true,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .expect("create session services");
            let faux = create_faux_core(RegisterFauxProviderOptions::default());
            let created =
                create_agent_session_from_services(CreateAgentSessionFromServicesOptions {
                    services,
                    session_manager: SessionManager::in_memory(cwd, None, None)
                        .expect("in-memory session manager"),
                    session_start_event: None,
                    model: Some(faux.get_model(None).expect("faux model").clone()),
                    thinking_level: None,
                    scoped_models: Vec::new(),
                    tools: None,
                    exclude_tools: None,
                    no_tools: None,
                    custom_tools: Vec::new(),
                    loop_guard,
                    budget_config,
                    budget_overrides,
                    loop_guard_overrides,
                })
                .await
                .expect("create session from services");

            let agent = created.session.agent();
            let budget = agent
                .budget()
                .map(|handle| handle.lock().expect("budget lock").config().clone());
            let guard = agent.loop_guard();
            created.session.dispose();
            (budget, guard)
        })
        .await
}

#[tokio::test]
async fn budget_settings_cli_field_merge_preserves_unset_settings_caps() {
    let settings = json!({ "budget": { "maxTurns": 40, "maxTokens": 1000, "maxCostUsd": 2.0 } });
    let base = BudgetConfig::default()
        .with_max_turns(40)
        .with_max_tokens(1000)
        .with_max_cost_usd(2.0);
    let turn_cap = BudgetOverrides {
        max_turns: Some(5),
        ..Default::default()
    };
    let cost_cap = BudgetOverrides {
        max_cost_usd: Some(3.0),
        ..Default::default()
    };
    let session = BudgetConfig {
        max_turns: Some(10),
        max_cost_usd: Some(4.0),
        max_wall_clock_ms: Some(250),
        ..Default::default()
    };
    let cli_over_session = BudgetOverrides {
        max_turns: Some(5),
        max_cost_usd: Some(3.0),
        ..Default::default()
    };
    for (session, cli, expected) in [
        (None, None, base.clone()),
        (None, Some(turn_cap), base.clone().with_max_turns(5)),
        (None, Some(cost_cap), base.clone().with_max_cost_usd(3.0)),
        (
            Some(BudgetConfig::default().with_max_turns(5)),
            None,
            base.clone().with_max_turns(5),
        ),
        (
            Some(session),
            Some(cli_over_session),
            BudgetConfig {
                max_turns: Some(5),
                max_cost_usd: Some(3.0),
                max_wall_clock_ms: Some(250),
                ..base.clone()
            },
        ),
    ] {
        let expected = Some(expected);
        assert_eq!(
            merge_budget_config(Some(base.clone()), session.clone(), cli.as_ref()),
            expected
        );
        let (actual, _) = session_configs(settings.clone(), session, cli, None, None).await;
        assert_eq!(actual, expected);
    }

    let empty = BudgetOverrides::default();
    assert!(empty.is_empty());
    assert!(
        !BudgetOverrides {
            max_wall_clock_ms: Some(0),
            ..Default::default()
        }
        .is_empty()
    );
    assert_eq!(merge_budget_config(None, None, Some(&empty)), None);
    let warnings_only = json!({ "budget": { "warnRatios": [0.25] } });
    let (actual, _) = session_configs(warnings_only.clone(), None, Some(empty), None, None).await;
    assert_eq!(actual, None);
    let (actual, _) = session_configs(
        warnings_only,
        None,
        Some(BudgetOverrides {
            max_tokens: Some(1000),
            ..Default::default()
        }),
        None,
        None,
    )
    .await;
    assert_eq!(
        actual,
        Some(BudgetConfig {
            warn_ratios: vec![0.25],
            ..BudgetConfig::default().with_max_tokens(1000)
        })
    );
}

#[tokio::test]
async fn loop_guard_settings_cli_merge_preserves_fields_and_honors_explicit_disable() {
    let kind = LoopDetectorKind::ConsecutiveToolCalls;
    let settings = json!({ "loopGuard": { "enabled": true, "stopAt": 5, "globalWindow": 35 } });
    let base = LoopGuardConfig {
        global_window: 35,
        ..LoopGuardConfig::default().with_threshold(kind, DetectorThreshold::new(3, 5))
    };
    let stop = LoopGuardOverrides {
        stop_on_detection: Some(true),
        ..Default::default()
    };
    let disable = LoopGuardOverrides {
        enabled: Some(false),
        ..Default::default()
    };
    for (settings, settings_base, cli, expected) in [
        (
            settings.clone(),
            Some(base.clone()),
            Some(stop.clone()),
            LoopGuardConfig {
                stop_on_detection: true,
                ..base.clone()
            },
        ),
        (
            settings.clone(),
            Some(base.clone()),
            Some(disable.clone()),
            LoopGuardConfig {
                enabled: false,
                ..base.clone()
            },
        ),
        (settings, Some(base.clone()), None, base),
        (json!({}), None, None, LoopGuardConfig::default()),
    ] {
        assert_eq!(
            merge_loop_guard_config(settings_base, None, cli.as_ref()),
            Some(expected.clone())
        );
        let (_, guard) = session_configs(settings, None, None, None, cli).await;
        let guard = guard.expect("effective loop guard");
        assert_eq!(guard.lock().expect("loop guard lock").config(), &expected);
    }

    let thresholds = [(kind, DetectorThreshold::new(2, 7))].into();
    let session = LoopGuardOverrides {
        enabled: Some(false),
        stop_on_detection: Some(true),
        thresholds: Some(thresholds),
        soft_tool_calls_per_turn: Some(10),
        hard_tool_call_multiplier: Some(4),
        global_window: Some(25),
    };
    let cli = LoopGuardOverrides {
        enabled: Some(true),
        stop_on_detection: Some(false),
        global_window: Some(50),
        ..Default::default()
    };
    let merged = merge_loop_guard_config(None, Some(&session), Some(&cli));
    assert_eq!(
        merged,
        Some(LoopGuardConfig {
            enabled: true,
            stop_on_detection: false,
            thresholds: session.thresholds.expect("session thresholds"),
            soft_tool_calls_per_turn: 10,
            hard_tool_call_multiplier: 4,
            global_window: 50,
        })
    );

    let disabled_settings = json!({ "loopGuard": { "enabled": false, "stopAt": 7 } });
    let (_, guard) = session_configs(disabled_settings.clone(), None, None, None, None).await;
    assert!(guard.is_none());
    let (_, guard) = session_configs(disabled_settings, None, None, None, Some(cli)).await;
    let guard = guard.expect("re-enabled loop guard");
    let config = guard.lock().expect("loop guard lock").config().clone();
    assert!(config.enabled);
    assert_eq!(config.thresholds[&kind].stop_at, 7);

    let explicit = Arc::new(Mutex::new(LoopGuard::new(
        LoopGuardConfig::default().with_threshold(kind, DetectorThreshold::new(2, 8)),
    )));
    let (_, guard) =
        session_configs(json!({}), None, None, Some(Arc::clone(&explicit)), None).await;
    assert!(Arc::ptr_eq(&guard.expect("explicit loop guard"), &explicit));
    let (_, guard) = session_configs(json!({}), None, None, Some(explicit), Some(disable)).await;
    let guard = guard.expect("explicitly disabled loop guard");
    let config = guard.lock().expect("loop guard lock").config().clone();
    assert!(!config.enabled);
    assert_eq!(config.thresholds[&kind].stop_at, 8);
}
