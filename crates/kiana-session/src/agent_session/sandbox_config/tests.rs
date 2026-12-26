use super::*;
use crate::agent_session::setup::execution_context_for;
use kiana_policy::{PermissionEngine, PermissionPolicy};

#[test]
fn default_sessions_match_legacy_resolution() {
    const WORKER: &str = "WP08_DEFAULT_PARITY_WORKER";
    if std::env::var_os(WORKER).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent_session::sandbox_config::tests::default_sessions_match_legacy_resolution",
            ])
            .env(WORKER, "1")
            .env_remove("KIANA_SANDBOX")
            .env_remove("KIANA_SANDBOX_POLICY")
            .env_remove("KIANA_BWRAP")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    let cwd = cwd.to_str().unwrap();
    let additional = [Path::new(cwd).join("not-created-yet")];
    let layers = ConfigLayers::new();
    for mode in [
        Some(PermissionMode::ReadOnly),
        Some(PermissionMode::Workspace),
        Some(PermissionMode::Default),
        Some(PermissionMode::AcceptEdits),
        Some(PermissionMode::BypassPermissions),
        None,
    ] {
        let engine = mode.map(|mode| PermissionEngine::new(PermissionPolicy::new(mode, cwd)));
        let (legacy_policy, legacy_manager) =
            execution_context_for(engine.as_ref(), cwd, &additional);
        let result = resolve_on_host(
            &layers,
            engine.as_ref(),
            cwd,
            &additional,
            &[],
            &SandboxSessionOverride::default(),
            None,
        );
        let policy = &result.execution_policy;
        assert_eq!(policy.policy(), legacy_policy.policy(), "{mode:?}");
        assert_eq!(policy.cwd(), legacy_policy.cwd(), "{mode:?}");
        assert_eq!(
            policy.policy().network_access(),
            legacy_policy.policy().network_access()
        );
        assert_eq!(
            policy.policy().writable_roots(),
            legacy_policy.policy().writable_roots()
        );
        assert_eq!(
            policy.policy().read_only_subpaths(),
            legacy_policy.policy().read_only_subpaths()
        );
        assert_eq!(
            result.manager.sandbox_type(),
            legacy_manager
                .as_deref()
                .map_or(SandboxType::None, SandboxManager::sandbox_type),
            "{mode:?}"
        );
        assert_eq!(
            result.execution_manager().is_some(),
            legacy_manager.is_some()
        );
        assert_eq!(
            result.manager.is_available(),
            legacy_manager
                .as_deref()
                .is_none_or(SandboxManager::is_available)
        );
        assert!(
            result.diagnostics.is_empty(),
            "{mode:?}: {:?}",
            result.diagnostics
        );
        assert!(!result.explicit_config);
    }
}

#[test]
fn readable_paths_are_resolved_into_policy() {
    let dir = tempfile::tempdir().unwrap();
    let cwd_path = dir.path().canonicalize().unwrap();
    let cwd = cwd_path.to_str().unwrap();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, cwd));
    let relative = PathBuf::from("stdin.log");
    let absolute = cwd_path.join("absolute-stdin.log");
    let layers = ConfigLayers::new();
    let result = resolve_on_host(
        &layers,
        Some(&engine),
        cwd,
        &[],
        &[relative.clone(), absolute.clone()],
        &SandboxSessionOverride::default(),
        None,
    );
    let readable = result.execution_policy.policy().readable_paths();
    assert!(readable.contains(&cwd_path.join(&relative)), "{readable:?}");
    assert!(readable.contains(&absolute), "{readable:?}");
}
