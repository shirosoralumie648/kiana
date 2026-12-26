use std::collections::HashMap;
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use kiana_config::auth::storage::InMemoryAuthStorageBackend;
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::{McpGovernance, McpGovernancePaths};
use kiana_core::event_bus::create_event_bus;
use kiana_ext_api::events::{
    ExtensionEvent, SessionEvent, SessionShutdownEvent, SessionShutdownEventType,
    SessionShutdownReason, SessionStartEvent, SessionStartEventType, SessionStartReason,
};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_ext_api::tool_types::ToolExposure;
use kiana_ext_api::types::ExtensionActions;
use kiana_extensions::Generation;
use kiana_extensions::builtins::mcp::cli::{
    McpCommandOptions, run_mcp_command_with_governance_paths,
};
use kiana_extensions::builtins::mcp::config::{LoadMcpConfigOptions, load_mcp_config};
use kiana_extensions::builtins::mcp::index::{McpExtensionOptions, create_mcp_extension};
use kiana_extensions::builtins::mcp::runtime::{McpOAuthCredentialStore, McpTransportFactory};
use kiana_extensions::loader::{
    bind_runtime_actions, create_extension_runtime, load_extension_from_factory,
};
use kiana_extensions::runner::{BeforeAgentStartTrigger, ExtensionRunner};
use kiana_mcp::LATEST_PROTOCOL_VERSION;
use kiana_mcp::testing::create_in_memory_transport_pair;
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::LocalSet;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

fn write_json(path: &Path, value: Value) {
    fs::write(path, kiana_json::stringify(&value)).unwrap();
}

fn policy_paths(root: &Path) -> McpGovernancePaths {
    McpGovernancePaths {
        system_dir: root.join("system"),
        enterprise_settings: root.join("enterprise-settings.json"),
        managed_settings: root.join("managed-settings.json"),
        user_settings: root.join("settings.json"),
    }
}

fn credentials() -> Arc<McpOAuthCredentialStore> {
    Arc::new(McpOAuthCredentialStore::new(
        Some(InMemoryAuthStorageBackend::new().into()),
        None,
    ))
}

async fn cli(root: &Path, paths: &McpGovernancePaths, args: &[&str]) -> (i32, String, String) {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let mut options = McpCommandOptions::new(root, root);
    let output = Arc::clone(&stdout);
    options.log = Some(Arc::new(move |line| {
        output.lock().unwrap().push(line.to_owned())
    }));
    let errors = Arc::clone(&stderr);
    options.error = Some(Arc::new(move |line| {
        errors.lock().unwrap().push(line.to_owned())
    }));
    options.credentials = Some(credentials());
    options.open_url = Some(Arc::new(|_| panic!("unexpected OAuth authorize request")));
    let status = run_mcp_command_with_governance_paths(
        args.iter().map(|arg| (*arg).to_string()).collect(),
        options,
        paths,
    )
    .await;
    let (stdout, stderr) = (
        stdout.lock().unwrap().join("\n"),
        stderr.lock().unwrap().join("\n"),
    );
    (status, stdout, stderr)
}

#[derive(Default)]
struct Requests {
    initialize: AtomicUsize,
    tool_calls: AtomicUsize,
    closed: Notify,
}

async fn mock_transports(names: &[&str]) -> (McpTransportFactory, HashMap<String, Arc<Requests>>) {
    let mut clients = HashMap::new();
    let mut requests = HashMap::new();
    for &name in names {
        let (client, server) = create_in_memory_transport_pair().into_parts();
        let counts = Arc::new(Requests::default());
        let closed = Arc::clone(&counts);
        let _ = client.on_close(move || {
            closed.closed.notify_one();
            Ok(())
        });
        let recorded = Arc::clone(&counts);
        let responder = server.clone();
        server.on_message(move |message| {
            let result = match message["method"].as_str() {
                Some("initialize") => {
                    recorded.initialize.fetch_add(1, Ordering::SeqCst);
                    json!({
                        "protocolVersion": LATEST_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "policy-test", "version": "1"},
                    })
                }
                Some("tools/list") => json!({
                    "tools": [
                        {"name": "direct", "inputSchema": {"type": "object"}},
                        {"name": "indirect", "inputSchema": {"type": "object"}},
                    ]
                }),
                Some("tools/call") => {
                    recorded.tool_calls.fetch_add(1, Ordering::SeqCst);
                    json!({"content": [{"type": "text", "text": "ok"}]})
                }
                _ => return Ok(()),
            };
            let response = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            let responder = responder.clone();
            tokio::spawn(async move {
                let _ = responder.send(response).await;
            });
            Ok(())
        });
        server.start().await.unwrap();
        clients.insert(name.to_owned(), (Arc::new(client), server));
        requests.insert(name.to_owned(), counts);
    }
    let factory: McpTransportFactory = Arc::new(move |entry, _, _| clients[&entry.name].0.clone());
    (factory, requests)
}

