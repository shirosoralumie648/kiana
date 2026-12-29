//! Builds session services from workspace settings, trust state, catalog, and tool configuration.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kiana_config::logging::LogLevel;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_core::http_dispatcher::{
    TlsEnvInput, TlsSettingsInput, apply_http_proxy_settings, configure_http_dispatcher_with_tls,
    resolve_tls_options,
};
use kiana_ext_api::types::InlineExtension;
use kiana_extensions::builtins::xlsx_form::index::XlsxFormGuard;
use kiana_extensions::builtins::{
    CodemodeExtensionOptions, McpExtensionOptions, create_codemode_extension, create_mcp_extension,
    create_tool_search_extension, create_xlsx_form_extension_with_guard,
};
use kiana_resources::loader::DefaultResourceLoaderOptions;
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxResolution, SandboxResolveInputs,
    resolve_host_sandbox,
};
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_session::agent_session_services::{
    AgentSessionServices, CreateAgentSessionServicesOptions, create_agent_session_services,
};

use crate::logging::Diagnostics;

fn workspace_requires_trust(cwd: &str) -> bool {
    has_trust_requiring_project_resources(cwd)
        || [".kiana/hooks", ".mcp.json"].iter().any(|resource| {
            match Path::new(cwd).join(resource).symlink_metadata() {
                Ok(_) => true,
                Err(error) => error.kind() != io::ErrorKind::NotFound,
            }
        })
}

fn workspace_trust(cwd: &str, agent_dir: &str, diagnostics: &Diagnostics) -> bool {
    match ProjectTrustStore::new(agent_dir).get(cwd) {
        Ok(Some(trusted)) => trusted,
        Ok(None) => {
            if workspace_requires_trust(cwd) {
                diagnostics.write_level(
                    LogLevel::Warn,
                    "workspace lacks a persisted trust decision; project resources are disabled",
                );
            }
            // Keep the boundary on reload if project files appear after the initial inspection.
            false
        }
        Err(error) => {
            diagnostics.write_level(
                LogLevel::Warn,
                &format!("workspace trust lookup failed; project resources are disabled: {error}"),
            );
            false
        }
    }
}

fn settings_with_trust(cwd: &str, agent_dir: &str, trusted: bool) -> SettingsManager {
    SettingsManager::create_with_options(
        cwd,
        agent_dir,
        SettingsManagerCreateOptions {
            project_trusted: Some(trusted),
        },
    )
}

fn configure_http(
    settings: &SettingsManager,
    diagnostics: &Diagnostics,
) -> Result<(), AgentSessionRuntimeError> {
    let idle_timeout = settings
        .get_http_idle_timeout_ms()
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    let proxy = settings.get_global_settings().http_proxy;
    apply_http_proxy_settings(proxy.as_deref());

    let http = settings.get_http_settings();
    let tls = resolve_tls_options(
        &TlsSettingsInput {
            ca_file: http.ca_file.map(PathBuf::from),
            client_cert: http.client_cert.map(PathBuf::from),
            client_key: http.client_key.map(PathBuf::from),
            client_key_passphrase: http.client_key_passphrase,
            ca_from_untrusted_project: false,
        },
        &TlsEnvInput::from_env(),
    )
    .map_err(|error| {
        AgentSessionRuntimeError::Other(format!("{}: {}", error.code, error.message))
    })?;
    for warning in &tls.warnings {
        diagnostics.write_level(LogLevel::Warn, warning);
    }
    configure_http_dispatcher_with_tls(idle_timeout as i64, &tls)
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    Ok(())
}

fn resolve_mcp_sandbox(cwd: &str, settings: &SettingsManager) -> Result<SandboxResolution, String> {
    let effective = settings.resolved();
    let permission = effective.value()["permissions"]["mode"]
        .as_str()
        .and_then(|mode| mode.parse().ok())
        .unwrap_or_default();
    let cwd = PathBuf::from(cwd);
    let sandbox = resolve_host_sandbox(
        &settings.config_layers(),
        permission,
        &SandboxResolveInputs {
            workspace_roots: vec![cwd.clone()],
            cwd,
            additional_roots: Vec::new(),
            session_override: Default::default(),
            env: SandboxEnvSnapshot::from_env(),
            platform: SandboxPlatform::current(),
            probe: Default::default(),
        },
        &settings.agent_dir(),
    );
    if !settings.is_project_trusted() && !sandbox.policy.requires_sandbox() {
        return Err("untrusted workspace requires sandboxed MCP".to_owned());
    }
    Ok(sandbox)
}

