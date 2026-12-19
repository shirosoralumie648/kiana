//! Approval-gated retries which preserve the original session policy.

use std::path::Path;

use crate::{
    DenialInput, ExecutionPolicy, NetworkPolicy, RelayedChild, RetryPermission, SandboxError,
    SandboxManager, SandboxPolicy, SandboxType, SandboxViolation, SpawnOptions, SuggestedRetry,
    case_insensitive_filesystem, classify_denial, path_is_within, resolve_real_path,
};

impl SandboxManager {
    /// Diagnose a relayed command using its confirmed outcome, effective cwd,
    /// and host-owned proxy events. Supply the same launch options used to spawn it.
    pub fn classify_relay_denial(
        &self,
        child: &RelayedChild,
        options: &SpawnOptions,
        stderr: &str,
        command_label: Option<&str>,
    ) -> Option<SandboxViolation> {
        let status = child.outcome();
        let proxy_denials = child.proxy_denials();
        let policy = ExecutionPolicy::new(self.policy().clone(), self.launch_cwd(options));
        classify_denial(
            self.sandbox_type(),
            &policy,
            DenialInput {
                command: command_label,
                proxy_denial: proxy_denials.last(),
                ..DenialInput::new(&status, stderr)
            },
        )
    }

    /// Apply an upper-layer approval to one invocation. The original manager
    /// keeps its original boundary. Call this only after the host has approved
    /// the exact program, arguments and permission displayed in the card.
    pub fn spawn_approved_retry(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
        approved: SuggestedRetry,
    ) -> Result<RelayedChild, SandboxError> {
        let policy = self.retry_policy(&approved.permission)?;
        let manager = self.scoped_manager(policy);
        let mut child = manager.spawn_relayed(program, args, options)?;
        // A retry owns its own proxy or scratch space for the duration of the launch.
        child.retry_manager = Some(manager);
        Ok(child)
    }

    fn scoped_manager(&self, policy: SandboxPolicy) -> Self {
        Self::with_backend(
            policy,
            self.cwd().to_path_buf(),
            self.inner.platform,
            self.inner.backend.clone(),
            self.inner.degradation.clone(),
            self.inner.bwrap_diagnostic.clone(),
        )
    }

    /// Build a manager for the approved local shell invocation. The caller
    /// must check the current host policy and revalidate the approval at use.
    /// A managed proxy and its deny rules must never be bypassed.
    pub fn approved_network_retry(&self) -> Result<Self, SandboxError> {
        let policy = self.policy();
        if !self.sandbox_type().is_sandboxed()
            || !matches!(policy.network_policy(), NetworkPolicy::Disabled)
            || policy.managed_proxy().is_some()
        {
            return Err(self.unavailable_reason(
                "only default offline isolation supports a direct network retry",
            ));
        }
        Ok(self.scoped_manager(policy.clone().with_network_access(true)))
    }

    /// Apply a single approved writable directory with the same checks as
    /// the relayed child path. Retain the original network and read limits.
    pub fn approved_directory_retry(&self, directory: &Path) -> Result<Self, SandboxError> {
        let policy = self.retry_policy(&RetryPermission::WriteDirectory(directory.to_owned()))?;
        Ok(self.scoped_manager(policy))
    }

    fn retry_policy(&self, permission: &RetryPermission) -> Result<SandboxPolicy, SandboxError> {
        let mut policy = self.policy().clone();
        if !self.sandbox_type().is_sandboxed() {
            return Err(self.unavailable_reason("a scoped retry requires active OS isolation"));
        }
        match permission {
            RetryPermission::WriteDirectory(directory) => {
                self.validate_retry_directory(directory)?;
                if let SandboxPolicy::ReadOnly { network_access } = *policy.base_policy() {
                    *policy.base_policy_mut() =
                        SandboxPolicy::workspace_write_with_roots(Vec::new())
                            .with_network_access(network_access);
                }
                policy.add_writable_roots(vec![directory.clone()]);
            }
            RetryPermission::ConnectDomain { domain, port } => {
                if self.sandbox_type() != SandboxType::LinuxBubblewrap {
                    return Err(self.unavailable_reason(
                        "an exact-domain retry requires a managed proxy backend",
                    ));
                }
                let mut proxy = match policy.network_policy() {
                    NetworkPolicy::ProxyOnly { .. } => {
                        policy.managed_proxy().cloned().ok_or_else(|| {
                            self.unavailable_reason(
                                "an exact-domain retry requires a managed proxy configuration",
                            )
                        })?
                    }
                    NetworkPolicy::Disabled => {
                        return Err(
                            self.unavailable_reason("the current policy disables networking")
                        );
                    }
                    NetworkPolicy::FullAccess => {
                        return Err(self.unavailable_reason(
                            "the current policy already permits direct networking",
                        ));
                    }
                };
                let exact = crate::proxy::canonical_domain(domain).map_err(|_| {
                    self.unavailable_reason("a scoped retry requires an exact DNS domain")
                })?;
                if !matches!(port, 80 | 443) || proxy.is_domain_denied(&exact) {
                    return Err(
                        self.unavailable_reason("the requested domain or port is denied by policy")
                    );
                }
                proxy
                    .add_allowed_domain(&exact)
                    .map_err(|error| self.unavailable_reason(&error.to_string()))?;
                if *port == 80 {
                    proxy
                        .allow_http(&exact)
                        .map_err(|error| self.unavailable_reason(&error.to_string()))?;
                }
                policy = policy.with_managed_proxy(proxy);
            }
        }
        Ok(policy)
    }

