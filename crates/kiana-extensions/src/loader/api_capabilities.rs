use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use kiana_config::resolve_config_value::{get_config_value_env_var_names, is_command_config_value};
use kiana_ext_api::events::ExtensionEventKind;
use kiana_ext_api::types::{ProviderConfig, ProviderModelConfig};
use kiana_ext_api::{
    CapabilityCheckedExtensionApi, ExtensionApiError, ExtensionCapabilities, ExtensionCapability,
    ExtensionCapabilityManifest, check_capability,
};
use rquickjs::{Ctx, Exception};

use super::api_entry::ApiEntry;
use super::installation::loader_for_engine;
use super::js_callbacks::engine_for_context;
use super::js_host::JsHostConfig;
use super::rust_api::LoaderExtensionApi;

#[derive(Debug, Clone, Default)]
pub(crate) struct ApiCapabilityPolicy(Arc<JsHostConfig>);

impl ApiCapabilityPolicy {
    pub(crate) fn from_js_host(config: &JsHostConfig) -> Self {
        Self(Arc::new(config.clone()))
    }

    pub(super) fn config(&self) -> &JsHostConfig {
        &self.0
    }

    pub(super) fn check(
        &self,
        capability: ExtensionCapability<'_>,
    ) -> Result<(), ExtensionApiError> {
        if self.0.is_trusted_compatibility() {
            return Ok(());
        }
        check_capability(&self.0.capabilities, capability)
    }

    pub(super) fn check_network_url(&self, address: &str) -> Result<(), String> {
        let url = url::Url::parse(address).map_err(|error| error.to_string())?;
        super::js_host::network::check_url(&self.0.capabilities, false, &url)
            .map_err(|error| error.to_string())
    }

    pub(super) fn check_config_values<'a>(
        &self,
        values: impl IntoIterator<Item = &'a String>,
    ) -> Result<(), String> {
        for value in values {
            if is_command_config_value(value) {
                self.check(ExtensionCapability::ShellExec)
                    .map_err(|error| error.to_string())?;
            }
            if get_config_value_env_var_names(value)
                .iter()
                .any(|key| !self.0.allows_env_key(key))
            {
                return Err(ExtensionApiError::CapabilityDenied {
                    capability: "allowed_env_keys",
                }
                .to_string());
            }
        }
        Ok(())
    }

    pub(super) fn check_provider_config(&self, config: &ProviderConfig) -> Result<(), String> {
        if let Some(url) = &config.base_url {
            self.check_network_url(url)?;
        }
        self.check_config_values(
            config
                .api_key
                .iter()
                .chain(config.headers.iter().flat_map(|h| h.values())),
        )?;
        for model in config.models.iter().flatten() {
            let (url, headers) = match model {
                ProviderModelConfig::Chat(model) => (&model.base_url, &model.headers),
                ProviderModelConfig::Image(model) => (&model.base_url, &model.headers),
                ProviderModelConfig::Classifier(model) => (&model.base_url, &model.headers),
            };
            if let Some(url) = url {
                self.check_network_url(url)?;
            }
            self.check_config_values(headers.iter().flat_map(|h| h.values()))?;
        }
        Ok(())
    }

    pub(super) fn check_event(&self, kind: ExtensionEventKind) -> Result<(), ExtensionApiError> {
        use ExtensionCapability::{
            EnvRead, McpRegister, ProviderIntercept, SessionMutate, ShellExec,
        };
        use ExtensionEventKind::*;

        if self.0.is_trusted_compatibility() {
            return Ok(());
        }
        // JS handlers consume a native session context. Keep the permission
        // mapping aligned with CapabilityCheckedExtensionApi::on.
        match kind {
            ProjectTrust => Err(ExtensionApiError::InvalidSchema {
                message: "project trust is reserved for the host".into(),
            }),
            BeforeProviderRequest
            | BeforeProviderHeaders
            | AfterProviderResponse
            | ProviderStreamEvent => self.check(ProviderIntercept),
            UserBash => self.check(ShellExec),
            McpServersChange => self.check(McpRegister).and_then(|()| self.check(EnvRead)),
            ResourcesDiscover | SessionBeforeSwitch | SessionBeforeFork | SessionBeforeCompact
            | SessionBeforeTree | Context | ContextWithSystem | CacheWarmingDecision
            | BeforeAgentStart | AgentBeforeSettle | TurnEnd | MessageEnd | ToolCall
            | ToolResult | Input => self.check(SessionMutate),
            SessionStart | SessionInfoChanged | SessionCompact | SessionCompactFailed
            | SessionShutdown | SessionTree | AgentStart | AgentEnd | AgentSettled
            | UIPromptStart | UIPromptEnd | TurnStart | MessageStart | MessageUpdate
            | ToolExecutionStart | ToolExecutionUpdate | ToolExecutionEnd | ModelSelect
            | ThinkingLevelSelect => Ok(()),
        }
    }
}