async fn extension_options(
    cwd: &str,
    settings: &SettingsManager,
    no_extensions: bool,
    diagnostics: &Diagnostics,
    xlsx_guard: Option<XlsxFormGuard>,
) -> DefaultResourceLoaderOptions {
    let mut options = DefaultResourceLoaderOptions {
        no_extensions,
        ..Default::default()
    };
    if no_extensions {
        return options;
    }
    let builtin = |name: &str, factory| InlineExtension::Named {
        name: name.to_owned(),
        factory,
        hidden: None,
        replaceable: Some(true),
        builtin: Some(true),
    };
    let cwd = cwd.to_owned();
    let settings = settings.clone();
    let sandbox = tokio::task::spawn_blocking(move || resolve_mcp_sandbox(&cwd, &settings))
        .await
        .map_err(|error| error.to_string())
        .and_then(|sandbox| sandbox)
        .and_then(|sandbox| {
            sandbox
                .manager
                .native_manager()
                .map_err(|error| error.to_string())
        });
    match sandbox {
        Ok(manager) => options.extension_factories.push(builtin(
            "mcp",
            create_mcp_extension(McpExtensionOptions {
                sandbox: Some(Arc::new(manager)),
                ..Default::default()
            }),
        )),
        Err(error) => {
            options.disabled_builtin_extensions.push("mcp".into());
            diagnostics.write_level(
                LogLevel::Warn,
                &format!("cannot configure the MCP sandbox; MCP is disabled: {error}"),
            );
        }
    }
    options.extension_factories.extend([
        builtin(
            "codemode",
            create_codemode_extension(CodemodeExtensionOptions::default()),
        ),
        builtin("tool-search", create_tool_search_extension()),
        builtin(
            "xlsx-form",
            create_xlsx_form_extension_with_guard(xlsx_guard),
        ),
    ]);
    options
}

pub(crate) async fn create_services(
    cwd: String,
    agent_dir: String,
    no_extensions: bool,
    diagnostics: &Diagnostics,
    xlsx_guard: Option<XlsxFormGuard>,
) -> Result<AgentSessionServices, AgentSessionRuntimeError> {
    let process_cwd = std::env::current_dir()
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    let agent_dir = kiana_core::paths::resolve_path(
        &agent_dir,
        &process_cwd.to_string_lossy(),
        &Default::default(),
    );
    // The dispatcher is process-wide. ACP can keep several workspaces active at once,
    // and a WP21 workspace switch can overlap requests started by the old session.
    let trusted = workspace_trust(&cwd, &agent_dir, diagnostics);
    let (settings, shared_http_settings) = {
        let cwd = cwd.clone();
        let agent_dir = agent_dir.clone();
        tokio::task::spawn_blocking(move || {
            let settings = settings_with_trust(&cwd, &agent_dir, trusted);
            let shared_http_settings = settings
                .is_project_trusted()
                .then(|| settings_with_trust(&cwd, &agent_dir, false));
            (settings, shared_http_settings)
        })
        .await
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?
    };
    configure_http(
        shared_http_settings.as_ref().unwrap_or(&settings),
        diagnostics,
    )?;
    let resource_loader_options =
        extension_options(&cwd, &settings, no_extensions, diagnostics, xlsx_guard).await;
    let auth_path = Path::new(&agent_dir)
        .join("auth.json")
        .to_string_lossy()
        .into_owned();
    let services = ModelRuntime::with_credential_settings(
        auth_path,
        settings.clone(),
        create_agent_session_services(CreateAgentSessionServicesOptions {
            cwd,
            agent_dir: Some(agent_dir),
            settings_manager: Some(settings),
            resource_loader_options: Some(resource_loader_options),
            ..Default::default()
        }),
    )
    .await
    .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    for error in &services.resource_loader.get_extensions().errors {
        diagnostics.write_level(
            LogLevel::Warn,
            &format!("extension load failed at {}: {}", error.path, error.error),
        );
    }
    Ok(services)
}