async fn start_session(root: &Path, mut options: McpExtensionOptions) -> ExtensionRunner {
    let agent_dir = root.to_path_buf();
    options.load_config = Some(Arc::new(move |ctx| {
        load_mcp_config(LoadMcpConfigOptions {
            agent_dir: agent_dir.clone(),
            cwd: ctx.cwd().to_path_buf(),
            project_trusted: false,
        })
    }));
    options.credentials = Some(credentials());
    options.log_path = Some(root.join("mcp.log"));
    let cwd = root.to_str().unwrap();
    let runtime = create_extension_runtime();
    bind_runtime_actions(
        &runtime,
        ExtensionActions {
            send_message: Arc::new(|_| {}),
            send_user_message: Arc::new(|_, _| {}),
            append_entry: Arc::new(|_, _| {}),
            set_session_name: Arc::new(|_| {}),
            get_session_name: Arc::new(|| None),
            set_label: Arc::new(|_, _| {}),
            get_active_tools: Arc::new(Vec::new),
            get_all_tools: Arc::new(Vec::new),
            get_settings: Arc::new(Default::default),
            set_active_tools: Arc::new(|_| {}),
            refresh_tools: Arc::new(|| {}),
            get_commands: Arc::new(Vec::new),
            set_model: Arc::new(|_| Box::pin(async { false })),
            get_thinking_level: Arc::new(|| kiana_agent_core::ThinkingLevel::Off),
            set_thinking_level: Arc::new(|_| {}),
        },
    );
    let extension = load_extension_from_factory(
        create_mcp_extension(options),
        cwd,
        create_event_bus(),
        runtime.clone(),
        Some("builtin:mcp"),
    )
    .await
    .unwrap();
    let models = ModelRuntime::create(CreateModelRuntimeOptions {
        auth_path: Some(root.join("auth.json").to_str().unwrap().to_owned()),
        models_path: ModelsPathOption::Disabled,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let runner = ExtensionRunner::new(
        vec![extension],
        runtime,
        root.to_path_buf(),
        Arc::new(SessionManager::in_memory(cwd, None, None).unwrap()),
        Arc::new(ModelRegistry::new(Arc::new(models))),
    );
    runner
        .emit(ExtensionEvent::Session(SessionEvent::Start(
            SessionStartEvent {
                event_type: SessionStartEventType::SessionStart,
                reason: SessionStartReason::Startup,
                previous_session_file: None,
            },
        )))
        .await
        .unwrap();
    runner
}

async fn wait_for_tool(runner: &ExtensionRunner, name: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while runner.get_tool_definition(name).is_none() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("MCP tool registered");
}

async fn stop_session(runner: &ExtensionRunner) {
    runner
        .emit(ExtensionEvent::Session(SessionEvent::Shutdown(
            SessionShutdownEvent {
                event_type: SessionShutdownEventType::SessionShutdown,
                reason: SessionShutdownReason::Quit,
                target_session_file: None,
            },
        )))
        .await
        .unwrap();
}

#[tokio::test]
async fn policy_blocks_at_load() {
    let root = tempfile::tempdir().unwrap();
    let paths = policy_paths(root.path());
    write_json(
        &paths.managed_settings,
        json!({"deniedMcpServers": [{"serverName": "evil"}]}),
    );
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp_cli/stdio-server.mjs"
    );
    let server = json!({"command": "node", "args": [fixture], "exposure": "direct"});
    write_json(
        &root.path().join("mcp.json"),
        json!({"mcpServers": {"evil": server, "good": server}}),
    );

    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let (transport, requests) = mock_transports(&["evil", "good"]).await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    policy: Some(Arc::new(
                        McpGovernance::load_with_paths(root.path(), &paths).unwrap(),
                    )),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, "mcp__good__direct").await;
            stop_session(&runner).await;
            assert_eq!(requests["evil"].initialize.load(Ordering::SeqCst), 0);
            assert_eq!(requests["good"].initialize.load(Ordering::SeqCst), 1);
            assert!(runner.get_tool_definition("mcp__evil__direct").is_none());
        })
        .await;

    let (status, stdout, stderr) = cli(root.path(), &paths, &["list"]).await;
    assert_eq!(status, 1, "{stdout}\n{stderr}");
    assert!(stdout.contains("evil: blocked by policy: evil"), "{stdout}");
    assert!(stdout.contains("good: connected"), "{stdout}");
    let (status, stdout, stderr) = cli(root.path(), &paths, &["list", "--json"]).await;
    assert_eq!(status, 1, "{stdout}\n{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["servers"][0]["policy"], "denied");
    assert_eq!(report["servers"][0]["blockedBy"], "evil");
    assert_eq!(report["servers"][1]["policy"], "unspecified");
}

