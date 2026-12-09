use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_core::mcp_servers::{McpServerConfig, RegisteredMcpServer, mcp_namespace};
use kiana_ext_api::ExtensionCapability;
use kiana_ext_api::types::{ExtensionVirtualModel, ProviderRegistration};
use kiana_session_core::virtual_models::{
    ModelRouteRequest, RouteFuture, VirtualModelDefinition, VirtualModelRouteError,
};

use super::api_entry::ApiEntry;
use super::handler_state::{clear_provider_action_error, take_provider_action_error};
use super::loader_messages::NOT_INITIALIZED_MESSAGE;
use super::runtime_state::runtime_create_context;
use crate::runner::mcp_registration::prepare_mcp_server;

impl ApiEntry {
    // ---- provider / MCP / virtual model ----------------------------------

    pub(super) fn register_provider_checked(
        &self,
        registration: ProviderRegistration,
    ) -> Result<(), String> {
        self.check_capability(ExtensionCapability::ProviderRegister)?;
        clear_provider_action_error();
        match registration {
            ProviderRegistration::Config { name, config } => {
                if let Some(policy) = self.js_capabilities() {
                    policy.check_provider_config(&config)?;
                }
                let runtime = Arc::clone(&self.runtime);
                let path = self.path();
                self.apply_runtime_change(move || {
                    (runtime.register_provider)(name, config, Some(path));
                });
            }
            ProviderRegistration::Native(provider) => {
                let runtime = Arc::clone(&self.runtime);
                let path = self.path();
                self.apply_runtime_change(move || {
                    (runtime.register_native_provider)(provider, Some(path));
                });
            }
        }
        // bindCore 之后的即时动作失败要像 TS 一样同步抛出（见 [`PROVIDER_ACTION_ERROR`]）。
        match take_provider_action_error() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }

    pub(super) fn unregister_provider_checked(&self, name: &str) -> Result<(), String> {
        self.check_capability(ExtensionCapability::ProviderRegister)?;
        let runtime = Arc::clone(&self.runtime);
        let name = name.to_string();
        let path = self.path();
        clear_provider_action_error();
        self.apply_runtime_change(move || {
            (runtime.unregister_provider)(name, Some(path));
        });
        match take_provider_action_error() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }

    pub(super) fn register_mcp_server_typed(
        &self,
        name: &str,
        config: McpServerConfig,
    ) -> Result<(), String> {
        self.check_capability(ExtensionCapability::McpRegister)?;
        let path = self.path();
        let registry = &self.runtime.mcp_servers;
        if let Some(owner) = registry.get(name).map(|server| server.extension_path)
            && owner != path
        {
            return Err(format!(
                "MCP server \"{name}\" is already registered by extension \"{owner}\""
            ));
        }
        let namespace = mcp_namespace(name);
        if let Some(clash) = registry
            .list()
            .into_iter()
            .find(|server| server.name != name && mcp_namespace(&server.name) == namespace)
        {
            return Err(format!(
                "MCP server \"{name}\" conflicts with registered server \"{}\"",
                clash.name
            ));
        }
        let server = RegisteredMcpServer {
            name: name.to_string(),
            config,
            extension_path: path,
        };
        let runtime = Arc::clone(&self.runtime);
        self.apply_runtime_change(move || runtime.mcp_servers.register(server));
        Ok(())
    }

    pub(super) fn register_mcp_server_raw(
        &self,
        name: &str,
        config: &JsonValue,
    ) -> Result<(), String> {
        self.check_capability(ExtensionCapability::McpRegister)?;
        let path = self.path();
        let server = prepare_mcp_server(&self.runtime.mcp_servers, &path, name, config)
            .map_err(|error| error.to_string())?;
        if let Some(policy) = self.js_capabilities() {
            match &server.config {
                McpServerConfig::Stdio(stdio) => {
                    self.check_capability(ExtensionCapability::ShellExec)?;
                    policy.check_config_values(stdio.env.iter().flat_map(|env| env.values()))?;
                }
                McpServerConfig::Http(http) => {
                    policy.check_network_url(&http.url)?;
                    policy.check_config_values(
                        http.headers.iter().flat_map(|headers| headers.values()),
                    )?;
                    if http.auth.is_some() || http.oauth.is_some() {
                        self.check_capability(ExtensionCapability::EnvRead)?;
                    }
                }
            }
        }
        let runtime = Arc::clone(&self.runtime);
        self.apply_runtime_change(move || runtime.mcp_servers.register(server));
        Ok(())
    }

    pub(super) fn unregister_mcp_server_checked(&self, name: &str) -> Result<(), String> {
        self.check_capability(ExtensionCapability::McpRegister)?;
        let runtime = Arc::clone(&self.runtime);
        let name = name.to_string();
        let path = self.path();
        self.apply_runtime_change(move || runtime.mcp_servers.unregister(&name, &path));
        Ok(())
    }

    pub(super) fn get_mcp_servers_checked(&self) -> Result<Vec<RegisteredMcpServer>, String> {
        self.check_capability(ExtensionCapability::EnvRead)?;
        self.check_capability(ExtensionCapability::McpRegister)?;
        Ok(self.runtime.mcp_servers.list())
    }

    pub(super) fn register_virtual_model_checked(
        &self,
        model: ExtensionVirtualModel,
    ) -> Result<(), String> {
        self.check_capability(ExtensionCapability::ProviderRegister)?;
        let shared = Arc::clone(&self.shared);
        let route = Arc::clone(&model.route);
        let definition = VirtualModelDefinition {
            provider: model.provider,
            id: model.id,
            name: model.name,
            thinking_levels: model.thinking_levels,
            context_window: model.context_window,
            max_tokens: model.max_tokens,
            input: model.input,
            route: Some(Arc::new(move |request: ModelRouteRequest| {
                let Some(context) = runtime_create_context(&shared) else {
                    return Box::pin(async {
                        Err(VirtualModelRouteError::new(NOT_INITIALIZED_MESSAGE))
                    }) as RouteFuture;
                };
                route(request, context)
            })),
        };
        let runtime = Arc::clone(&self.runtime);
        let path = self.path();
        clear_provider_action_error();
        self.apply_runtime_change(move || {
            (runtime.register_virtual_model)(definition, Some(path));
        });
        match take_provider_action_error() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }

    pub(super) fn unregister_virtual_model_checked(
        &self,
        provider: &str,
        id: &str,
    ) -> Result<(), String> {
        self.check_capability(ExtensionCapability::ProviderRegister)?;
        let runtime = Arc::clone(&self.runtime);
        let provider = provider.to_string();
        let id = id.to_string();
        clear_provider_action_error();
        self.apply_runtime_change(move || {
            (runtime.unregister_virtual_model)(provider, id);
        });
        match take_provider_action_error() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }
}
