use crate::session_support;

use std::path::{Path, PathBuf};

use kiana_config::settings::DiagnosticKind::{self, Error, Warning};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource as Source, ConfigLayers};
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_policy::PermissionMode::{
    self, AcceptEdits, BypassPermissions, Default, ReadOnly, Workspace,
};
use kiana_sandbox::{SandboxError, SandboxPolicy, SandboxType, SpawnOptions};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session::sandbox_config::{
    SandboxBackend, SandboxEnvSnapshot, SandboxMode, SandboxPlatform, SandboxPolicyConflict,
    SandboxProbe, SandboxResolution, SandboxResolveInputs, SandboxSessionOverride, resolve_sandbox,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{empty_loader, install_engine, run};

fn inputs(cwd: &Path) -> SandboxResolveInputs {
    SandboxResolveInputs {
        cwd: cwd.to_path_buf(),
        workspace_roots: Vec::new(),
        additional_roots: Vec::new(),
        session_override: SandboxSessionOverride::default(),
        env: SandboxEnvSnapshot::default(),
        platform: SandboxPlatform::Linux,
        probe: SandboxProbe {
            bwrap: Some(PathBuf::from("/fake/bwrap")),
            landlock_supported: true,
            seatbelt: None,
        },
    }
}

fn layers(values: &[(Source, Value)]) -> ConfigLayers {
    values
        .iter()
        .fold(ConfigLayers::new(), |layers, (source, value)| {
            layers.with_layer(ConfigLayer::new(*source, json!({ "sandbox": value })))
        })
}

fn assert_diagnostics(resolution: &SandboxResolution, expected: &[(DiagnosticKind, &str)]) {
    assert_eq!(
        resolution.diagnostics.len(),
        expected.len(),
        "{:?}",
        resolution.diagnostics
    );
    for (diagnostic, (kind, message)) in resolution.diagnostics.iter().zip(expected) {
        assert_eq!(diagnostic.kind, *kind);
        assert!(diagnostic.message.contains(message), "{diagnostic:?}");
    }
}

#[test]
fn tightening_matrix() {
    use Source::{CliFlag, Local, Managed, Project, User};

    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs(cwd.path());
    let cases = [
        (
            User,
            "workspace-write",
            Project,
            "read-only",
            Workspace,
            None,
        ),
        (
            User,
            "read-only",
            Project,
            "danger-full-access",
            Workspace,
            Some((Warning, "project layer")),
        ),
        (
            Managed,
            "read-only",
            Local,
            "danger-full-access",
            Workspace,
            Some((Error, "local layer")),
        ),
        (
            Managed,
            "seatbelt",
            User,
            "landlock",
            ReadOnly,
            Some((Error, "managed layer")),
        ),
        (
            User,
            "workspace-write",
            Project,
            "auto",
            ReadOnly,
            Some((Error, "permission mode read-only caps the sandbox")),
        ),
        (
            Managed,
            "read-only",
            CliFlag,
            "danger-full-access",
            Workspace,
            Some((Error, "cli-flag layer")),
        ),
        (
            User,
            "danger-full-access",
            CliFlag,
            "read-only",
            Workspace,
            None,
        ),
    ];
    for (index, (lower, first, higher, second, permission, diagnostic)) in
        cases.into_iter().enumerate()
    {
        let key = if index == 3 { "backend" } else { "mode" };
        let layers = layers(&[
            (higher, json!({ (key): second })),
            (lower, json!({ (key): first })),
        ]);
        let result = resolve_sandbox(&layers, permission, &inputs);
        assert_eq!(result.policy, SandboxPolicy::read_only(), "row {index}");
        assert_diagnostics(&result, diagnostic.as_slice());
        if index == 2 {
            assert!(result.diagnostics[0].message.contains("managed layer"));
        }
        if index == 3 {
            assert_eq!(result.status.requested_backend, "seatbelt");
            assert!(!result.status.available);
            assert!(
                result
                    .status
                    .reason
                    .unwrap()
                    .contains("only available on macOS")
            );
        }
    }

    inputs.session_override.mode = Some(SandboxMode::DangerFullAccess);
    inputs.session_override.backend = Some(SandboxBackend::None);
    let policy = layers(&[
        (Source::System, json!({"mode":"workspace-write"})),
        (Managed, json!({"mode":"read-only","backend":"landlock"})),
        (Source::Enterprise, json!({"mode":"workspace-write"})),
    ]);
    let result = resolve_sandbox(&policy, Workspace, &inputs);
    assert_eq!(result.policy, SandboxPolicy::read_only());
    assert_eq!(result.manager.sandbox_type(), SandboxType::LinuxLandlock);
    assert_eq!(result.origins["sandbox.mode"], Managed);
    assert_eq!(result.origins["sandbox.backend"], Managed);

    inputs.session_override = SandboxSessionOverride::default();
    let config = layers(&[
        (User, json!({"mode":"danger-full-access"})),
        (Project, json!({"mode":"invalid"})),
    ]);
    let result = resolve_sandbox(&config, Workspace, &inputs);
    assert_eq!(result.policy, SandboxPolicy::workspace_write(cwd.path()));
    assert_diagnostics(&result, &[(Error, "sandbox.mode must be one of")]);
}

#[test]
fn typed_disable_matrix() {
    let cwd = tempfile::tempdir().unwrap();
    let inputs = inputs(cwd.path());
    let read_only_error =
        "sandbox.backend=none is rejected: permission mode read-only requires a sandbox";
    let cases = [
        (
            ReadOnly,
            json!({"backend":"none"}),
            SandboxPolicy::read_only(),
            Some(read_only_error),
        ),
        (
            Workspace,
            json!({"backend":"none","mode":"workspace-write"}),
            SandboxPolicy::workspace_write(cwd.path()),
            Some(
                "sandbox.backend=none is rejected: sandbox.mode=workspace-write requires a sandbox",
            ),
        ),
        (
            Workspace,
            json!({"backend":"none","mode":"danger-full-access"}),
            SandboxPolicy::danger_full_access(),
            None,
        ),
        (
            BypassPermissions,
            json!({"backend":"none","mode":"auto"}),
            SandboxPolicy::danger_full_access(),
            None,
        ),
        (
            ReadOnly,
            json!({"backend":"none","mode":"invalid"}),
            SandboxPolicy::read_only(),
            Some(read_only_error),
        ),
    ];
    for (permission, config, policy, error) in cases {
        let invalid_mode = config.get("mode") == Some(&json!("invalid"));
        let explicit_danger = config.get("mode") == Some(&json!("danger-full-access"));
        let result = resolve_sandbox(&layers(&[(Source::User, config)]), permission, &inputs);
        assert_eq!(result.policy, policy);
        assert!(result.status.available);
        assert_eq!(result.status.requested_backend, "none");
        let errors: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.kind == Error)
            .collect();
        if let Some(error) = error {
            assert_eq!(errors[0].message, error);
            assert_eq!(errors.len(), 1 + usize::from(invalid_mode));
            assert_eq!(result.manager.sandbox_type(), SandboxType::LinuxBubblewrap);
        } else {
            assert!(errors.is_empty());
            assert_eq!(result.diagnostics.len(), usize::from(explicit_danger));
            assert_eq!(result.manager.sandbox_type(), SandboxType::None);
            assert!(result.manager.explicitly_disabled());
        }
    }

    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("typed_disable_worker"),
            "--ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("KIANA_WP08_WORKER", "legacy-none")
        .env("KIANA_SANDBOX", "none")
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = stdout
        .lines()
        .find(|line| line.starts_with('{'))
        .expect("legacy worker JSON");
    assert_eq!(
        kiana_json::parse(json).unwrap(),
        json!({"explicit":true,"backend":"none","warning":true})
    );
}