impl JsHostConfig {
    /// Narrow previously approved grants to an extension's declared request.
    ///
    /// This produces a restricted policy, including when starting from the
    /// compatibility configuration. A manifest cannot approve additional grants.
    pub fn restrict_to_manifest(&self, manifest: &ExtensionCapabilityManifest) -> Self {
        let approved = &self.capabilities;
        let requested = &manifest.capabilities;
        let capabilities = ExtensionCapabilities {
            shell_exec: approved.shell_exec && requested.shell_exec,
            fs_read_roots: intersect_roots(&approved.fs_read_roots, &requested.fs_read_roots),
            fs_write_roots: intersect_roots(&approved.fs_write_roots, &requested.fs_write_roots),
            allowed_hosts: requested
                .allowed_hosts
                .iter()
                .filter(|host| {
                    check_capability(approved, ExtensionCapability::NetworkHost(host)).is_ok()
                })
                .cloned()
                .collect(),
            provider_intercept: approved.provider_intercept && requested.provider_intercept,
            provider_register: approved.provider_register && requested.provider_register,
            mcp_register: approved.mcp_register && requested.mcp_register,
            terminal_raw_input: approved.terminal_raw_input && requested.terminal_raw_input,
            session_mutate: approved.session_mutate && requested.session_mutate,
            env_read: approved.env_read && requested.env_read,
            memory_max_pages: approved.memory_max_pages.min(requested.memory_max_pages),
            fuel: approved.fuel.min(requested.fuel),
            timeout_ms: approved.timeout_ms.min(requested.timeout_ms),
        };
        let mut restricted = Self::default();
        restricted.capabilities = capabilities;
        restricted
            .allowed_env_keys
            .clone_from(&self.allowed_env_keys);
        restricted.max_decompress_bytes = self.max_decompress_bytes;
        restricted.virtual_cwd.clone_from(&self.virtual_cwd);
        restricted
    }
}

fn intersect_roots(approved: &[PathBuf], requested: &[PathBuf]) -> Vec<PathBuf> {
    let approved: Vec<_> = approved
        .iter()
        .map(PathBuf::as_path)
        .filter_map(canonical_absolute)
        .collect();
    let mut intersection = Vec::new();
    for request in requested
        .iter()
        .map(PathBuf::as_path)
        .filter_map(canonical_absolute)
    {
        for grant in &approved {
            let path = if request.starts_with(grant) {
                &request
            } else if grant.starts_with(&request) {
                grant
            } else {
                continue;
            };
            if !intersection.contains(path) {
                intersection.push(path.clone());
            }
        }
    }
    intersection
}

fn canonical_absolute(path: &Path) -> Option<PathBuf> {
    if path.is_absolute() {
        path.canonicalize().ok()
    } else {
        None
    }
}

pub(super) fn require_for_entry(
    ctx: &Ctx<'_>,
    entry: &Rc<ApiEntry>,
    capability: ExtensionCapability<'_>,
) -> rquickjs::Result<()> {
    entry
        .check_active()
        .map_err(|error| Exception::throw_message(ctx, &error))?;
    let Some(policy) = entry.js_capabilities() else {
        return Ok(());
    };
    let api = LoaderExtensionApi::new(Rc::clone(entry), entry.entry_id);
    CapabilityCheckedExtensionApi::new(&api, &policy.config().capabilities)
        .check(capability)
        .map_err(|error| Exception::throw_message(ctx, &error.to_string()))
}

pub(crate) fn require_provider_config(
    ctx: &Ctx<'_>,
    config: &ProviderConfig,
) -> rquickjs::Result<()> {
    if let Some(policy) = context_policy(ctx)?
        && !policy.config().is_trusted_compatibility()
    {
        policy
            .check_provider_config(config)
            .map_err(|error| Exception::throw_message(ctx, &error))?;
    }
    Ok(())
}

fn context_policy(ctx: &Ctx<'_>) -> rquickjs::Result<Option<ApiCapabilityPolicy>> {
    let loader = engine_for_context(ctx.as_raw().as_ptr() as usize)
        .and_then(|engine| loader_for_engine(&engine));
    Ok(match loader {
        Some(loader) => Some(loader.api_capabilities()),
        None if ctx.globals().contains_key("__kiana_api")? => Some(ApiCapabilityPolicy::default()),
        None => None,
    })
}

/// A bare context installed by a Rust caller has no extension loader. Production
/// JS extension contexts resolve their own generation, including during reload.
pub(crate) fn require_for_context(
    ctx: &Ctx<'_>,
    capability: ExtensionCapability<'_>,
) -> rquickjs::Result<()> {
    if let Some(policy) = context_policy(ctx)? {
        policy
            .check(capability)
            .map_err(|error| Exception::throw_message(ctx, &error.to_string()))?;
    }
    Ok(())
}

pub(crate) fn check_context_host_call(ctx: &Ctx<'_>, operation: &str) -> rquickjs::Result<()> {
    use ExtensionCapability::{EnvRead, ProviderIntercept, ProviderRegister, SessionMutate};

    let capability = match operation {
        "executeTool" | "tool.execute" | "compact" | "newSession" | "fork" | "navigateTree"
        | "switchSession" | "reload" | "sendMessage" | "sendUserMessage" => SessionMutate,
        "modelRegistry.getApiKeyAndHeaders"
        | "modelRegistry.getProviderAuth"
        | "modelRegistry.getApiKeyForProvider" => EnvRead,
        "modelRegistry.refresh" => ProviderRegister,
        "modelRegistry.complete"
        | "modelRegistry.classify"
        | "modelRegistry.generateImages"
        | "modelRegistry.stream"
        | "modelRegistry.streamSimple"
        | "modelRegistry.streamNext"
        | "modelRegistry.streamResult"
        | "modelRegistry.streamClose" => ProviderIntercept,
        _ => return Ok(()),
    };
    require_for_context(ctx, capability)
}
