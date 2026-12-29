//! 在常规会话工具就绪前发现 MCP 权限工具。后续调用通过绑定的宿主执行，发现与授权分开。

use kiana_ai::types::Model;
use kiana_config::trust::project_trust::AppMode;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventKind, ExtensionHandler, SessionEvent, SessionShutdownEvent,
    SessionShutdownEventType, SessionShutdownReason, SessionStartEvent, SessionStartEventType,
    SessionStartReason,
};
use kiana_ext_api::types::{ExtensionMode, InlineExtension};
use kiana_server::mcp_permission::{
    McpPermissionHandler, McpPermissionHost, McpResultBlock, McpToolLookup,
};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use std::cell::Cell;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// 工厂持有会话强引用。审批处理器只保留弱引用，避免和会话形成循环。
pub(super) type McpPermissionSession = Arc<Mutex<Option<Arc<AgentSession>>>>;

struct SessionMcpPermissionHost(Weak<AgentSession>);

impl McpPermissionHost for SessionMcpPermissionHost {
    fn resolve_tool_kind(&self, name: &str) -> McpToolLookup {
        let Some(session) = self.0.upgrade() else {
            return McpToolLookup::NotFound {
                available_mcp_tools: Vec::new(),
            };
        };
        if session.get_tool_definition(name).is_some() {
            return if kiana_core::mcp_servers::is_mcp_tool_name(name) {
                McpToolLookup::FoundMcp
            } else {
                McpToolLookup::FoundNonMcp
            };
        }
        McpToolLookup::NotFound {
            available_mcp_tools: session.list_mcp_tool_names(),
        }
    }

    fn execute_mcp_tool(
        &self,
        name: String,
        args: serde_json::Value,
        cancel: tokio_util::sync::CancellationToken,
    ) -> kiana_ext_api::BoxFuture<'_, Result<Vec<McpResultBlock>, String>> {
        Box::pin(async move {
            let session = self.0.upgrade().ok_or("MCP session ended")?;
            let result = session
                .execute_tool_for_host(&name, args, Some(cancel))
                .await
                .map_err(|error| error.to_string())?;
            if result.is_error == Some(true) {
                return Err("MCP permission tool returned an error".into());
            }
            // The model-facing content contains a source banner. Permission parsing
            // needs the script-facing MCP blocks and must fail closed if absent.
            result
                .structured_content
                .as_ref()
                .and_then(|value| value.get("content"))
                .ok_or_else(|| "MCP permission tool returned no content".to_string())
                .and_then(|value| {
                    serde_json::from_value::<Vec<McpResultBlock>>(value.clone())
                        .map_err(|error| error.to_string())
                })
        })
    }
}

/// 让内置 MCP 在打印层绑定前完成启动校验，同一扩展实例只处理一次启动事件。
pub(super) fn prepare_mcp_extension(extensions: &mut [InlineExtension]) {
    for extension in extensions {
        if let InlineExtension::Named { name, factory, .. } = extension
            && name == "mcp"
        {
            let original = Arc::clone(factory);
            #[allow(clippy::arc_with_non_send_sync)]
            let wrapped: kiana_ext_api::ExtensionFactory =
                Arc::new(move |api| original(Arc::new(EarlyMcpExtensionApi(api))));
            *factory = wrapped;
            break;
        }
    }
}

async fn discover_mcp_permission_tool(
    session: &AgentSession,
    event: Option<SessionStartEvent>,
    app_mode: AppMode,
) {
    let runner = session.extension_runner();
    let Some((start, command)) = runner.with_extensions(|extensions| {
        let mcp = extensions
            .iter()
            .find(|extension| extension.path == "builtin:mcp")?;
        let ExtensionHandler::Standard(start) = mcp.handlers.get("session_start")?.first()? else {
            return None;
        };
        Some((
            Arc::clone(start),
            Arc::clone(&mcp.commands.get("mcp")?.handler),
        ))
    }) else {
        return;
    };
    let mode = if app_mode == AppMode::Json {
        ExtensionMode::Json
    } else {
        ExtensionMode::Print
    };
    runner.set_ui_context(None, mode);
    let start_event = event.unwrap_or(SessionStartEvent {
        event_type: SessionStartEventType::SessionStart,
        reason: SessionStartReason::Startup,
        previous_session_file: None,
    });
    let event = ExtensionEvent::Session(SessionEvent::Start(start_event));
    if start(event, runner.create_context()).await.is_ok() {
        // 无 UI 的 /mcp 状态命令等待所有已启动的连接，包括间接暴露的工具。
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            command(String::new(), runner.create_command_context()),
        )
        .await;
    }
}

struct EarlyMcpExtensionApi(Arc<dyn kiana_ext_api::ExtensionApi>);

macro_rules! forward_mcp_extension_api {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        $(
            fn $name(&self, $($arg: $ty),*) $(-> $ret)? {
                self.0.$name($($arg),*)
            }
        )*
    };
}