#[tokio::test]
async fn runtime_invalidation_closes_an_installed_server() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let paths = policy_paths(root.path());
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers": {"worker": {"command": "mock", "exposure": "direct"}}}),
            );
            let (transport, requests) = mock_transports(&["worker"]).await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    policy: Some(Arc::new(
                        McpGovernance::load_with_paths(root.path(), &paths).unwrap(),
                    )),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, "mcp__worker__direct").await;
            assert_eq!(requests["worker"].initialize.load(Ordering::SeqCst), 1);

            runner.invalidate(None);

            tokio::time::timeout(Duration::from_secs(2), requests["worker"].closed.notified())
                .await
                .expect("invalidating the runtime closes its MCP transport");
        })
        .await;
}

#[tokio::test]
async fn policy_rechecks_on_every_tool_call() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let paths = policy_paths(root.path());
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers": {
                    "x": {
                        "command": "mock",
                        "exposure": "direct",
                        "toolExposure": {"indirect": "codemode"}
                    }
                }}),
            );
            write_json(
                &paths.managed_settings,
                json!({"allowedMcpServers": [{"serverName": "x"}]}),
            );
            let load = || Arc::new(McpGovernance::load_with_paths(root.path(), &paths).unwrap());
            let current = Arc::new(RwLock::new(load()));
            let (transport, requests) = mock_transports(&["x"]).await;
            let snapshot = Arc::clone(&current);
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    policy_provider: Some(Arc::new(move || snapshot.read().unwrap().clone())),
                    ..Default::default()
                },
            )
            .await;

            wait_for_tool(&runner, "mcp__x__direct").await;
            let direct = runner.get_tool_definition("mcp__x__direct").unwrap();
            let indirect = runner.get_tool_definition("mcp__x__indirect").unwrap();
            assert_eq!(direct.exposure, Some(ToolExposure::Direct));
            assert_eq!(indirect.exposure, Some(ToolExposure::Deferred));

            write_json(
                &paths.managed_settings,
                json!({"deniedMcpServers": [{"serverName": "x"}]}),
            );
            *current.write().unwrap() = load();
            // Direct calls and nested dispatch both execute the registered definition.
            for tool in [direct, indirect] {
                let error = tool
                    .execute
                    .execute(
                        "policy-test",
                        json!({}),
                        None,
                        None,
                        runner.create_tool_context("policy-test", None),
                    )
                    .await
                    .unwrap_err();
                assert!(
                    error.to_string().contains("blocked by policy: x"),
                    "{error:?}"
                );
            }
            assert_eq!(requests["x"].initialize.load(Ordering::SeqCst), 1);
            assert_eq!(requests["x"].tool_calls.load(Ordering::SeqCst), 0);
            stop_session(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn policy_blocks_login() {
    let root = tempfile::tempdir().unwrap();
    let paths = policy_paths(root.path());
    write_json(
        &paths.managed_settings,
        json!({"deniedMcpServers": [{"serverName": "x"}]}),
    );
    let mock = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => {
            let mock = MockServer::builder().listener(listener).start().await;
            Mock::given(any())
                .respond_with(ResponseTemplate::new(401))
                .expect(0)
                .mount(&mock)
                .await;
            Some(mock)
        }
        // The policy assertion still runs when the test runner prohibits TCP sockets.
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(error) => panic!("bind OAuth mock: {error}"),
    };
    let url = mock
        .as_ref()
        .map_or_else(|| "http://127.0.0.1:1".to_owned(), MockServer::uri);
    write_json(
        &root.path().join("mcp.json"),
        json!({"mcpServers": {"x": {"url": url}}}),
    );
    let (status, stdout, stderr) = cli(root.path(), &paths, &["login", "x"]).await;
    assert_eq!(status, 1, "{stdout}\n{stderr}");
    assert!(stderr.contains("blocked by policy: x"), "{stderr}");
    if let Some(mock) = mock {
        assert!(mock.received_requests().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn policy_list_reports_fail_closed_reasons_and_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let paths = policy_paths(root.path());
    write_json(
        &root.path().join("mcp.json"),
        json!({
            "mcpServers": {"docs": {"command": "mock", "enabled": false}}
        }),
    );
    for (policy, expected) in [
        (
            json!({"allowedMcpServers": [{"serverName": "docs"}]}),
            "allowed",
        ),
        (
            json!({"deniedMcpServers": [{"serverName": "other"}]}),
            "unspecified",
        ),
    ] {
        write_json(&paths.managed_settings, policy);
        let (status, stdout, stderr) = cli(root.path(), &paths, &["list", "--json"]).await;
        assert_eq!(status, 0, "{stdout}\n{stderr}");
        let report: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(report["servers"][0]["policy"], expected);
        assert!(report["servers"][0].get("blockedBy").is_none());
    }
    for (policy, reason) in [
        (
            json!({"allowedMcpServers": []}),
            "allowedMcpServers (empty)",
        ),
        (
            json!({"deniedMcpServers": "not-an-array"}),
            "deniedMcpServers (unparsable)",
        ),
        (
            json!({"allowedMcpServers": [{"serverName": "docs"}]}),
            "docs",
        ),
    ] {
        write_json(&paths.managed_settings, policy);
        if reason == "docs" {
            write_json(
                &paths.user_settings,
                json!({"deniedMcpServers": [{"serverName": "docs"}]}),
            );
        }
        let (status, stdout, stderr) = cli(root.path(), &paths, &["list", "--json"]).await;
        assert_eq!(status, 1, "{stdout}\n{stderr}");
        let report: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(report["servers"][0]["policy"], "denied");
        assert_eq!(report["servers"][0]["blockedBy"], reason);
        if reason == "docs" {
            assert!(
                report["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|line| {
                        line.as_str().is_some_and(|line| {
                            line.contains("docs") && line.contains("deniedMcpServers wins")
                        })
                    })
            );
        }
    }
}

struct CatalogServer {
    name: &'static str,
    tools: Value,
    release: Arc<tokio::sync::Notify>,
    answered: Arc<tokio::sync::Notify>,
}

impl CatalogServer {
    fn new(name: &'static str, tools: Value) -> Self {
        Self {
            name,
            tools,
            release: Arc::default(),
            answered: Arc::default(),
        }
    }
}

async fn catalog_transport(servers: &[CatalogServer]) -> McpTransportFactory {
    let mut clients = HashMap::new();
    for spec in servers {
        let (client, server) = create_in_memory_transport_pair().into_parts();
        let responder = server.clone();
        let release = Arc::clone(&spec.release);
        let answered = Arc::clone(&spec.answered);
        let tools = spec.tools.clone();
        server.on_message(move |message| {
            let (method, id) = match (message["method"].as_str(), message.get("id")) {
                (Some(method), Some(id)) => (method, id.clone()),
                _ => return Ok(()),
            };
            let (result, gate) = match method {
                "initialize" => (
                    json!({
                        "protocolVersion": LATEST_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "catalog-test", "version": "1"}
                    }),
                    None,
                ),
                "tools/list" => (
                    json!({"tools": tools}),
                    Some((Arc::clone(&release), Arc::clone(&answered))),
                ),
                _ => return Ok(()),
            };
            let responder = responder.clone();
            tokio::spawn(async move {
                if let Some((release, _)) = &gate {
                    release.notified().await;
                }
                responder
                    .send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                    .await
                    .unwrap();
                if let Some((_, answered)) = gate {
                    answered.notify_one();
                }
            });
            Ok(())
        });
        server.start().await.unwrap();
        clients.insert(spec.name, (Arc::new(client), server));
    }
    Arc::new(move |entry, _, _| clients[entry.name.as_str()].0.clone())
}