#[test]
#[ignore = "subprocess entry point for typed_disable_matrix"]
fn typed_disable_worker() {
    assert_eq!(
        std::env::var("KIANA_WP08_WORKER").as_deref(),
        Ok("legacy-none")
    );
    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs(cwd.path());
    inputs.env = SandboxEnvSnapshot::from_env();
    let result = resolve_sandbox(&ConfigLayers::new(), ReadOnly, &inputs);
    assert!(result.manager.is_available());
    assert!(result.manager.native_manager().unwrap().is_available());
    assert_eq!(result.policy, SandboxPolicy::read_only());
    let warning = result.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == Warning
            && diagnostic.message == "KIANA_SANDBOX=none overrides permission mode read-only"
    });
    println!(
        "{}",
        kiana_json::stringify(&json!({
            "explicit": result.manager.explicitly_disabled(),
            "backend": result.status.backend,
            "warning": warning,
        }))
    );
}

#[test]
fn origins_and_conflicts() {
    let cwd = tempfile::tempdir().unwrap();
    let inputs = inputs(cwd.path());
    let project = resolve_sandbox(
        &layers(&[(Source::Project, json!({"mode":"read-only"}))]),
        Workspace,
        &inputs,
    );
    assert!(project.explicit_config);
    assert_eq!(project.origins["sandbox.mode"], Source::Project);
    assert!(!project.origins.contains_key("sandbox.backend"));
    assert!(project.policy_conflicts.is_empty());

    let managed = resolve_sandbox(
        &layers(&[
            (
                Source::Managed,
                json!({"mode":"read-only","backend":"bubblewrap"}),
            ),
            (
                Source::Local,
                json!({"mode":"danger-full-access","backend":"landlock"}),
            ),
        ]),
        Workspace,
        &inputs,
    );
    assert_eq!(managed.origins["sandbox.mode"], Source::Managed);
    assert_eq!(managed.origins["sandbox.backend"], Source::Managed);
    assert_eq!(
        managed.policy_conflicts,
        [
            SandboxPolicyConflict {
                key: "sandbox.mode".into(),
                winner: Source::Managed,
                loser: Source::Local
            },
            SandboxPolicyConflict {
                key: "sandbox.backend".into(),
                winner: Source::Managed,
                loser: Source::Local
            },
        ]
    );

    let mut inputs = inputs;
    inputs.env.sandbox = Some("none".into());
    inputs.env.policy = Some("danger-full-access".into());
    let empty_sandbox = layers(&[(Source::User, json!({}))]);
    let result = resolve_sandbox(&empty_sandbox, Workspace, &inputs);
    assert!(result.explicit_config);
    assert_eq!(result.policy, SandboxPolicy::workspace_write(cwd.path()));
    assert_eq!(result.status.backend, "linux-bubblewrap");
    assert_eq!(result.diagnostics.len(), 2);

    inputs.session_override.mode = Some(SandboxMode::ReadOnly);
    let result = resolve_sandbox(&ConfigLayers::new(), Default, &inputs);
    assert!(result.explicit_config);
    assert_eq!(result.origins["sandbox.mode"], Source::Session);
    assert_eq!(result.status.backend, "linux-bubblewrap");
    assert_eq!(result.policy, SandboxPolicy::read_only());
}

