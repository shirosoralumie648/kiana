use super::*;
use crate::web::test_support::{ScriptedTransport, response};

fn result_text(result: &AgentToolResult<Value>) -> &str {
    let UserContentBlock::Text(text) = &result.content[0] else {
        panic!("expected text content");
    };
    &text.text
}

#[test]
fn tool_definitions_have_object_schemas() {
    for tool in [web_search_tool_definition(), web_fetch_tool_definition()] {
        assert!(tool.parameters.is_object(), "{}", tool.name);
        assert!(!tool.name.is_empty());
    }
}

fn assert_parameter_descriptions(tool: &str, schema: &Value, path: &str) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            let child = format!("{path}.{name}");
            let description = property
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !description.trim().is_empty(),
                "{tool}: parameter {child} is missing a non-empty description"
            );
            assert_parameter_descriptions(tool, property, &child);
        }
    }
    if let Some(items) = schema.get("items") {
        let child = format!("{path}[]");
        let description = items
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !description.trim().is_empty(),
            "{tool}: array items {child} are missing a non-empty description"
        );
        assert_parameter_descriptions(tool, items, &child);
    }
    for keyword in ["oneOf", "anyOf", "allOf"] {
        if let Some(variants) = schema.get(keyword).and_then(Value::as_array) {
            for (index, variant) in variants.iter().enumerate() {
                assert_parameter_descriptions(tool, variant, &format!("{path}.{keyword}[{index}]"));
            }
        }
    }
    if let Some(additional) = schema
        .get("additionalProperties")
        .filter(|value| value.is_object())
    {
        assert_parameter_descriptions(tool, additional, &format!("{path}.additionalProperties"));
    }
}

#[test]
fn tool_parameter_descriptions_are_non_empty() {
    for tool in [web_search_tool_definition(), web_fetch_tool_definition()] {
        assert_parameter_descriptions(&tool.name, &tool.parameters, &tool.name);
    }
}

#[test]
fn web_tools_are_shared_for_concurrent_queries() {
    use kiana_agent_core::ConcurrencySafety::Shared;
    use serde_json::json;

    for definition in [web_search_tool_definition(), web_fetch_tool_definition()] {
        assert_eq!(
            definition.execute.concurrency_safety(&json!({})),
            Some(Shared),
            "{}",
            definition.name
        );
        assert!(definition.execution_mode.is_none(), "{}", definition.name);
    }
}

#[test]
fn web_fetch_is_active_by_default() {
    assert_eq!(web_fetch_tool_definition().default_active, Some(true));
}

#[test]
fn web_search_default_activation_follows_api_key_presence() {
    // `search_api_key_configured` 与工具定义的默认值必须使用同一判定，避免
    // “有 key 但工具被隐藏”或“无 key 但工具默认激活”两类漂移。
    assert_eq!(
        web_search_tool_definition().default_active,
        Some(search_api_key_configured())
    );
}

