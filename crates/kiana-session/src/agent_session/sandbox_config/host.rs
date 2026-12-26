//! 在宿主平台上解析沙箱选项和后端可用性，向会话保留显式指定后端不可用的结果。

use super::*;

/// Resolve against the host while protecting the active agent directory's credentials.
pub fn resolve_host_sandbox(
    layers: &ConfigLayers,
    permission: PermissionMode,
    inputs: &SandboxResolveInputs,
    agent_dir: &Path,
) -> SandboxResolution {
    resolve(layers, permission, inputs, true, Some(agent_dir), &[])
}

pub(in crate::agent_session) fn resolve_on_host(
    layers: &ConfigLayers,
    permissions: Option<&kiana_policy::PermissionEngine>,
    cwd: &str,
    additional_roots: &[PathBuf],
    readable_paths: &[PathBuf],
    session_override: &SandboxSessionOverride,
    agent_dir: Option<&Path>,
) -> SandboxResolution {
    let policy = permissions.map(kiana_policy::PermissionEngine::policy);
    let permission = policy
        .as_ref()
        .map_or(PermissionMode::Default, |policy| policy.mode);
    resolve(
        layers,
        permission,
        &SandboxResolveInputs {
            cwd: PathBuf::from(cwd),
            workspace_roots: policy
                .map_or_else(|| vec![PathBuf::from(cwd)], |policy| policy.workspace_roots),
            additional_roots: additional_roots.to_vec(),
            session_override: session_override.clone(),
            env: SandboxEnvSnapshot::from_env(),
            platform: SandboxPlatform::current(),
            probe: SandboxProbe::default(),
        },
        true,
        agent_dir,
        readable_paths,
    )
}

/// 把宿主沙箱解析所需的拥有值包成可交给后台探测的闭包。
pub(in crate::agent_session) fn deferred_host_resolver(
    layers: ConfigLayers,
    permissions: Option<Arc<kiana_policy::PermissionEngine>>,
    cwd: String,
    overrides: SandboxSessionOverride,
    agent_dir: PathBuf,
) -> impl FnOnce() -> SandboxResolution + Send + 'static {
    move || {
        resolve_on_host(
            &layers,
            permissions.as_deref(),
            &cwd,
            &[],
            &[],
            &overrides,
            Some(&agent_dir),
        )
    }
}

pub(super) fn unavailable_backend_override(
    requested: Option<SandboxBackend>,
    backend: SandboxBackend,
    policy: &SandboxPolicy,
    native: &SandboxManager,
    cwd: &Path,
    launch: &SandboxLaunchConfig,
) -> bool {
    requested
        .filter(|backend| !matches!(backend, SandboxBackend::Auto | SandboxBackend::None))
        .is_some_and(|requested| {
            if requested == backend && policy.requires_sandbox() {
                return !native.is_available();
            }
            !SandboxManager::from_config(
                SandboxPolicy::read_only(),
                cwd.to_owned(),
                SandboxLaunchConfig {
                    requested_backend: native_backend(requested),
                    ..launch.clone()
                },
            )
            .is_available()
        })
}

impl SandboxResolution {
    /// A retry may relax the built-in default, never a centrally managed
    /// restriction or a policy supplied by the launcher.
    pub(in crate::agent_session) fn permits_local_retry(&self, network: bool) -> bool {
        !self.origins.iter().any(|(key, source)| {
            (key == MODE_KEY || (network && key == NETWORK_KEY))
                && matches!(
                    source,
                    ConfigLayerSource::System
                        | ConfigLayerSource::Managed
                        | ConfigLayerSource::Enterprise
                        | ConfigLayerSource::EnvDefault
                )
        }) && self.policy_conflicts.is_empty()
    }
}