#[test]
fn diagnostics_are_deduped_and_stable() {
    let cwd = tempfile::tempdir().unwrap();
    let inputs = inputs(cwd.path());
    let layers = layers(&[
        (
            Source::Local,
            json!({"z":0,"mode":"invalid","filesystem":{"x":false}}),
        ),
        (
            Source::User,
            json!({"z":1,"backend":"invalid","filesystem":{"x":true}}),
        ),
    ]);
    let diagnostics = || resolve_sandbox(&layers, Workspace, &inputs).diagnostics;
    let first = diagnostics();
    let second = diagnostics();
    assert_eq!(first, second);
    let view = |diagnostics: &[kiana_config::settings::SettingsDiagnostic]| {
        kiana_json::stringify(&Value::Array(diagnostics.iter().map(|diagnostic| {
            json!({"kind":diagnostic.kind.as_str(),"message":diagnostic.message})
        }).collect()))
    };
    assert_eq!(view(&first), view(&second));
    assert_eq!(first.len(), 4, "{first:?}");
    for (diagnostic, (kind, key)) in first.iter().zip([
        (Error, "sandbox.backend"),
        (Warning, "sandbox.filesystem.x"),
        (Error, "sandbox.mode"),
        (Warning, "sandbox.z"),
    ]) {
        assert_eq!(diagnostic.kind, kind);
        assert!(diagnostic.message.contains(key), "{diagnostic:?}");
    }
}