impl kiana_ext_api::ExtensionApi for EarlyMcpExtensionApi {
    fn on(
        &self,
        kind: ExtensionEventKind,
        handler: ExtensionHandler,
    ) -> kiana_core::event_bus::Unsubscribe {
        let handler = match (kind, handler) {
            (ExtensionEventKind::SessionStart, ExtensionHandler::Standard(start)) => {
                let started = Cell::new(false);
                #[allow(clippy::arc_with_non_send_sync)]
                let start: kiana_ext_api::events::ExtensionHandlerFn =
                    Arc::new(move |event, ctx| {
                        if started.replace(true) {
                            Box::pin(async { Ok(None) })
                        } else {
                            start(event, ctx)
                        }
                    });
                ExtensionHandler::Standard(start)
            }
            (_, handler) => handler,
        };
        self.0.on(kind, handler)
    }

    fn exec<'a>(
        &'a self,
        command: &'a str,
        args: &'a [String],
        options: Option<kiana_ext_api::ExecOptions>,
    ) -> kiana_ext_api::LocalBoxFuture<'a, kiana_ext_api::ExecResult> {
        self.0.exec(command, args, options)
    }

    forward_mcp_extension_api! {
        fn register_tool(tool: kiana_ext_api::tool_types::ToolDefinition);
        fn register_command(name: &str, options: kiana_ext_api::types::RegisterCommandOptions);
        fn register_shortcut(shortcut: &str, options: kiana_ext_api::types::RegisterShortcutOptions);
        fn register_flag(name: &str, options: kiana_ext_api::types::RegisterFlagOptions);
        fn get_flag(name: &str) -> Option<kiana_ext_api::types::FlagValue>;
        fn register_message_renderer(custom_type: &str, renderer: kiana_ext_api::MessageRenderer);
        fn register_markdown_transformer(transformer: kiana_ext_api::MarkdownTransformer);
        fn register_entry_renderer(custom_type: &str, renderer: kiana_ext_api::EntryRenderer);
        fn register_tool_renderer(resolver: kiana_ext_api::ToolRendererResolver);
        fn send_message(options: kiana_ext_api::types::SendMessageOptions);
        fn send_user_message(content: kiana_ai::types::UserContent, options: Option<kiana_ext_api::types::SendUserMessageOptions>);
        fn append_entry(custom_type: &str, data: Option<serde_json::Value>);
        fn set_session_name(name: &str);
        fn get_session_name() -> Option<String>;
        fn set_label(entry_id: &str, label: Option<&str>);
        fn get_active_tools() -> Vec<String>;
        fn get_all_tools() -> Vec<kiana_ext_api::ToolInfo>;
        fn get_settings() -> kiana_config::settings::Settings;
        fn set_active_tools(tool_names: Vec<String>);
        fn get_commands() -> Vec<kiana_core::slash_commands::SlashCommandInfo>;
        fn set_model(model: Model) -> kiana_ext_api::LocalBoxFuture<'static, bool>;
        fn get_thinking_level() -> kiana_agent_core::ThinkingLevel;
        fn set_thinking_level(level: kiana_agent_core::ThinkingLevel);
        fn register_provider(registration: kiana_ext_api::types::ProviderRegistration);
        fn unregister_provider(name: &str);
        fn register_mcp_server(name: &str, config: kiana_core::mcp_servers::McpServerConfig);
        fn unregister_mcp_server(name: &str);
        fn get_mcp_servers() -> Vec<kiana_core::mcp_servers::RegisteredMcpServer>;
        fn register_virtual_model(definition: kiana_ext_api::ExtensionVirtualModel);
        fn unregister_virtual_model(provider: &str, id: &str);
        fn events() -> Arc<dyn kiana_core::event_bus::EventBus>;
    }
}

pub(super) async fn attach_mcp_permission_tool(
    name: &str,
    owner: McpPermissionSession,
    session: &AgentSession,
    session_start_event: Option<SessionStartEvent>,
    app_mode: AppMode,
) -> Result<(), AgentSessionRuntimeError> {
    let session = Arc::new(session.clone());
    let handler = McpPermissionHandler::new(
        name,
        Arc::new(SessionMcpPermissionHost(Arc::downgrade(&session))),
    );
    discover_mcp_permission_tool(&session, session_start_event, app_mode).await;
    if let Err(error) = handler.validate_tool_target() {
        let message = error.to_string();
        // MCP 连接可能仍在派发工具通知。先关连接，再使扩展上下文失效。
        kiana_extensions::runner::emit_session_shutdown_event(
            &session.extension_runner(),
            SessionShutdownEvent {
                event_type: SessionShutdownEventType::SessionShutdown,
                reason: SessionShutdownReason::Quit,
                target_session_file: None,
            },
        )
        .await;
        session.dispose();
        return Err(AgentSessionRuntimeError::Other(
            message
                .strip_prefix("Error: ")
                .unwrap_or(&message)
                .to_owned(),
        ));
    }
    // 每次替换会话都经此工厂。打印层只有在提供 stdio handler 时才覆盖。
    session.set_external_permission_handler(Some(Arc::new(handler)));
    *owner.lock().unwrap_or_else(|error| error.into_inner()) = Some(session);
    Ok(())
}
