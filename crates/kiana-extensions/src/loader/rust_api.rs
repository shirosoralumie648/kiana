use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;
use kiana_agent_core::ThinkingLevel;
use kiana_ai::types::{JsonValue, Model, UserContent};
use kiana_config::settings::Settings;
use kiana_core::event_bus::{EventBus, Unsubscribe};
use kiana_core::exec::{ExecOptions as CoreExecOptions, exec_command};
use kiana_core::mcp_servers::{McpServerConfig, RegisteredMcpServer};
use kiana_core::slash_commands::SlashCommandInfo;
use kiana_core::source_info::{
    SourceInfo, SyntheticSourceInfoOptions, create_synthetic_source_info,
    get_synthetic_path_source, is_synthetic_path,
};
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::events::{ExtensionEventKind, ExtensionHandler};
use kiana_ext_api::tool_types::ToolDefinition;
#[cfg(feature = "tui")]
use kiana_ext_api::tool_types::ToolRendererResolver;
#[cfg(feature = "tui")]
use kiana_ext_api::types::{EntryRenderer, MessageRenderer};
use kiana_ext_api::types::{
    Extension, ExtensionApi, ExtensionVirtualModel, FlagType, FlagValue, MarkdownTransformer,
    ProviderRegistration, RegisterCommandOptions, RegisterFlagOptions, RegisterShortcutOptions,
    SendMessageOptions,
};

use super::api_entry::ApiEntry;
use super::api_events::{ApiEventBus, HANDLER_REMOVERS};
use super::loader_messages::{SET_MODEL_NOT_INITIALIZED_MESSAGE, lock};
use super::runtime_state::runtime_actions;

// ===========================================================================
// Rust 定义的扩展：kiana-ext-api 的 `ExtensionApi` 实现
// ===========================================================================

/// 传给 Rust `ExtensionFactory` 的 API。所有方法走 [`ApiEntry`] 的同一套事务语义。
pub(super) struct LoaderExtensionApi {
    entry: Rc<ApiEntry>,
    entry_id: u64,
}

impl LoaderExtensionApi {
    pub(super) fn new(entry: Rc<ApiEntry>, entry_id: u64) -> Self {
        Self { entry, entry_id }
    }
}

impl ExtensionApi for LoaderExtensionApi {
    fn runtime_lifetime(&self) -> tokio_util::sync::CancellationToken {
        self.entry.shared.lifetime.child_token()
    }

    fn on(&self, kind: ExtensionEventKind, handler: ExtensionHandler) -> Unsubscribe {
        self.entry.ensure_active();
        let event = kind.as_str().to_string();
        let id = self.entry.add_js_handler(&event, handler, None);
        // 退订闭包必须 `Send + Sync`（`kiana_core::event_bus::Unsubscribe`），因此只能捕获
        // id；真正的删除动作放在线程本地表里（本 crate 跑在主线程 LocalSet 上）。
        let weak = Rc::downgrade(&self.entry);
        HANDLER_REMOVERS.with(|removers| {
            removers.borrow_mut().insert(
                id,
                Box::new(move || {
                    if let Some(entry) = weak.upgrade() {
                        entry.remove_js_handler(id);
                    }
                }),
            );
        });
        Box::new(move || {
            HANDLER_REMOVERS.with(|removers| {
                if let Some(remove) = removers.borrow_mut().remove(&id) {
                    remove();
                }
            });
        })
    }

    fn register_tool(&self, tool: ToolDefinition) {
        if let Err(message) = self.entry.register_tool_checked(tool) {
            panic!("{message}");
        }
    }

    fn register_command(&self, name: &str, options: RegisterCommandOptions) {
        if let Err(message) = self.entry.register_command_checked(
            name,
            options.description,
            #[cfg(feature = "tui")]
            options.get_argument_completions,
            options.handler,
        ) {
            panic!("{message}");
        }
    }

    fn register_shortcut(&self, shortcut: &str, options: RegisterShortcutOptions) {
        if let Err(message) =
            self.entry
                .register_shortcut_checked(shortcut, options.description, options.handler)
        {
            panic!("{message}");
        }
    }

    fn register_flag(&self, name: &str, options: RegisterFlagOptions) {
        let result = match options {
            RegisterFlagOptions::Boolean {
                description,
                default,
            } => self.entry.register_flag_checked(
                name,
                description,
                FlagType::Boolean,
                default.map(FlagValue::Bool),
            ),
            RegisterFlagOptions::String {
                description,
                default,
            } => self.entry.register_flag_checked(
                name,
                description,
                FlagType::String,
                default.map(FlagValue::Str),
            ),
        };
        if let Err(message) = result {
            panic!("{message}");
        }
    }