#[test]
fn mode_matrix() {
    let cwd = tempfile::tempdir().unwrap();
    let workspace = || SandboxPolicy::workspace_write(cwd.path());
    let read_only = SandboxPolicy::read_only;
    let danger = SandboxPolicy::danger_full_access;
    type Variant = (
        PermissionMode,
        Option<&'static str>,
        Option<&'static str>,
        SandboxPolicy,
        Option<(DiagnosticKind, &'static str)>,
    );
    let rows: [Vec<Variant>; 9] = [
        vec![
            (ReadOnly, None, None, read_only(), None),
            (ReadOnly, Some("auto"), None, read_only(), None),
            (ReadOnly, Some("read-only"), None, read_only(), None),
            (
                ReadOnly,
                Some("workspace-write"),
                None,
                read_only(),
                Some((Error, "caps the sandbox")),
            ),
            (
                ReadOnly,
                Some("danger-full-access"),
                None,
                read_only(),
                Some((Error, "caps the sandbox")),
            ),
        ],
        vec![
            (Workspace, Some("auto"), None, workspace(), None),
            (AcceptEdits, Some("auto"), None, workspace(), None),
        ],
        vec![
            (Workspace, Some("read-only"), None, read_only(), None),
            (AcceptEdits, Some("read-only"), None, read_only(), None),
        ],
        vec![
            (Workspace, Some("workspace-write"), None, workspace(), None),
            (
                AcceptEdits,
                Some("workspace-write"),
                None,
                workspace(),
                None,
            ),
        ],
        vec![
            (
                Workspace,
                Some("danger-full-access"),
                None,
                danger(),
                Some((Warning, "explicitly disables OS isolation")),
            ),
            (
                AcceptEdits,
                Some("danger-full-access"),
                None,
                danger(),
                Some((Warning, "explicitly disables OS isolation")),
            ),
        ],
        vec![
            (Default, None, None, danger(), None),
            (
                Default,
                None,
                Some("read-only"),
                read_only(),
                Some((Warning, "KIANA_SANDBOX_POLICY is deprecated")),
            ),
        ],
        vec![
            (Default, Some("workspace-write"), None, workspace(), None),
            (Default, Some("read-only"), None, read_only(), None),
            (
                Default,
                Some("danger-full-access"),
                None,
                danger(),
                Some((Warning, "explicitly disables OS isolation")),
            ),
        ],
        vec![(BypassPermissions, Some("auto"), None, danger(), None)],
        vec![
            (
                BypassPermissions,
                Some("read-only"),
                None,
                read_only(),
                None,
            ),
            (
                BypassPermissions,
                Some("workspace-write"),
                None,
                workspace(),
                None,
            ),
        ],
    ];
    for (permission, requested, legacy, expected, diagnostic) in rows.into_iter().flatten() {
        let mut inputs = inputs(cwd.path());
        inputs.env.policy = legacy.map(Into::into);
        let config = requested.map_or_else(ConfigLayers::new, |mode| {
            layers(&[(Source::User, json!({"mode":mode}))])
        });
        let result = resolve_sandbox(&config, permission, &inputs);
        assert_eq!(result.policy, expected, "{permission:?} × {requested:?}");
        assert_eq!(result.policy.network_access(), !expected.requires_sandbox());
        assert_eq!(result.execution_policy.policy(), &expected);
        assert_eq!(result.manager.policy(), &expected);
        assert_diagnostics(&result, diagnostic.as_slice());
    }
}

#[test]
fn sandbox_status_json_golden() {
    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs(cwd.path());
    let config = layers(&[(Source::User, json!({"mode":"workspace-write"}))]);
    let linux = resolve_sandbox(&config, Workspace, &inputs);
    assert_eq!(
        linux.status.to_canonical_json(),
        include_str!("fixtures/sandbox_status_linux.json")
    );
    inputs.platform = SandboxPlatform::Macos;
    inputs.probe.seatbelt = Some(PathBuf::from("/fake/sandbox-exec"));
    let macos = resolve_sandbox(&config, Workspace, &inputs);
    let wrapped = macos.manager.wrap_command("/bin/true", &[]).unwrap();
    assert_eq!(wrapped.program, "/fake/sandbox-exec");
    assert_eq!(wrapped.args.last().unwrap(), "/bin/true");
    assert_eq!(
        macos.status.to_canonical_json(),
        include_str!("fixtures/sandbox_status_macos.json")
    );
    for status in [linux.status, macos.status] {
        let value = kiana_json::parse(&status.to_canonical_json()).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 8);
    }
}