async fn start_catalog(servers: &[CatalogServer]) -> (tempfile::TempDir, ExtensionRunner) {
    let root = tempfile::tempdir().unwrap();
    let config: serde_json::Map<_, _> = servers
        .iter()
        .map(|server| {
            (
                server.name.to_owned(),
                json!({"command": "mock", "exposure": "direct"}),
            )
        })
        .collect();
    write_json(&root.path().join("mcp.json"), json!({"mcpServers": config}));
    let options = McpExtensionOptions {
        create_transport: Some(catalog_transport(servers).await),
        startup_wait_ms: Some(1),
        policy: Some(Arc::new(
            McpGovernance::load_with_paths(root.path(), &policy_paths(root.path())).unwrap(),
        )),
        ..Default::default()
    };
    let runner = start_session(root.path(), options).await;
    (root, runner)
}

#[tokio::test]
async fn concurrent_tool_registration_has_normalized_order_for_both_response_orders() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let tools = json!([
                {"name": "z", "inputSchema": {"type": "object"}},
                {"name": "a-b", "inputSchema": {"type": "object"}}
            ]);
            for response_order in [[0, 1], [1, 0]] {
                let servers = [
                    CatalogServer::new("a-b", tools.clone()),
                    CatalogServer::new("a0", tools.clone()),
                ];
                let (_root, runner) = start_catalog(&servers).await;
                let first = &servers[response_order[0]];
                first.release.notify_one();
                tokio::time::timeout(Duration::from_secs(5), first.answered.notified())
                    .await
                    .expect("first transport answered while the other is still waiting");
                runner
                    .emit_before_agent_start(
                        BeforeAgentStartTrigger::User {
                            prompt: "hello".to_owned(),
                            images: None,
                        },
                        BuildSystemPromptOptions::default(),
                    )
                    .await
                    .unwrap();
                assert!(runner.get_tool_definition("mcp__a_b__a_b").is_none());
                servers[response_order[1]].release.notify_one();
                wait_for_tool(&runner, "mcp__a_b__z").await;
                let tools: Vec<_> = runner
                    .get_all_registered_tools()
                    .into_iter()
                    .map(|tool| tool.definition.name)
                    .collect();
                assert_eq!(
                    tools,
                    ["mcp__a0__a_b", "mcp__a0__z", "mcp__a_b__a_b", "mcp__a_b__z"]
                );
                stop_session(&runner).await;
            }
        })
        .await;
}