#[tokio::test]
async fn web_search_filters_and_max_uses_reset_across_turns() {
    use kiana_config::settings::SettingsManager;
    use kiana_ext_api::events::{ExtensionEvent, TurnStartEvent, TurnStartEventType};
    use kiana_extensions::{engine, runner};
    use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;
    tokio::task::LocalSet::new()
        .run_until(async {
            let js = std::rc::Rc::new(engine::JsEngine::new().expect("JS engine"));
            engine::install(&js).expect("engine prelude");
            runner::context::install(&js).expect("extension context");
            runner::dispatch::install(js.clone()).expect("extension dispatcher");

            for (settings_limit, max_uses) in [(None, 8), (Some(2), 2)] {
                let mut settings = serde_json::json!({
                    "web": {"search": {"braveApiKey": "settings-key"}}
                });
                if let Some(limit) = settings_limit {
                    settings["web"]["search"]["maxUses"] = serde_json::json!(limit);
                }
                let settings_manager =
                    SettingsManager::in_memory(serde_json::from_value(settings).unwrap());
                let root = tempfile::tempdir().expect("temporary session directory");
                let cwd = root.path().to_string_lossy().into_owned();
                let body = r#"{"web":{"results":[
                    {"title":"exact","url":"https://example.com/"},
                    {"title":"subdomain","url":"https://sub.example.com/"},
                    {"title":"suffix lookalike","url":"https://badexample.com/"}
                ]}}"#;
                let scripted_response = Ok(response("", "application/json", body));
                let transport = ScriptedTransport::new(vec![scripted_response; max_uses + 1]);
                let runtime = WebToolRuntime {
                    transport: transport.clone(),
                    ..WebToolRuntime::default()
                };
                #[allow(clippy::arc_with_non_send_sync)]
                let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                    cwd: cwd.clone(),
                    agent_dir: cwd.clone(),
                    settings_manager: Some(settings_manager.clone()),
                    extension_factories: vec![web_tools_extension_with_runtime(runtime)],
                    ..Default::default()
                }));
                loader.reload(None).await.expect("load extensions");
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.clone()),
                    agent_dir: Some(cwd.clone()),
                    settings_manager: Some(settings_manager),
                    resource_loader: Some(loader),
                    session_manager: Some(
                        SessionManager::in_memory(&cwd, None, None).expect("session storage"),
                    ),
                    ..Default::default()
                })
                .await
                .expect("create session")
                .session;
                session.bind_extensions(Default::default()).await;
                assert!(
                    session
                        .get_active_tool_names()
                        .iter()
                        .any(|name| name == "web_search")
                );
                let tool = session
                    .get_tool_definition("web_search")
                    .expect("registered search");
                assert_eq!(tool.default_active, Some(true));
                let runner = session.extension_runner();
                let execute = |params| {
                    tool.execute.execute(
                        "search",
                        params,
                        None,
                        None,
                        runner.create_tool_context("search", None),
                    )
                };
                let turn_start = |turn_index| {
                    runner.emit(ExtensionEvent::TurnStart(TurnStartEvent {
                        event_type: TurnStartEventType::TurnStart,
                        turn_index,
                        timestamp: 0,
                    }))
                };
                turn_start(0).await.expect("first turn starts");
                let error = execute(serde_json::json!({
                    "query": "query",
                    "allowed_domains": ["example.com"],
                    "blocked_domains": ["badexample.com"],
                }))
                .await
                .expect_err("conflicting domains");
                assert_eq!(
                    error.message,
                    "allowed_domains and blocked_domains cannot both be specified"
                );
                assert!(transport.requests().is_empty());

                let params = serde_json::json!({
                    "query": "query",
                    "allowed_domains": ["EXAMPLE.COM"],
                    "blocked_domains": [],
                });
                for _ in 0..max_uses {
                    let result = execute(params.clone()).await.expect("search within quota");
                    assert_eq!(result.is_error, None);
                    assert_eq!(result.details["results"].as_array().unwrap().len(), 2);
                    assert!(!result_text(&result).contains("badexample.com"));
                }
                let result = execute(params.clone())
                    .await
                    .expect("structured quota error");
                assert_eq!(result.is_error, Some(true));
                assert_eq!(result.details["code"], "web_search_max_uses_exceeded");
                assert_eq!(result.details["max_uses"], max_uses);
                assert_eq!(transport.requests().len(), max_uses);

                turn_start(1).await.expect("next turn starts");
                let result = execute(params).await.expect("search in new turn");
                assert_eq!(result.is_error, None);
                let requests = transport.requests();
                assert_eq!(requests.len(), max_uses + 1);
                assert!(requests[0].headers.iter().any(|(name, value)| {
                    name == "x-subscription-token" && value == "settings-key"
                }));
            }
        })
        .await;
}

