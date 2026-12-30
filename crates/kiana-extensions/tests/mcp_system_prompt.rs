use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::{IndexMap, indexmap};
use kiana_ai::types::UserContent;
use kiana_config::auth::storage::InMemoryAuthStorageBackend;
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_core::event_bus::create_event_bus;
use kiana_core::mcp_servers::validate_mcp_server_config;
use kiana_ext_api::events::{
    BeforeAgentStartEvent, BeforeAgentStartEventResult, BeforeAgentStartUserEvent, ExtensionEvent,
    ExtensionEventResult, ExtensionHandler, SessionEvent, SessionShutdownEvent,
    SessionShutdownEventType, SessionShutdownReason, SessionStartEvent, SessionStartEventType,
    SessionStartReason,
};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_ext_api::tool_types::ToolExposure;
use kiana_ext_api::types::{ExtensionActions, ExtensionMode};
use kiana_extensions::Generation;
use kiana_extensions::builtins::mcp::config::{LoadedMcpConfig, McpServerEntry};
use kiana_extensions::builtins::mcp::index::{
    MCP_SERVERS_SECTION, McpExtensionOptions, create_mcp_extension,
};
use kiana_extensions::builtins::mcp::runtime::McpOAuthCredentialStore;
use kiana_extensions::loader::{
    bind_runtime_actions, create_extension_runtime, load_extension_from_factory,
};
use kiana_extensions::runner::{
    BeforeAgentStartCombinedResult, BeforeAgentStartTrigger, ExtensionRunner,
    normalize_build_system_prompt_options,
};
use kiana_mcp::LATEST_PROTOCOL_VERSION;
use kiana_mcp::testing::{InMemoryTransport, create_in_memory_transport_pair};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::task::LocalSet;

fn entry(name: &str, config: Value) -> McpServerEntry {
    McpServerEntry {
        name: name.to_owned(),
        config: validate_mcp_server_config(name, &config).unwrap(),
        source: "test".to_owned(),
        scope: None,
        override_: None,
    }
}

fn lookup_tool() -> Value {
    json!({"name": "lookup", "inputSchema": {"type": "object"}})
}

fn tool(name: &str, description: &str) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object"},
    })
}

/// 可控的内存 MCP 服务器：可指定 instructions、工具列表与 initialize 的释放门。
struct MockServer {
    entry: McpServerEntry,
    instructions: Option<String>,
    tools: Vec<Value>,
    gate: Option<Arc<Notify>>,
}

impl MockServer {
    fn new(entry: McpServerEntry) -> Self {
        Self {
            entry,
            instructions: None,
            tools: vec![lookup_tool()],
            gate: None,
        }
    }

    fn instructions(mut self, text: &str) -> Self {
        self.instructions = Some(text.to_owned());
        self
    }

    fn tools(mut self, tools: Vec<Value>) -> Self {
        self.tools = tools;
        self
    }

    fn gate(mut self, gate: Arc<Notify>) -> Self {
        self.gate = Some(gate);
        self
    }
}

/// 测试里修改服务器工具列表或断开连接用的句柄。
struct MockHandle {
    server: InMemoryTransport,
    tools: Arc<Mutex<Vec<Value>>>,
}

impl MockHandle {
    async fn set_tools(&self, tools: Vec<Value>) {
        *self.tools.lock().unwrap() = tools;
        self.server
            .send(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}))
            .await
            .unwrap();
    }

    async fn disconnect(&self) {
        self.server.close().await.unwrap();
    }
}

async fn start_mcp(root: &Path, servers: Vec<McpServerEntry>) -> ExtensionRunner {
    start_mcp_in_mode(root, servers, ExtensionMode::Tui).await.0
}

async fn start_mcp_in_mode(
    root: &Path,
    servers: Vec<McpServerEntry>,
    mode: ExtensionMode,
) -> (ExtensionRunner, HashMap<String, Arc<MockHandle>>) {
    let mocks = servers
        .into_iter()
        .map(|entry| {
            let mut server = MockServer::new(entry);
            if server.entry.name == "search" {
                server = server.instructions("Use search first.\nSecond line");
            }
            server
        })
        .collect();
    start_mcp_servers(root, mocks, mode, None).await
}