    fn validate_retry_directory(&self, directory: &Path) -> Result<(), SandboxError> {
        if !self.enforces_read_only_subpaths() {
            return Err(self.unavailable_reason(
                "this backend cannot preserve protected subpaths during a write retry",
            ));
        }
        let case_insensitive = case_insensitive_filesystem();
        let overlaps = |protected: &Path| {
            path_is_within(protected, directory, case_insensitive)
                || path_is_within(directory, protected, case_insensitive)
        };
        let canonical = resolve_real_path(directory).is_ok_and(|resolved| resolved == directory);
        if !directory.is_absolute()
            || directory.parent().is_none()
            || !directory.is_dir()
            || !canonical
            || directory.components().any(|component| {
                let name = component.as_os_str().to_string_lossy();
                crate::DEFAULT_PROTECTED_SUBDIR_NAMES
                    .iter()
                    .any(|protected| name.eq_ignore_ascii_case(protected))
            })
            || self
                .policy()
                .read_only_subpaths()
                .iter()
                .any(|path| overlaps(path))
            || self
                .policy()
                .unreadable_path_variants(self.cwd())
                .map_or(true, |paths| paths.iter().any(|path| overlaps(path)))
        {
            return Err(self.unavailable_reason("the requested retry directory overlaps a protected path or is not a real directory"));
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{SandboxLaunchConfig, SandboxPlatform, SandboxProbe};

    fn manager(policy: SandboxPolicy, root: &Path) -> SandboxManager {
        SandboxManager::from_config(
            policy,
            root.to_path_buf(),
            SandboxLaunchConfig {
                probe: Some(SandboxProbe {
                    platform: SandboxPlatform::Linux,
                    bwrap: Some("/usr/bin/bwrap".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
    }

    #[test]
    fn scoped_network_preserves_files_and_leaves_default_offline() {
        let root = tempfile::tempdir().unwrap();
        let manager = manager(SandboxPolicy::workspace_write(root.path()), root.path());
        let retry = manager.approved_network_retry().unwrap();
        assert_eq!(
            retry.policy().writable_roots(),
            manager.policy().writable_roots()
        );
        assert_eq!(
            retry.policy().read_only_subpaths(),
            manager.policy().read_only_subpaths()
        );
        assert!(matches!(
            retry.policy().network_policy(),
            NetworkPolicy::FullAccess
        ));
        assert!(matches!(
            manager.policy().network_policy(),
            NetworkPolicy::Disabled
        ));
    }

    #[test]
    fn approved_retry_does_not_change_current_network_or_override_a_deny_rule() {
        let workspace = tempfile::tempdir().unwrap();
        let mut proxy = crate::proxy::ManagedProxyConfig::default();
        proxy.add_denied_domain("blocked.example").unwrap();
        let policy = SandboxPolicy::workspace_write(workspace.path()).with_managed_proxy(proxy);
        let manager = manager(policy, workspace.path());
        assert!(manager.approved_network_retry().is_err());
        let permission = |domain: &str| RetryPermission::ConnectDomain {
            domain: domain.to_owned(),
            port: 443,
        };
        assert!(
            manager
                .retry_policy(&permission("blocked.example"))
                .is_err()
        );
        assert!(manager.retry_policy(&permission("*.example.net")).is_err());
        let retry = manager
            .retry_policy(&permission("registry.example"))
            .unwrap();
        assert_eq!(
            retry.managed_proxy().unwrap().allowed_domains(),
            ["registry.example"]
        );
        assert_eq!(
            retry.managed_proxy().unwrap().denied_domains(),
            ["blocked.example"]
        );
        assert!(
            manager
                .policy()
                .managed_proxy()
                .unwrap()
                .allowed_domains()
                .is_empty()
        );
    }

    #[test]
    fn approved_write_retry_adds_only_the_requested_real_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let output = output.path().canonicalize().unwrap();
        let protected = output.join(".git");
        std::fs::create_dir(&protected).unwrap();
        let policy = SandboxPolicy::read_only().with_unreadable_paths(vec![protected.clone()]);
        let manager = manager(policy, workspace.path());
        assert!(
            manager
                .retry_policy(&RetryPermission::WriteDirectory(output.clone()))
                .is_err()
        );
        let target = output.join("generated");
        std::fs::create_dir(&target).unwrap();
        let retry = manager
            .retry_policy(&RetryPermission::WriteDirectory(target.clone()))
            .unwrap();
        assert_eq!(retry.writable_roots(), &[target]);
        assert!(retry.unreadable_paths().contains(&protected));
        assert!(manager.policy().writable_roots().is_empty());
    }
}