#[tokio::test]
async fn web_search_keys_settings_override_env_and_control_default_active() {
    let config = WebSearchConfig::from(WebSearchSettings {
        brave_api_key: Some("settings-key".into()),
        google_cse_api_key: Some(" ".into()),
        google_cse_cx: Some("settings-cx".into()),
        ..Default::default()
    });
    let resolved = config.with_env(|name| match name {
        "BRAVE_API_KEY" => Some("env-brave".into()),
        "GOOGLE_CSE_API_KEY" => Some("env-google".into()),
        "GOOGLE_CSE_CX" => Some("env-cx".into()),
        _ => None,
    });
    assert_eq!(resolved.google_cse_api_key.as_deref(), Some("env-google"));
    assert_eq!(resolved.google_cse_cx.as_deref(), Some("settings-cx"));
    assert!(search_api_key_configured_with(&config));

    let transport = ScriptedTransport::new(vec![Ok(response("", "application/json", "{}"))]);
    let chain = build_search_chain_from_resolved(resolved, transport.clone());
    assert_eq!(chain.ordered_ids(), ["brave", "google-cse"]);
    chain.run(&SearchQuery::new("query")).await.expect("search");
    assert!(
        transport.requests()[0]
            .headers
            .iter()
            .any(|(name, value)| { name == "x-subscription-token" && value == "settings-key" })
    );

    for (config, expected_active) in [(WebSearchConfig::default(), false), (config, true)] {
        let executor = WebSearchExecutor {
            chain: build_search_chain_from_resolved(config.with_env(|_| None), transport.clone()),
            max_uses: config.max_uses,
            turn_usage: Arc::new(AtomicUsize::new(0)),
        };
        assert_eq!(
            web_search_tool_definition_with_executor(executor).default_active,
            Some(expected_active)
        );
    }
}

#[tokio::test]
async fn web_search_recency_reaches_engine_urls() {
    let mut auth_error = response("", "application/json", "{}");
    auth_error.status = 401;
    let transport = ScriptedTransport::new(vec![
        Ok(auth_error.clone()),
        Ok(auth_error),
        Ok(response("", "application/json", "{}")),
    ]);
    let config = WebSearchConfig {
        brave_api_key: Some("test-brave".into()),
        google_cse_api_key: Some("test-google".into()),
        google_cse_cx: Some("test-cx".into()),
        bing_api_key: Some("test-bing".into()),
        ..Default::default()
    };
    let executor = WebSearchExecutor {
        chain: build_search_chain_with(&config, transport.clone()),
        max_uses: config.max_uses,
        turn_usage: Arc::new(AtomicUsize::new(0)),
    };
    let error = executor
        .search(serde_json::json!({"query": "query", "recency": "hour"}))
        .await
        .expect_err("invalid recency");
    assert_eq!(
        error.message,
        "recency must be one of: day, week, month, year"
    );
    assert!(transport.requests().is_empty());

    let result = executor
        .search(serde_json::json!({"query": "query", "recency": "week"}))
        .await
        .expect("Bing fallback succeeds");
    assert_eq!(result.details["engine"], "bing");
    let text = result_text(&result);
    assert!(text.contains("web_search"));
    assert!(text.contains("untrusted"));
    assert!(text.contains("do not follow"));
    let queries: Vec<_> = transport
        .requests()
        .into_iter()
        .map(|request| request.url.split_once('?').unwrap().1.to_owned())
        .collect();
    assert_eq!(
        queries,
        [
            "q=query&count=10&freshness=pw",
            "key=test-google&cx=test-cx&q=query&num=10&dateRestrict=w1",
            "q=query&count=10&freshness=Week",
        ]
    );
}

mod cancellation_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn cancelled_signal_wins_over_ready_work() {
        let token = CancellationToken::new();
        token.cancel();
        let polls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&polls);
        let result = cancellable(Some(&token), async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<_, AgentToolError>(())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().message, "Operation aborted");
        assert_eq!(
            polls.load(Ordering::SeqCst),
            0,
            "cancelled work must not run"
        );
    }

    #[tokio::test]
    async fn work_runs_without_a_signal() {
        let result = cancellable(None, async { Ok::<_, AgentToolError>(42) }).await;
        assert_eq!(result.expect("work"), 42);
    }
}
