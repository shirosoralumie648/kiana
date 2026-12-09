use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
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
use kiana_ext_api::types::ExtensionActions;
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
use kiana_mcp::testing::create_in_memory_transport_pair;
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

async fn start_mcp(root: &Path, servers: Vec<McpServerEntry>) -> ExtensionRunner {
    start_mcp_with_gate(root, servers, None).await
}

async fn start_mcp_with_gate(
    root: &Path,
    servers: Vec<McpServerEntry>,
    search_gate: Option<Arc<Notify>>,
) -> ExtensionRunner {
    let mut transports = HashMap::new();
    for entry in &servers {
        let (client, server) = create_in_memory_transport_pair().into_parts();
        let responder = server.clone();
        let instructions = (entry.name == "search").then_some("Use search first.\nSecond line");
        let search_gate = instructions.and(search_gate.clone());
        server.on_message(move |message| {
            let gate = (message["method"] == "initialize")
                .then(|| search_gate.clone())
                .flatten();
            let result = match message["method"].as_str() {
                Some("initialize") => {
                    let mut result = json!({
                        "protocolVersion": LATEST_PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "test", "version": "1"},
                    });
                    if let Some(instructions) = instructions {
                        result["instructions"] = json!(instructions);
                    }
                    result
                }
                Some("tools/list") => json!({
                    "tools": [{"name": "lookup", "inputSchema": {"type": "object"}}],
                }),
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
        transports.insert(entry.name.clone(), (Arc::new(client), server));
    }

    let factory = create_mcp_extension(McpExtensionOptions {
        load_config: Some(Arc::new(move |_| LoadedMcpConfig {
            servers: servers.clone(),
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

#[tokio::test]
async fn mcp_servers_section_wired() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let gate = Arc::new(Notify::new());
            let runner = start_mcp_with_gate(
                root.path(),
                vec![
                    entry("search", json!({"command": "mock", "exposure": "codemode"})),
                    entry(
                        "docs",
                        json!({"command": "mock", "exposure": "codemode", "description": "Browse docs."}),
                    ),
                    entry("direct", json!({"command": "mock", "exposure": "direct"})),
                ],
                Some(Arc::clone(&gate)),
            )
            .await;

            let options = BuildSystemPromptOptions {
                cwd: root.path().to_str().unwrap().to_owned(),
                ..Default::default()
            };
            let first = emit_sections(&runner, options.clone()).await;
            gate.notify_one();
            tokio::time::timeout(Duration::from_secs(5), async {
                while runner.get_tool_definition("mcp__search__lookup").is_none() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("search MCP server connected and registered its tool");
            let update = emit_start(&runner, options.clone()).await;
            assert_eq!(update.messages.len(), 1);
            assert_eq!(update.messages[0].custom_type, "mcp-instructions");
            assert!(!update.messages[0].display);
            assert!(matches!(
                &update.messages[0].content,
                UserContent::Text(text) if text.contains("Use search first.\nSecond line")
            ));
            assert_eq!(first, update.system_prompt_options.sections);
            let second = emit_sections(&runner, options).await;
            assert_eq!(first, second);
            assert_eq!(first.len(), 1);
            let text = &first[MCP_SERVERS_SECTION];
            assert_eq!(
                Sha256::digest(text.as_bytes()),
                Sha256::digest(second[MCP_SERVERS_SECTION].as_bytes())
            );
            assert_eq!(
                text.lines().skip(1).collect::<Vec<_>>(),
                [
                    "- mcp__docs (codemode): Browse docs.",
                    "- mcp__search (codemode)",
                ]
            );
            insta::assert_snapshot!("mcp_servers_section_wired", text);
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
                let runner = start_mcp(root.path(), servers).await;
                let sections = emit_sections(
                    &runner,
                    BuildSystemPromptOptions {
                        cwd: root.path().to_str().unwrap().to_owned(),
                        ..Default::default()
                    },
                )
                .await;
                let text = &sections[MCP_SERVERS_SECTION];
                assert!(text.encode_utf16().count() <= 4096);
                let last_line = text.lines().last().unwrap();
                assert!(last_line.contains('…'), "{last_line}");
                let listed = text.lines().filter(|line| line.starts_with("- mcp__")).count();
                if name_prefix == "server" {
                    assert!(text.ends_with('…'));
                    assert_eq!(listed, 60);
                } else {
                    assert!(listed > 0 && listed < 60);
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