    fn get_flag(&self, name: &str) -> Option<FlagValue> {
        match self.entry.get_flag_checked(name) {
            Ok(value) => value,
            Err(message) => panic!("{message}"),
        }
    }

    #[cfg(feature = "tui")]
    fn register_message_renderer(&self, custom_type: &str, renderer: MessageRenderer) {
        if let Err(message) = self
            .entry
            .register_message_renderer_checked(custom_type, renderer)
        {
            panic!("{message}");
        }
    }

    fn register_markdown_transformer(&self, transformer: MarkdownTransformer) {
        if let Err(message) = self
            .entry
            .register_markdown_transformer_checked(transformer)
        {
            panic!("{message}");
        }
    }

    #[cfg(feature = "tui")]
    fn register_entry_renderer(&self, custom_type: &str, renderer: EntryRenderer) {
        if let Err(message) = self
            .entry
            .register_entry_renderer_checked(custom_type, renderer)
        {
            panic!("{message}");
        }
    }

    #[cfg(feature = "tui")]
    fn register_tool_renderer(&self, resolver: ToolRendererResolver) {
        if let Err(message) = self.entry.register_tool_renderer_checked(resolver) {
            panic!("{message}");
        }
    }

    fn send_message(&self, options: SendMessageOptions) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).send_message)(options);
    }

    fn send_user_message(
        &self,
        content: UserContent,
        options: Option<kiana_ext_api::types::SendUserMessageOptions>,
    ) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).send_user_message)(content, options);
    }

    fn append_entry(&self, custom_type: &str, data: Option<JsonValue>) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).append_entry)(custom_type.to_string(), data);
    }

    fn set_session_name(&self, name: &str) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).set_session_name)(name.to_string());
    }

    fn get_session_name(&self) -> Option<String> {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_session_name)()
    }

    fn set_label(&self, entry_id: &str, label: Option<&str>) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).set_label)(
            entry_id.to_string(),
            label.map(str::to_string),
        );
    }

    fn exec<'a>(
        &'a self,
        command: &'a str,
        args: &'a [String],
        options: Option<kiana_ext_api::tool_result::ExecOptions>,
    ) -> LocalBoxFuture<'a, kiana_ext_api::tool_result::ExecResult> {
        let entry = Rc::clone(&self.entry);
        Box::pin(async move {
            entry.ensure_active();
            let cwd = options
                .as_ref()
                .and_then(|options| options.cwd.clone())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from(&entry.cwd));
            let core_options = options.as_ref().map(|options| CoreExecOptions {
                signal: options.signal.clone(),
                // TS 的 `setTimeout` 对小数毫秒也生效（0.5ms → 下一个定时器轮次）；
                // `exec_command` 只接受整毫秒，向上取整并至少 1ms（与 JS 宿主路径一致）。
                timeout: options
                    .timeout
                    .filter(|timeout| *timeout > 0.0 && timeout.is_finite())
                    .map(|timeout| (timeout.ceil() as u64).max(1)),
                cwd: options.cwd.clone().map(std::path::PathBuf::from),
            });
            // TS 的 `execCommand` 是异步的（spawn + Promise）：不得阻塞 LocalSet/事件循环。
            // `kiana_core::exec_command` 是同步的（签名冻结），放到阻塞线程池执行。
            let command = command.to_string();
            let args = args.to_vec();
            let result = match tokio::task::spawn_blocking(move || {
                exec_command(&command, &args, &cwd, core_options.as_ref())
            })
            .await
            {
                Ok(result) => result,
                Err(_) => kiana_core::exec::ExecResult {
                    stdout: String::new(),
                    stderr: "exec task failed".to_string(),
                    code: 1,
                    killed: false,
                },
            };
            kiana_ext_api::tool_result::ExecResult {
                stdout: result.stdout,
                stderr: result.stderr,
                code: result.code,
                killed: result.killed,
            }
        })
    }

    fn get_active_tools(&self) -> Vec<String> {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_active_tools)()
    }

    fn get_all_tools(&self) -> Vec<kiana_ext_api::types::ToolInfo> {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_all_tools)()
    }

    fn get_tool_output_schema(&self, tool_name: &str) -> Option<kiana_ai::types::JsonValue> {
        self.entry.ensure_active();
        super::runtime_state::runtime_tool_output_schema(&self.entry.shared, tool_name.to_owned())
    }

    fn get_settings(&self) -> Settings {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_settings)()
    }

    fn set_active_tools(&self, tool_names: Vec<String>) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).set_active_tools)(tool_names);
    }

    fn get_commands(&self) -> Vec<SlashCommandInfo> {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_commands)()
    }

    fn set_model(&self, model: Model) -> LocalBoxFuture<'static, bool> {
        if let Err(message) = self.entry.check_active() {
            return Box::pin(async move { panic!("{message}") });
        }
        if lock(&self.entry.shared.actions).is_none() {
            return Box::pin(async { panic!("{SET_MODEL_NOT_INITIALIZED_MESSAGE}") });
        }
        (runtime_actions(&self.entry.shared).set_model)(model)
    }

    fn get_thinking_level(&self) -> ThinkingLevel {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).get_thinking_level)()
    }

    fn set_thinking_level(&self, level: ThinkingLevel) {
        self.entry.ensure_active();
        (runtime_actions(&self.entry.shared).set_thinking_level)(level);
    }

    fn register_provider(&self, registration: ProviderRegistration) {
        if let Err(message) = self.entry.register_provider_checked(registration) {
            panic!("{message}");
        }
    }

    fn unregister_provider(&self, name: &str) {
        if let Err(message) = self.entry.unregister_provider_checked(name) {
            panic!("{message}");
        }
    }

    fn register_mcp_server(&self, name: &str, config: McpServerConfig) {
        if let Err(message) = self.entry.register_mcp_server_typed(name, config) {
            panic!("{message}");
        }
    }

    fn unregister_mcp_server(&self, name: &str) {
        if let Err(message) = self.entry.unregister_mcp_server_checked(name) {
            panic!("{message}");
        }
    }

    fn get_mcp_servers(&self) -> Vec<RegisteredMcpServer> {
        match self.entry.get_mcp_servers_checked() {
            Ok(servers) => servers,
            Err(message) => panic!("{message}"),
        }
    }

    fn register_virtual_model(&self, model: ExtensionVirtualModel) {
        if let Err(message) = self.entry.register_virtual_model_checked(model) {
            panic!("{message}");
        }
    }

    fn unregister_virtual_model(&self, provider: &str, id: &str) {
        if let Err(message) = self.entry.unregister_virtual_model_checked(provider, id) {
            panic!("{message}");
        }
    }

    fn events(&self) -> Arc<dyn EventBus> {
        Arc::new(ApiEventBus {
            entry_id: self.entry_id,
        })
    }
}