pub(crate) fn refresh_catalog(services: &AgentSessionServices, diagnostics: Arc<Diagnostics>) {
    let settings_offline = services
        .settings_manager
        .get_global_settings()
        .raw("offline")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if startup_offline(
        std::env::var("KIANA_OFFLINE").ok().as_deref(),
        settings_offline,
    ) {
        return;
    }
    let model_runtime = services.model_runtime.clone();
    let mut options = default_options_for(ModelRuntime::refresh);
    options.allow_network = Some(true);
    let signal = options.signal.get_or_insert_default().clone();
    tokio::spawn(async move {
        match tokio::time::timeout(Duration::from_secs(15), model_runtime.refresh(options)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                diagnostics.write_level(
                    LogLevel::Warn,
                    &format!("model catalog refresh failed: {error}"),
                );
            }
            Err(_) => {
                signal.abort();
                diagnostics.write_level(LogLevel::Warn, "model catalog refresh timed out");
            }
        }
    });
}

fn startup_offline(env: Option<&str>, settings_offline: bool) -> bool {
    settings_offline
        || env.is_some_and(|value| {
            value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
        })
}

// Infer the options from the public method because ModelRuntime's crate does not re-export them.
fn default_options_for<S, Options: Default, Output>(_: fn(S, Options) -> Output) -> Options {
    Options::default()
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};

    use kiana_config::settings::layers::ConfigLayerSource;

    use super::*;

    fn workspace_settings(
        cwd: &str,
        agent_dir: &str,
        diagnostics: &Diagnostics,
    ) -> SettingsManager {
        settings_with_trust(cwd, agent_dir, workspace_trust(cwd, agent_dir, diagnostics))
    }

    #[test]
    fn startup_network_follows_the_user_setting_and_truthy_environment() {
        for value in [None, Some(""), Some("0"), Some("false"), Some("off")] {
            assert!(!startup_offline(value, false));
            assert!(startup_offline(value, true));
        }
        for value in ["1", "True", "YES"] {
            assert!(startup_offline(Some(value), false));
        }
    }

    #[test]
    fn project_resources_require_persisted_trust() {
        let temp = tempfile::tempdir().unwrap();
        let agent_dir = temp.path().join("agent");
        let cwd = temp.path().join("workspace");
        let project = cwd.join(".kiana");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&agent_dir).unwrap();
        let settings_path = project.join("settings.json");

        let cwd_str = cwd.to_str().unwrap();
        let agent_dir = agent_dir.to_str().unwrap();
        let diagnostics = Diagnostics::new(File::create(temp.path().join("stderr")).unwrap(), None);
        for resource in [".mcp.json", ".kiana/hooks"] {
            let resource = cwd.join(resource);
            fs::write(&resource, "{}").unwrap();
            assert!(workspace_requires_trust(cwd_str));
            assert!(!workspace_settings(cwd_str, agent_dir, &diagnostics).is_project_trusted());
            fs::remove_file(resource).unwrap();
        }

        fs::write(
            settings_path,
            r#"{"permissions":{"mode":"bypass"},"hooks":{"PreToolUse":[]},"extensions":["./untrusted.js"],"http":{"caFile":"untrusted.pem"}}"#,
        )
        .unwrap();
        fs::create_dir(project.join("hooks")).unwrap();
        fs::write(cwd.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        assert!(workspace_requires_trust(cwd_str));

        let check_rejected = |settings: SettingsManager| {
            assert!(!settings.is_project_trusted());
            let effective = settings.resolved();
            for key in ["permissions.mode", "hooks", "extensions", "http.caFile"] {
                assert_ne!(effective.origin(key), Some(ConfigLayerSource::Project));
            }
            assert!(settings.get_project_settings().raw("extensions").is_none());
        };
        check_rejected(workspace_settings(cwd_str, agent_dir, &diagnostics));
        let store = ProjectTrustStore::new(agent_dir);
        store.set(cwd_str, Some(true)).unwrap();
        let trusted = workspace_settings(cwd_str, agent_dir, &diagnostics);
        assert!(trusted.is_project_trusted());
        assert_eq!(
            trusted.resolved().origin("permissions.mode"),
            Some(ConfigLayerSource::Project)
        );
        assert_eq!(
            trusted.resolved().origin("http.caFile"),
            Some(ConfigLayerSource::Project)
        );
        assert!(trusted.get_project_settings().raw("hooks").is_some());
        assert!(trusted.get_project_settings().raw("extensions").is_some());

        store.set(cwd_str, Some(false)).unwrap();
        check_rejected(workspace_settings(cwd_str, agent_dir, &diagnostics));
        fs::write(Path::new(agent_dir).join("trust.json"), "{broken").unwrap();
        check_rejected(workspace_settings(cwd_str, agent_dir, &diagnostics));
    }
}
