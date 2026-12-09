use std::path::{Path, PathBuf};

use kiana_sandbox::{
    NetworkPolicy, SandboxBackend, SandboxDegradation, SandboxError, SandboxLaunchConfig,
    SandboxManager, SandboxPlatform, SandboxPolicy, SandboxProbe, SandboxReadScope, SandboxType,
    SpawnOptions,
};

const WORKSPACE: &str = "/workspace";

fn linux_probe(bwrap: bool, landlock_supported: bool) -> SandboxProbe {
    SandboxProbe {
        platform: SandboxPlatform::Linux,
        bwrap: bwrap.then(|| PathBuf::from("/fake/bwrap")),
        landlock_supported,
        seatbelt: None,
    }
}

fn macos_probe() -> SandboxProbe {
    SandboxProbe {
        platform: SandboxPlatform::Macos,
        // Deliberately report Linux capabilities, too, to verify platform precedence.
        seatbelt: Some("/fake/sandbox-exec".into()),
        ..linux_probe(true, true)
    }
}

fn manager(backend: SandboxBackend, probe: SandboxProbe) -> SandboxManager {
    SandboxManager::from_config(
        SandboxPolicy::workspace_write(WORKSPACE),
        WORKSPACE.into(),
        SandboxLaunchConfig {
            requested_backend: backend,
            probe: Some(probe),
            ..Default::default()
        },
    )
}

fn spawn_error(manager: &SandboxManager) -> SandboxError {
    manager
        .spawn("/bin/true", &[], &SpawnOptions::default())
        .expect_err("unavailable backend must reject the command before spawning")
}

#[test]
fn auto_prefers_bubblewrap() {
    let manager = manager(SandboxBackend::Auto, linux_probe(true, true));
    assert_eq!(manager.sandbox_type(), SandboxType::LinuxBubblewrap);
    assert!(manager.is_available());
    assert_eq!(manager.degradation(), None);
}

#[test]
fn auto_falls_back_to_landlock_with_degradation() {
    let manager = manager(SandboxBackend::Auto, linux_probe(false, true));
    assert_eq!(manager.sandbox_type(), SandboxType::LinuxLandlock);
    assert!(manager.is_available());
    let workspace = Path::new(WORKSPACE);
    assert_eq!(
        manager.degradation(),
        Some(&SandboxDegradation {
            policy: "workspace-write",
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: vec![workspace.join(".git"), workspace.join(".kiana")],
        }),
    );
}