// ===========================================================================
// `createExtension`
// ===========================================================================

/// Node `path.dirname`（POSIX 语义）：`"my-ext"` → `"."`，`"/a/b"` → `"/a"`，
/// `"/"` → `"/"`，`""` → `"."`。
fn js_dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        // `""` → `"."`；`"/"`、`"///"` → `"/"`。
        return if path.is_empty() {
            ".".to_string()
        } else {
            "/".to_string()
        };
    }
    match std::path::Path::new(trimmed).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_string_lossy().into_owned(),
        _ => ".".to_string(),
    }
}

/// 建一个空集合的 `Extension`。
///
/// `source` 取 `getSyntheticPathSource(extensionPath) ?? "local"`；合成路径的 `baseDir` 为
/// `None`，否则是 `path.dirname(resolvedPath)`。`createSyntheticSourceInfo` 补齐
/// `scope: "temporary"`、`origin: "top-level"`。
///
/// TS: `loader.ts#createExtension`。
pub fn create_extension(extension_path: &str, resolved_path: &str) -> Extension {
    let source = get_synthetic_path_source(extension_path).unwrap_or_else(|| "local".to_string());
    let base_dir = if is_synthetic_path(extension_path) {
        None
    } else {
        // `path.dirname(resolvedPath)`：裸相对名（`my-ext`）的父目录是 `"."`，不是 `""`。
        Some(js_dirname(resolved_path))
    };
    let source_info: SourceInfo = create_synthetic_source_info(
        extension_path,
        SyntheticSourceInfoOptions {
            source,
            scope: None,
            origin: None,
            base_dir,
        },
    );

    Extension {
        path: extension_path.to_string(),
        resolved_path: resolved_path.to_string(),
        hidden: None,
        replaceable: None,
        source_info,
        handlers: IndexMap::new(),
        tools: IndexMap::new(),
        #[cfg(feature = "tui")]
        message_renderers: IndexMap::new(),
        #[cfg(feature = "tui")]
        tool_renderers: None,
        markdown_transformer: None,
        #[cfg(feature = "tui")]
        entry_renderers: Some(IndexMap::new()),
        commands: IndexMap::new(),
        flags: IndexMap::new(),
        shortcuts: IndexMap::new(),
    }
}