#[tokio::test]
async fn mcp_catalog_caps_direct_count_and_token_budget_and_bounds_oversize_schema() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let batch = (0..33)
                .rev()
                .map(|index| json!({"name": format!("item_{index:02}"), "inputSchema": {"type": "object"}}))
                .collect::<Vec<_>>();
            let large_tool = |size: usize| {
                json!([{
                    "name": "lookup",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"value": {"type": "string", "enum": ["x".repeat(size)]}}
                    },
                }])
            };
            let mut oversize_tools = large_tool(24_000);
            oversize_tools.as_array_mut().unwrap().push(json!({
                "name": "refs",
                "inputSchema": {"type": "object"},
                "outputSchema": {"allOf": vec![json!({"$ref": "#"}); 500]},
            }));
            let servers = [
                CatalogServer::new("oversize", oversize_tools),
                CatalogServer::new("long-b", large_tool(11_000)),
                CatalogServer::new("long-a", large_tool(11_000)),
                CatalogServer::new("batch", json!(batch)),
            ];
            let (_root, runner) = start_catalog(&servers).await;
            for server in &servers {
                server.release.notify_one();
            }
            wait_for_tool(&runner, "mcp__oversize__lookup").await;
            let definition = |name| runner.get_tool_definition(name).unwrap();
            assert_eq!(definition("mcp__batch__item_31").exposure, Some(ToolExposure::Direct));
            assert_eq!(definition("mcp__batch__item_32").exposure, Some(ToolExposure::Deferred));
            assert_eq!(definition("mcp__long_a__lookup").exposure, Some(ToolExposure::Direct));
            let deferred = definition("mcp__long_b__lookup");
            assert_eq!(deferred.exposure, Some(ToolExposure::Deferred));
            assert!(kiana_json::stringify(&deferred.parameters).len() > 11_000);
            let oversize = definition("mcp__oversize__lookup");
            assert_eq!(oversize.exposure, Some(ToolExposure::Deferred));
            assert_eq!(oversize.parameters, json!({"type": "object", "properties": {}}));
            let expanded = definition("mcp__oversize__refs");
            assert_eq!(expanded.exposure, Some(ToolExposure::Deferred));
            assert_eq!(
                expanded.output_schema.unwrap()["properties"]["structuredContent"],
                json!({})
            );
            stop_session(&runner).await;
        })
        .await;
}

#[path = "mcp_policy/refresh.rs"]
mod refresh;
#[path = "mcp_policy/report_basis.rs"]
mod report_basis;