#[test]
fn summaries_show_read_write_denials_network_and_the_effective_backend() {
    let denied = PathBuf::from(WORKSPACE).join("private-config");
    let policy =
        SandboxPolicy::workspace_write(WORKSPACE).with_unreadable_paths(vec![denied.clone()]);
    let configured = policy.summary();
    assert_eq!(configured.backend, None);
    assert_eq!(configured.available, None);
    assert_eq!(configured.read_scope, SandboxReadScope::Policy);
    assert_eq!(configured.writable_roots, [PathBuf::from(WORKSPACE)]);
    assert!(configured.unreadable_paths.contains(&denied));
    assert_eq!(configured.network, Some(NetworkPolicy::Disabled));
    let text = configured.to_string();
    for part in [
        "workspace-write",
        "backend not selected",
        "Read",
        "Writable roots",
        "Unreadable paths",
        "private-config",
        "Network — disabled",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }

    let degraded = manager(SandboxBackend::Auto, linux_probe(false, true)).summary();
    assert!(degraded.degraded);
    let protected = Path::new(WORKSPACE).join(".git");
    assert!(
        degraded
            .landlock_degradation_warning
            .as_deref()
            .unwrap()
            .contains(protected.to_str().unwrap())
    );
    assert_eq!(degraded.backend, Some(SandboxType::LinuxLandlock));
    assert_eq!(degraded.available, Some(true));
    assert_eq!(degraded.read_scope, SandboxReadScope::LandlockAllowlist);
    assert_eq!(degraded.protects_read_only_subpaths, Some(false));
    assert!(degraded.private_temp);
    let text = degraded.to_string();
    for part in [
        "linux-landlock",
        "degraded",
        "cannot enforce",
        ".git",
        "private and writable",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn summaries_distinguish_explicit_disabling_from_unavailable_backends() {
    let disabled =
        SandboxManager::with_type(SandboxType::None, SandboxPolicy::read_only(), WORKSPACE)
            .unwrap()
            .summary();
    assert_eq!(disabled.available, Some(true));
    assert_eq!(disabled.read_scope, SandboxReadScope::Unrestricted);
    assert!(disabled.application_path_guards_only);
    assert!(!disabled.unreadable_paths.is_empty());
    assert!(disabled.landlock_degradation_warning.is_none());
    assert_eq!(disabled.network, Some(NetworkPolicy::FullAccess));
    assert!(disabled.to_string().contains("Write — unrestricted"));
    assert!(disabled.to_string().contains("File tool path guards"));

    let fail_closed = manager(SandboxBackend::Auto, linux_probe(false, false)).summary();
    assert_eq!(fail_closed.available, Some(false));
    assert_eq!(fail_closed.read_scope, SandboxReadScope::NoExecution);
    assert_eq!(fail_closed.network, None);
    let text = fail_closed.to_string();
    assert!(text.contains("commands blocked"), "{text}");
    assert!(text.contains("Network — blocked"), "{text}");
}

#[test]
fn explicit_bubblewrap_never_falls_back() {
    let manager = manager(SandboxBackend::Bubblewrap, linux_probe(false, true));
    assert_eq!(manager.sandbox_type(), SandboxType::None);
    assert!(!manager.is_available());
    assert_eq!(manager.degradation(), None);
    assert!(matches!(
        spawn_error(&manager),
        SandboxError::Unavailable { .. }
    ));
}

#[test]
fn explicit_landlock_never_falls_back() {
    let manager = manager(SandboxBackend::Landlock, linux_probe(true, false));
    assert_eq!(manager.sandbox_type(), SandboxType::None);
    assert!(!manager.is_available());
    assert_eq!(manager.degradation(), None);
    assert!(matches!(
        spawn_error(&manager),
        SandboxError::Unavailable { .. }
    ));
}

#[test]
fn seatbelt_only_on_macos() {
    let manager = manager(
        SandboxBackend::Seatbelt,
        SandboxProbe {
            seatbelt: Some("/fake/sandbox-exec".into()),
            ..linux_probe(true, true)
        },
    );
    assert!(matches!(
        spawn_error(&manager),
        SandboxError::Unavailable { reason, .. } if reason.contains("only available on macOS")
    ));
}

#[test]
fn macos_rejects_bubblewrap_and_landlock() {
    let automatic = manager(SandboxBackend::Auto, macos_probe());
    assert_eq!(automatic.sandbox_type(), SandboxType::MacosSeatbelt);
    assert_eq!(automatic.sandbox_type().as_str(), "macos-seatbelt");
    assert!(automatic.is_available());
    assert_eq!(automatic.degradation(), None);

    for (backend, name) in [
        (SandboxBackend::Bubblewrap, "linux-bubblewrap"),
        (SandboxBackend::Landlock, "linux-landlock"),
    ] {
        let manager = manager(backend, macos_probe());
        assert_eq!(manager.sandbox_type(), SandboxType::None);
        assert!(!manager.is_available());
        assert_eq!(manager.degradation(), None);
        assert!(matches!(
            spawn_error(&manager),
            SandboxError::Unsupported(actual) if actual == name
        ));
    }
}

#[test]
fn windows_guidance_mentions_wsl2() {
    let manager = manager(
        SandboxBackend::Auto,
        SandboxProbe {
            platform: SandboxPlatform::Windows,
            ..macos_probe()
        },
    );
    assert_eq!(manager.sandbox_type(), SandboxType::None);
    assert!(!manager.is_available());
    assert_eq!(manager.degradation(), None);
    assert!(matches!(
        spawn_error(&manager),
        SandboxError::Unavailable { reason, .. }
            if reason.contains("WSL2") && reason.contains("--no-sandbox")
    ));
}

#[test]
fn explicit_none_disables() {
    for platform in [
        SandboxPlatform::Linux,
        SandboxPlatform::Macos,
        SandboxPlatform::Windows,
        SandboxPlatform::Other,
    ] {
        let config = SandboxLaunchConfig {
            requested_backend: SandboxBackend::None,
            probe: Some(SandboxProbe {
                platform,
                ..macos_probe()
            }),
            ..Default::default()
        };
        let disabled = SandboxManager::from_config(
            SandboxPolicy::danger_full_access(),
            WORKSPACE.into(),
            config.clone(),
        );
        assert_eq!(disabled.sandbox_type(), SandboxType::None);
        assert!(disabled.is_available());
        assert_eq!(disabled.degradation(), None);
        assert_eq!(
            disabled
                .wrap_command("echo", &["hi".into()])
                .unwrap()
                .program,
            "echo"
        );

        let required =
            SandboxManager::from_config(SandboxPolicy::read_only(), WORKSPACE.into(), config);
        assert!(!required.is_available());
        assert!(matches!(
            spawn_error(&required),
            SandboxError::Unavailable { .. }
        ));
    }
}

#[test]
fn seatbelt_and_bwrap_enforce_read_only_subpaths() {
    for (sandbox, expected) in [
        (manager(SandboxBackend::Seatbelt, macos_probe()), true),
        (
            manager(SandboxBackend::Bubblewrap, linux_probe(true, true)),
            true,
        ),
        (
            manager(SandboxBackend::Landlock, linux_probe(true, true)),
            false,
        ),
    ] {
        assert_eq!(sandbox.enforces_read_only_subpaths(), expected);
        assert_eq!(
            sandbox.sandbox_type().enforces_read_only_subpaths(),
            expected
        );
    }
}