async fn start_mcp_servers(
    root: &Path,
    servers: Vec<MockServer>,
    mode: ExtensionMode,
    startup_wait_ms: Option<u64>,
) -> (ExtensionRunner, HashMap<String, Arc<MockHandle>>) {
    let mut transports = HashMap::new();
    let mut handles = HashMap::new();
    let entries: Vec<McpServerEntry> = servers.iter().map(|server| server.entry.clone()).collect();
    for spec in servers {
        let (client, server) = create_in_memory_transport_pair().into_parts();
        let responder = server.clone();
        let offered = Arc::new(Mutex::new(spec.tools));
        let offered_responder = Arc::clone(&offered);
        let instructions = spec.instructions;
        let gate = spec.gate;
        server.on_message(move |message| {
            let gate = (message["method"] == "initialize")
                .then(|| gate.clone())
                .flatten();
            let result = match message["method"].as_str() {
                Some("initialize") => {
                    let mut result = json!({
                        "protocolVersion": LATEST_PROTOCOL_VERSION,
                        "capabilities": {"tools": {"listChanged": true}},
                        "serverInfo": {"name": "test", "version": "1"},
                    });
                    if let Some(instructions) = instructions.as_deref() {
                        result["instructions"] = json!(instructions);
                    }
                    result
                }
                Some("tools/list") => {
                    json!({"tools": offered_responder.lock().unwrap().clone()})
                }
                _ => return Ok(()),
            };
            let response = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            let responder = responder.clone();
            tokio::spawn(async move {
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                let _ = responder.send(response).await;
            });
            Ok(())
        });
        server.start().await.unwrap();
        let name = spec.entry.name;
        handles.insert(
            name.clone(),
            Arc::new(MockHandle {
                server: server.clone(),
                tools: offered,
            }),
        );
        transports.insert(name, (Arc::new(client), server));
    }

    let factory = create_mcp_extension(McpExtensionOptions {
        load_config: Some(Arc::new(move |_| LoadedMcpConfig {
            servers: entries.clone(),
            auto_enable_codemode: None,
            errors: Vec::new(),
            project_config: None,
        })),
        create_transport: Some(Arc::new(move |entry, _, _| {
            transports[&entry.name].0.clone()
        })),
        credentials: Some(Arc::new(McpOAuthCredentialStore::new(
            Some(InMemoryAuthStorageBackend::new().into()),
            None,
        ))),
        log_path: Some(root.join("mcp.log")),
        startup_wait_ms,
        ..Default::default()
    });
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
        factory,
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
    runner.set_ui_context(None, mode);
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
    (runner, handles)
}