#[test]
fn status_reports_unavailable_backend() {
    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs(cwd.path());
    let resolve = |backend: &str, inputs: &SandboxResolveInputs| {
        resolve_sandbox(
            &layers(&[(
                Source::User,
                json!({"mode":"workspace-write","backend":backend}),
            )]),
            Workspace,
            inputs,
        )
    };
    let result = resolve("seatbelt", &inputs);
    assert!(!result.status.available);
    assert_eq!(result.status.backend, "unavailable");
    assert_eq!(result.status.mode, "workspace-write");
    assert_eq!(
        result.status.reason.as_deref(),
        Some("seatbelt is only available on macOS. Next action: set sandbox.backend to \"auto\".")
    );
    assert!(matches!(
        result
            .manager
            .spawn("not-started", &[], &SpawnOptions::default()),
        Err(SandboxError::Unavailable { .. })
    ));

    inputs.probe.bwrap = None;
    let result = resolve("bubblewrap", &inputs);
    assert!(!result.manager.is_available());
    assert!(result.status.degradation.is_none());
    let result = resolve("auto", &inputs);
    assert_eq!(result.status.backend, "linux-landlock");
    let degradation = result.status.degradation.unwrap();
    assert_eq!(degradation.expected, "linux-bubblewrap");
    assert_eq!(degradation.actual, "linux-landlock");
    assert_eq!(
        degradation.unprotected_subpaths,
        [cwd.path().join(".git"), cwd.path().join(".kiana")]
    );
    assert!(
        degradation
            .unprotected_subpaths
            .iter()
            .all(|path| path.is_absolute())
    );
    assert_eq!(
        result.manager.degradation().unwrap().unprotected_subpaths,
        degradation.unprotected_subpaths
    );

    let bwrap = cwd.path().join("fake-bwrap");
    inputs.probe.bwrap = Some(bwrap.clone());
    inputs.probe.landlock_supported = false;
    assert!(!resolve("landlock", &inputs).status.available);
    let configured_bwrap = |path: &Path| {
        layers(&[(
            Source::User,
            json!({"backend":"bubblewrap","bwrapPath":path}),
        )])
    };
    assert!(
        resolve_sandbox(&configured_bwrap(&bwrap), Workspace, &inputs)
            .status
            .available
    );
    assert!(
        !resolve_sandbox(
            &configured_bwrap(&cwd.path().join("unprobed")),
            Workspace,
            &inputs
        )
        .status
        .available
    );
    inputs.platform = SandboxPlatform::Macos;
    inputs.probe.seatbelt = Some(PathBuf::from("/fake/sandbox-exec"));
    assert!(resolve("seatbelt", &inputs).status.available);
    assert!(matches!(
        resolve("landlock", &inputs).manager.native_manager(),
        Err(SandboxError::Unsupported(_))
    ));
    assert!(matches!(
        resolve("bubblewrap", &inputs).manager.native_manager(),
        Err(SandboxError::Unsupported(_))
    ));
    inputs.probe.seatbelt = None;
    assert!(!resolve("auto", &inputs).status.available);
}

#[test]
fn status_windows_guidance() {
    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs(cwd.path());
    for platform in [SandboxPlatform::Windows, SandboxPlatform::Other] {
        inputs.platform = platform;
        let result = resolve_sandbox(&ConfigLayers::new(), Workspace, &inputs);
        assert!(!result.status.available);
        assert_eq!(result.status.platform, platform.as_str());
        let reason = result.status.reason.unwrap();
        assert!(reason.contains("WSL2"));
        assert!(reason.contains("--no-sandbox"));
        assert!(matches!(
            result.manager.native_manager(),
            Err(SandboxError::Unavailable { .. })
        ));
        for name in ["bubblewrap", "landlock", "seatbelt"] {
            let result = resolve_sandbox(
                &layers(&[(Source::User, json!({"backend":name}))]),
                Workspace,
                &inputs,
            );
            assert!(matches!(
                result.manager.native_manager(),
                Err(SandboxError::Unsupported(_))
            ));
        }
        let result = resolve_sandbox(
            &layers(&[(
                Source::User,
                json!({"backend":"none","mode":"danger-full-access"}),
            )]),
            Workspace,
            &inputs,
        );
        assert!(result.manager.is_available());
        assert!(result.manager.explicitly_disabled());
    }
}

