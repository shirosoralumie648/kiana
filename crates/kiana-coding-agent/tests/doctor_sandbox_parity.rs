use kiana_coding_agent::doctor::{CheckStatus, evaluate_sandbox};
use kiana_config::settings::DiagnosticKind;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs,
    SandboxSessionOverride, resolve_sandbox,
};
use serde_json::json;

#[test]
fn doctor_session_parity() {
    use CheckStatus::{Fail, Ok, Warn};
    use SandboxPlatform::{Linux, Macos, Windows};

    let cwd = tempfile::tempdir().unwrap();
    let bwrap = SandboxProbe {
        bwrap: Some("/fake/bwrap".into()),
        ..SandboxProbe::default()
    };
    let landlock = SandboxProbe {
        landlock_supported: true,
        ..SandboxProbe::default()
    };
    let seatbelt = SandboxProbe {
        seatbelt: Some("/usr/bin/sandbox-exec".into()),
        ..SandboxProbe::default()
    };
    let missing = SandboxProbe::default();
    let cases = [
        (Linux, "workspace-write", "auto", bwrap, false, Ok),
        (
            Linux,
            "workspace-write",
            "auto",
            landlock.clone(),
            true,
            Warn,
        ),
        (Linux, "read-only", "bubblewrap", landlock, false, Fail),
        (
            Linux,
            "workspace-write",
            "seatbelt",
            missing.clone(),
            false,
            Fail,
        ),
        (Macos, "read-only", "auto", seatbelt.clone(), false, Ok),
        (Macos, "workspace-write", "seatbelt", seatbelt, false, Ok),
        (
            Macos,
            "workspace-write",
            "auto",
            missing.clone(),
            false,
            Fail,
        ),
        (
            Windows,
            "workspace-write",
            "auto",
            missing.clone(),
            false,
            Fail,
        ),
        (
            Windows,
            "danger-full-access",
            "none",
            missing.clone(),
            false,
            Ok,
        ),
        (Windows, "unknown", "none", missing, false, Fail),
    ];
    for (platform, mode, backend, probe, legacy_env, expected) in cases {
        let label = format!("{platform:?} {mode} {backend}");
        let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            json!({"sandbox":{"mode":mode,"backend":backend}}),
        ));
        let inputs = SandboxResolveInputs {
            cwd: cwd.path().to_path_buf(),
            workspace_roots: vec![cwd.path().to_path_buf()],
            additional_roots: Vec::new(),
            session_override: SandboxSessionOverride::default(),
            env: SandboxEnvSnapshot {
                policy: legacy_env.then(|| "read-only".into()),
                ..SandboxEnvSnapshot::default()
            },
            platform,
            probe,
        };
        let session = resolve_sandbox(&layers, PermissionMode::Workspace, &inputs);
        let doctor = evaluate_sandbox(&layers, PermissionMode::Workspace, &inputs);
        assert_eq!(doctor.status.mode, session.status.mode, "{label}");
        assert_eq!(doctor.status.backend, session.status.backend, "{label}");
        assert_eq!(doctor.status.available, session.status.available, "{label}");
        assert_eq!(doctor.status.reason, session.status.reason, "{label}");
        assert_eq!(doctor.check.status, expected, "{label}: {doctor:?}");

        let diagnostics = session
            .diagnostics
            .iter()
            .filter_map(|diagnostic| {
                let severity = match diagnostic.kind {
                    DiagnosticKind::Error => Fail,
                    DiagnosticKind::Warning => Warn,
                    DiagnosticKind::Info => return None,
                };
                Some((severity, diagnostic.message.clone()))
            })
            .collect::<Vec<_>>();
        assert_eq!(doctor.diagnostics, diagnostics, "{label}");
        for (severity, message) in diagnostics {
            assert!(
                doctor
                    .check
                    .detail
                    .contains(&format!("[{}] {message}", severity.label())),
                "{label}"
            );
        }
    }
}

#[test]
fn doctor_uses_one_sandbox_resolver() {
    let source = include_str!("../../kiana-session/src/doctor/system_checks.rs");
    assert!(source.contains("resolve_sandbox("));
    for duplicate in [
        "SandboxPolicyMode",
        "SandboxPolicy::",
        "SandboxManager::new(",
    ] {
        assert!(
            !source.contains(duplicate),
            "duplicate sandbox policy selection: {duplicate}"
        );
    }
}