async fn stop_mcp(runner: &ExtensionRunner) {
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

async fn emit_sections(
    runner: &ExtensionRunner,
    options: BuildSystemPromptOptions,
) -> IndexMap<String, String> {
    let result = emit_start(runner, options).await;
    assert!(result.messages.is_empty());
    result.system_prompt_options.sections
}

async fn emit_start(
    runner: &ExtensionRunner,
    options: BuildSystemPromptOptions,
) -> BeforeAgentStartCombinedResult {
    let result = runner
        .emit_before_agent_start(
            BeforeAgentStartTrigger::User {
                prompt: "hello".to_owned(),
                images: None,
            },
            options,
        )
        .await
        .unwrap();
    assert!(result.system_prompt_options.force_system_prompt.is_none());
    result
}

fn message_texts(result: &BeforeAgentStartCombinedResult) -> Vec<String> {
    result
        .messages
        .iter()
        .map(|message| match &message.content {
            UserContent::Text(text) => text.clone(),
            _ => panic!("expected text message content"),
        })
        .collect()
}

async fn wait_for_tool(runner: &ExtensionRunner, name: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while runner.get_tool_definition(name).is_none() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{name} registered"));
}

async fn wait_for_hidden(runner: &ExtensionRunner, name: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !runner
            .get_tool_definition(name)
            .is_some_and(|definition| definition.exposure == Some(ToolExposure::Hidden))
        {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{name} retired"));
}

fn prompt_options(root: &Path) -> BuildSystemPromptOptions {
    BuildSystemPromptOptions {
        cwd: root.to_str().unwrap().to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn mcp_servers_section_wired() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let search_gate = Arc::new(Notify::new());
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry(
                        "search",
                        json!({"command": "mock", "exposure": "codemode"}),
                    ))
                    .instructions("Use search first.\nSecond line")
                    .gate(Arc::clone(&search_gate)),
                    MockServer::new(entry(
                        "docs",
                        json!({"command": "mock", "exposure": "codemode", "description": "Browse docs."}),
                    )),
                    MockServer::new(entry(
                        "direct",
                        json!({"command": "mock", "exposure": "direct"}),
                    )),
                ],
                ExtensionMode::Tui,
                None,
            )
            .await;

            let options = prompt_options(root.path());
            let first = emit_sections(&runner, options.clone()).await;
            let first_text = &first[MCP_SERVERS_SECTION];
            assert!(!first_text.contains("mcp__search__lookup"));
            assert!(first_text.contains("mcp__docs__lookup"));

            search_gate.notify_one();
            wait_for_tool(&runner, "mcp__search__lookup").await;
            let update = emit_start(&runner, options.clone()).await;
            assert_eq!(update.messages.len(), 1);
            assert_eq!(update.messages[0].custom_type, "mcp-instructions");
            assert!(!update.messages[0].display);
            let texts = message_texts(&update);
            assert!(
                texts[0].contains("Use search first.\nSecond line"),
                "{}",
                texts[0]
            );
            assert!(texts[0].contains("mcp__search is now connected"));
            assert!(!texts[0].contains("mcp__docs is now connected"));
            let updated_text = update.system_prompt_options.sections[MCP_SERVERS_SECTION].clone();
            assert_ne!(first_text, &updated_text);
            let second = emit_sections(&runner, options).await;
            assert_eq!(update.system_prompt_options.sections, second);
            assert_eq!(second.len(), 1);
            let text = &second[MCP_SERVERS_SECTION];
            assert_eq!(
                Sha256::digest(text.as_bytes()),
                Sha256::digest(updated_text.as_bytes())
            );
            assert_eq!(
                text.lines().skip(1).collect::<Vec<_>>(),
                [
                    "- mcp__docs (codemode): Browse docs.",
                    "  - mcp__docs__lookup",
                    "- mcp__search (codemode): Use search first.",
                    "  - mcp__search__lookup",
                ]
            );
            insta::assert_snapshot!("mcp_servers_section_wired", text);
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn print_first_request_lists_tools_and_instructions() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let tools = (0..6)
                .map(|index| tool(&format!("action_{index}"), "Run one archive action."))
                .collect();
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry("docs", json!({"command": "mock"})))
                        .instructions("Read docs before answering.")
                        .tools(tools),
                ],
                ExtensionMode::Print,
                None,
            )
            .await;

            let options = prompt_options(root.path());
            let first = emit_start(&runner, options.clone()).await;
            let text = &first.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(text.encode_utf16().count() <= 4096);
            for index in 0..6 {
                let name = format!("mcp__docs__action_{index}");
                assert!(text.contains(&name), "missing {name} in {text}");
            }
            assert!(text.contains("mcp__docs__action_0: Run one archive action."));
            assert_eq!(first.messages.len(), 1);
            assert_eq!(first.messages[0].custom_type, "mcp-instructions");
            let texts = message_texts(&first);
            assert!(texts[0].contains("Read docs before answering."));

            let second = emit_start(&runner, options).await;
            assert!(second.messages.is_empty());
            assert_eq!(
                first.system_prompt_options.sections,
                second.system_prompt_options.sections
            );
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn print_waits_for_a_slow_server() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let gate = Arc::new(Notify::new());
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry("slow", json!({"command": "mock"})))
                        .instructions("Slow server manual.")
                        .gate(Arc::clone(&gate)),
                ],
                ExtensionMode::Print,
                None,
            )
            .await;
            let release = Arc::clone(&gate);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                release.notify_one();
            });

            let first = emit_start(&runner, prompt_options(root.path())).await;
            let text = &first.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(text.contains("mcp__slow__lookup"), "{text}");
            let texts = message_texts(&first);
            assert!(texts[0].contains("Slow server manual."));
            assert!(!texts[0].contains("not connected"));
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn print_reports_a_server_that_never_connects() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let gate = Arc::new(Notify::new());
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry("stuck", json!({"command": "mock"})))
                        .instructions("Stuck server manual.")
                        .gate(Arc::clone(&gate)),
                ],
                ExtensionMode::Print,
                Some(30),
            )
            .await;

            let started = std::time::Instant::now();
            let first = emit_start(&runner, prompt_options(root.path())).await;
            assert!(started.elapsed() < Duration::from_secs(5));
            assert_eq!(first.messages.len(), 1);
            assert_eq!(first.messages[0].custom_type, "mcp-status");
            let texts = message_texts(&first);
            assert!(texts[0].contains("mcp__stuck"));
            assert!(texts[0].contains("not connected"), "{}", texts[0]);
            assert!(texts[0].contains("connecting"), "{}", texts[0]);
            assert!(!texts[0].contains("Stuck server manual."));
            let text = &first.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(text.contains("- mcp__stuck (codemode)"), "{text}");
            assert!(!text.contains("mcp__stuck__lookup"));

            gate.notify_one();
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn instructions_reach_the_model_for_every_exposure_once() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry(
                        "alpha",
                        json!({"command": "mock", "exposure": "codemode"}),
                    ))
                    .instructions("Codemode manual."),
                    MockServer::new(entry(
                        "beta",
                        json!({"command": "mock", "exposure": "direct"}),
                    ))
                    .instructions("Direct manual."),
                    MockServer::new(entry(
                        "gamma",
                        json!({"command": "mock", "exposure": "deferred"}),
                    ))
                    .instructions("Deferred manual."),
                    MockServer::new(entry(
                        "delta",
                        json!({"command": "mock", "exposure": "hidden"}),
                    ))
                    .instructions("Hidden manual."),
                ],
                ExtensionMode::Print,
                None,
            )
            .await;

            let options = prompt_options(root.path());
            let first = emit_start(&runner, options.clone()).await;
            assert_eq!(first.messages.len(), 1);
            assert_eq!(first.messages[0].custom_type, "mcp-instructions");
            let texts = message_texts(&first);
            for manual in [
                "Codemode manual.",
                "Direct manual.",
                "Deferred manual.",
                "Hidden manual.",
            ] {
                assert_eq!(
                    texts[0].matches(manual).count(),
                    1,
                    "{manual}: {}",
                    texts[0]
                );
            }
            let section = &first.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(section.contains("- mcp__alpha (codemode)"));
            assert!(section.contains("  - mcp__alpha__lookup"));
            assert!(section.contains("- mcp__gamma (tool_search)"));
            assert!(section.contains("  - mcp__gamma__lookup"));
            assert!(!section.contains("mcp__beta"));
            assert!(!section.contains("mcp__delta"));

            let second = emit_start(&runner, options).await;
            assert!(second.messages.is_empty());
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn mid_session_connection_and_tool_changes_are_appended() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let gate = Arc::new(Notify::new());
            let (runner, handles) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry("docs", json!({"command": "mock"})))
                        .instructions("Server manual.")
                        .tools(vec![tool("search", "Search the docs.")])
                        .gate(Arc::clone(&gate)),
                ],
                ExtensionMode::Print,
                Some(30),
            )
            .await;
            let handle = Arc::clone(&handles["docs"]);
            let options = prompt_options(root.path());

            let first = emit_start(&runner, options.clone()).await;
            let texts = message_texts(&first);
            assert_eq!(texts.len(), 1);
            assert!(texts[0].contains("not connected"), "{}", texts[0]);

            gate.notify_one();
            wait_for_tool(&runner, "mcp__docs__search").await;
            let connected = emit_start(&runner, options.clone()).await;
            assert_eq!(connected.messages[0].custom_type, "mcp-instructions");
            let texts = message_texts(&connected);
            assert!(texts[0].contains("Server manual."), "{}", texts[0]);
            assert!(texts[0].contains("mcp__docs is now connected"));
            let section = &connected.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(section.contains("mcp__docs__search: Search the docs."));

            handle
                .set_tools(vec![
                    tool("search", "Search the docs."),
                    tool("write", "Write a document."),
                ])
                .await;
            wait_for_tool(&runner, "mcp__docs__write").await;
            let added = emit_start(&runner, options.clone()).await;
            assert_eq!(added.messages.len(), 1);
            assert_eq!(added.messages[0].custom_type, "mcp-status");
            let texts = message_texts(&added);
            assert!(texts[0].contains("tools changed"), "{}", texts[0]);
            assert!(texts[0].contains("added mcp__docs__write"));
            assert!(!texts[0].contains("Server manual."));
            let section = &added.system_prompt_options.sections[MCP_SERVERS_SECTION];
            assert!(section.contains("mcp__docs__write: Write a document."));

            handle
                .set_tools(vec![tool("search", "Search the docs.")])
                .await;
            wait_for_hidden(&runner, "mcp__docs__write").await;
            let removed = emit_start(&runner, options.clone()).await;
            let texts = message_texts(&removed);
            assert_eq!(texts.len(), 1);
            assert!(texts[0].contains("tools changed"), "{}", texts[0]);
            assert!(texts[0].contains("removed mcp__docs__write"));

            handle.disconnect().await;
            let disconnected = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let result = emit_start(&runner, options.clone()).await;
                    if let Some(message) = result.messages.first() {
                        let UserContent::Text(text) = &message.content else {
                            panic!("expected text message content");
                        };
                        if text.contains("disconnected") {
                            break text.clone();
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("disconnect reported");
            assert!(disconnected.contains("mcp__docs"));
            assert!(
                disconnected.contains("no longer available"),
                "{disconnected}"
            );
            let after = emit_start(&runner, options).await;
            assert!(after.messages.is_empty());
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn no_indirect_servers_delete_the_previous_section() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let runner = start_mcp(
                root.path(),
                vec![
                    entry("direct", json!({"command": "mock", "exposure": "direct"})),
                    entry("disabled", json!({"command": "mock", "enabled": false})),
                ],
            )
            .await;
            let options = BuildSystemPromptOptions {
                cwd: root.path().to_str().unwrap().to_owned(),
                sections: Some(indexmap! {
                    MCP_SERVERS_SECTION.to_owned() => "previous MCP section".to_owned(),
                    "other".to_owned() => "keep this section".to_owned(),
                }),
                ..Default::default()
            };
            let ExtensionHandler::Standard(handler) = runner.with_extensions(|extensions| {
                extensions[0].handlers["before_agent_start"][0].clone()
            }) else {
                panic!("expected the native BeforeAgentStart handler");
            };
            let event = ExtensionEvent::BeforeAgentStart(BeforeAgentStartEvent::User(
                BeforeAgentStartUserEvent {
                    event_type: Default::default(),
                    system_prompt: String::new(),
                    system_prompt_options: normalize_build_system_prompt_options(&options),
                    message_type: Default::default(),
                    prompt: "hello".to_owned(),
                    images: None,
                },
            ));
            let Some(ExtensionEventResult::BeforeAgentStart(result)) =
                handler(event, runner.create_context()).await.unwrap()
            else {
                panic!("expected a BeforeAgentStart result");
            };
            assert_eq!(
                result,
                BeforeAgentStartEventResult {
                    system_prompt_sections: Some(
                        indexmap! { MCP_SERVERS_SECTION.to_owned() => None }
                    ),
                    ..Default::default()
                }
            );

            let sections = emit_sections(&runner, options).await;
            assert!(sections.get(MCP_SERVERS_SECTION).is_none());
            assert_eq!(sections["other"], "keep this section");
            stop_mcp(&runner).await;
        })
        .await;
}