async fn create_sandbox_session(root: &Path, user: Value, managed: Option<Value>) -> AgentSession {
    let cwd = root.join("workspace");
    let agent_dir = root.join("agent");
    std::fs::create_dir(&cwd).unwrap();
    std::fs::create_dir(&agent_dir).unwrap();
    let paths = ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed.json"),
        enterprise_settings: root.join("enterprise.json"),
        user_settings: root.join("user.json"),
    };
    std::fs::write(&paths.user_settings, kiana_json::stringify(&user)).unwrap();
    if let Some(managed) = managed {
        std::fs::write(&paths.managed_settings, kiana_json::stringify(&managed)).unwrap();
    }
    let cwd = cwd.to_str().unwrap();
    let agent_dir = agent_dir.to_str().unwrap();
    let settings = SettingsManager::create_with_config_paths(
        cwd,
        agent_dir,
        SettingsManagerCreateOptions::default(),
        &paths,
    );
    let resources = empty_loader(cwd, agent_dir, &settings).await;
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(agent_dir.to_owned()),
        model: Some(kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5").unwrap()),
        settings_manager: Some(settings),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        resource_loader: Some(resources),
        ..CreateAgentSessionOptions::default()
    })
    .await
    .unwrap()
    .session
}

#[tokio::test]
async fn session_sandbox_keeps_the_configured_agent_keys_unreadable() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().unwrap();
        let session = create_sandbox_session(dir.path(), json!({}), None).await;
        let keys = dir.path().join("agent/keys");
        let protects_keys = || {
            session
                .execution_policy()
                .policy()
                .unreadable_paths()
                .contains(&keys)
        };
        assert!(protects_keys());
        session.set_permission_mode(ReadOnly);
        assert!(protects_keys());
    })
    .await;
}