#[tokio::test]
async fn servers_section_budget_is_enforced() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let description = "🦀x".repeat(250);
            for name_prefix in ["server", &"long_server_name_".repeat(6)] {
                let root = tempfile::tempdir().unwrap();
                let servers = (0..60)
                    .map(|index| {
                        entry(
                            &format!("{name_prefix}{index:02}"),
                            json!({"command": "mock", "exposure": "codemode", "description": description}),
                        )
                    })
                    .collect();
                let (runner, _) =
                    start_mcp_in_mode(root.path(), servers, ExtensionMode::Print).await;
                let sections = emit_sections(&runner, prompt_options(root.path())).await;
                let text = &sections[MCP_SERVERS_SECTION];
                assert!(text.encode_utf16().count() <= 4096);
                let last_line = text.lines().last().unwrap();
                let listed = text.lines().filter(|line| line.starts_with("- mcp__")).count();
                let tool_lines = text
                    .lines()
                    .filter(|line| line.starts_with("  - mcp__"))
                    .count();
                if name_prefix == "server" {
                    assert!(
                        text.contains("- mcp__server00 (codemode): 🦀x…"),
                        "{text}"
                    );
                    assert_eq!(listed, 60);
                    assert_eq!(tool_lines, 60);
                    for index in 0..60 {
                        assert!(text.contains(&format!("mcp__server{index:02}__lookup")));
                    }
                } else {
                    assert!(last_line.contains('…'), "{last_line}");
                    assert!(listed > 0 && listed < 60);
                    assert_eq!(tool_lines, listed);
                    assert_eq!(
                        last_line,
                        format!("- … {} more servers; find their tools with searchTools()", 60 - listed)
                    );
                }
                stop_mcp(&runner).await;
            }
        })
        .await;
}

#[tokio::test]
async fn sixty_tools_stay_within_budget_and_keep_every_name() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let description = "Find things in the archive. ".repeat(20);
            let tools = (0..60)
                .map(|index| tool(&format!("tool_{index:02}"), &description))
                .collect();
            let (runner, _) = start_mcp_servers(
                root.path(),
                vec![
                    MockServer::new(entry(
                        "big",
                        json!({"command": "mock", "description": "Find things in the archive."}),
                    ))
                    .tools(tools),
                ],
                ExtensionMode::Print,
                None,
            )
            .await;
            let sections = emit_sections(&runner, prompt_options(root.path())).await;
            let text = &sections[MCP_SERVERS_SECTION];
            assert!(
                text.encode_utf16().count() <= 4096,
                "section was {} chars",
                text.encode_utf16().count()
            );
            for index in 0..60 {
                let name = format!("mcp__big__tool_{index:02}");
                assert!(text.contains(&name), "missing {name} in {text}");
            }
            assert!(text.contains("- mcp__big (codemode): Find things in the archive."));
            stop_mcp(&runner).await;
        })
        .await;
}