#[tokio::test]
async fn refresh_on_permission_mode_change() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().unwrap();
        let session = create_sandbox_session(
            dir.path(),
            json!({"permissions":{"mode":"workspace"},"sandbox":{"mode":"auto","network":{"enabled":true}}}),
            None,
        )
        .await;
        assert_eq!(session.sandbox_status().mode, "workspace-write");
        let before = session.execution_policy();
        session.set_permission_mode(ReadOnly);
        assert_eq!(
            session.execution_policy().policy(),
            &SandboxPolicy::read_only_with_network().with_unreadable_paths(vec![
                dir.path().join("agent/auth.json"),
                dir.path().join("agent/keys"),
            ])
        );
        assert_eq!(session.sandbox_status().mode, "read-only");
        assert!(before.policy().writable_roots().contains(&dir.path().join("workspace")));
        let error = session
            .set_sandbox_mode_override(Some(SandboxMode::WorkspaceWrite))
            .unwrap_err();
        assert!(error.contains("permission mode read-only caps the sandbox"));
        assert_eq!(session.sandbox_status().requested_mode, "auto");
        session.set_permission_mode(Workspace);
        assert_eq!(session.sandbox_status().mode, "workspace-write");
        let before = session.execution_policy();
        session.set_permission_rules(Vec::new());
        assert!(!std::sync::Arc::ptr_eq(&before, &session.execution_policy()));
        assert_eq!(session.sandbox_status().mode, "workspace-write");
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn refresh_on_add_dir() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().unwrap();
        let extra = dir.path().join("extra");
        let cwd = dir.path().join("workspace");
        std::fs::create_dir(&extra).unwrap();
        let session = create_sandbox_session(
            dir.path(),
            json!({"permissions":{"mode":"workspace"},"sandbox":{"mode":"auto"}}),
            None,
        )
        .await;
        assert_eq!(
            session.execution_policy().policy().writable_roots(),
            std::slice::from_ref(&cwd)
        );
        session.set_permission_mode(ReadOnly);
        session.add_permission_directory(&extra);
        assert_eq!(session.sandbox_status().mode, "read-only");
        assert!(
            session
                .execution_policy()
                .policy()
                .writable_roots()
                .is_empty()
        );
        session.set_permission_mode(Workspace);
        assert_eq!(
            session.execution_policy().policy().writable_roots(),
            [extra.clone(), cwd]
        );
        assert!(
            session
                .execution_policy()
                .check_write_path(&extra.join("new-file"))
                .is_ok()
        );
        assert!(
            session
                .execution_policy()
                .check_write_path(&extra.join(".kiana/settings.json"))
                .is_err()
        );
        let another = dir.path().join("new-root");
        std::fs::create_dir(&another).unwrap();
        session.add_permission_directories([another.clone(), extra]);
        assert!(
            session
                .execution_policy()
                .policy()
                .writable_roots()
                .contains(&another)
        );
        let persisted = dir.path().join("persisted-root");
        std::fs::create_dir(&persisted).unwrap();
        session.apply_workspace_directory_edit(
            Source::User,
            &persisted,
            &json!({"mode":"workspace","addDirs":[persisted]}),
            true,
        );
        assert!(
            session
                .execution_policy()
                .policy()
                .writable_roots()
                .contains(&persisted)
        );
        session.apply_workspace_directory_edit(
            Source::User,
            &persisted,
            &json!({"mode":"workspace"}),
            false,
        );
        assert!(
            !session
                .execution_policy()
                .policy()
                .writable_roots()
                .contains(&persisted)
        );
        assert_eq!(
            session.sandbox_resolution().policy,
            *session.execution_policy().policy()
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn panel_mode_roundtrip() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().unwrap();
        let session = create_sandbox_session(
            dir.path(),
            json!({"permissions":{"mode":"workspace"},"sandbox":{"mode":"auto"}}),
            None,
        )
        .await;
        let status = session
            .set_sandbox_mode_override(Some(SandboxMode::WorkspaceWrite))
            .unwrap();
        assert_eq!(status.requested_mode, "workspace-write");
        assert_eq!(status.mode, "workspace-write");
        let status = session
            .set_sandbox_mode_override(Some(SandboxMode::ReadOnly))
            .unwrap();
        assert_eq!(status.mode, "read-only");
        session.set_permission_mode(BypassPermissions);
        session.set_permission_mode(Workspace);
        assert_eq!(session.sandbox_status(), status);
        assert_eq!(
            session.execution_policy().policy(),
            &SandboxPolicy::read_only().with_unreadable_paths(vec![
                dir.path().join("agent/auth.json"),
                dir.path().join("agent/keys"),
            ])
        );
        let incompatible = if SandboxPlatform::current() == SandboxPlatform::Macos {
            (SandboxBackend::Landlock, "landlock")
        } else {
            (SandboxBackend::Seatbelt, "seatbelt")
        };
        assert_eq!(
            session.set_sandbox_backend_override(Some(incompatible.0)),
            Err(format!(
                "sandbox backend '{}' is not available on {}",
                incompatible.1, status.platform
            ))
        );
        assert_eq!(session.sandbox_status(), status);
        assert!(
            session
                .set_sandbox_backend_override(Some(SandboxBackend::None))
                .is_err()
        );
        assert_eq!(session.sandbox_status(), status);
        let status = session
            .set_sandbox_backend_override(Some(SandboxBackend::Auto))
            .unwrap();
        assert_eq!(status.backend, session.sandbox_status().backend);
        assert_eq!(
            session.sandbox_resolution().origins["sandbox.backend"],
            Source::Session
        );
        session.reset_sandbox_override();
        assert!(
            !session
                .sandbox_resolution()
                .origins
                .contains_key("sandbox.backend")
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn reset_restores_config() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().unwrap();
        let session = create_sandbox_session(
            dir.path(),
            json!({
                "permissions":{"mode":"workspace"},
                "sandbox":{"mode":"danger-full-access"},
            }),
            Some(json!({"sandbox":{"mode":"workspace-write","backend":"auto"}})),
        )
        .await;
        let configured = session.sandbox_status();
        assert!(
            session
                .settings_config_diagnostics()
                .iter()
                .any(|diagnostic| {
                    diagnostic.contains("sandbox.mode from the user layer is ignored")
                })
        );
        assert_eq!(configured.requested_mode, "workspace-write");
        assert_eq!(configured.mode, "workspace-write");
        let error = session
            .set_sandbox_mode_override(Some(SandboxMode::DangerFullAccess))
            .unwrap_err();
        assert!(error.contains("managed policy layer"));
        assert_eq!(session.sandbox_status(), configured);
        let error = session
            .set_sandbox_backend_override(Some(SandboxBackend::None))
            .unwrap_err();
        assert!(error.contains("managed policy layer"));
        assert_eq!(session.sandbox_status(), configured);
        session
            .set_sandbox_mode_override(Some(SandboxMode::ReadOnly))
            .unwrap();
        assert_eq!(session.sandbox_status().requested_mode, "read-only");
        assert_eq!(session.reset_sandbox_override(), configured);
        assert_eq!(session.sandbox_status(), configured);
        assert_eq!(
            session.execution_policy().policy().label(),
            "workspace-write"
        );
        session.dispose();
    })
    .await;
}
