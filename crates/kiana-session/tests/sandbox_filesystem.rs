use std::path::{Path, PathBuf};

use kiana_config::settings::DiagnosticKind;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource as Source, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_sandbox::{SandboxPolicy, SandboxType};
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs,
    SandboxSessionOverride, resolve_sandbox,
};
use serde_json::{Value, json};

fn layers(values: &[(Source, Value)]) -> ConfigLayers {
    values
        .iter()
        .fold(ConfigLayers::new(), |layers, (source, value)| {
            layers.with_layer(ConfigLayer::new(*source, json!({"sandbox":value})))
        })
}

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

#[test]
fn roots_union_and_protected_subpaths() {
    let temp = tempfile::tempdir().unwrap();
    let w = temp.path().join("w");
    let x = temp.path().join("x");
    let y = temp.path().join("y");
    for root in [&w, &x, &y] {
        std::fs::create_dir(root).unwrap();
    }
    let secrets = w.join("secrets");
    let private = x.join("private");
    let config = layers(&[
        (
            Source::Managed,
            json!({"filesystem":{"protectDefaults":true}}),
        ),
        (
            Source::User,
            json!({"filesystem":{
                "writableRoots":[y,w],"readOnlySubpaths":[secrets],"protectDefaults":false,
            }}),
        ),
        (
            Source::Project,
            json!({"filesystem":{
                "writableRoots":[w,x],"readOnlySubpaths":[secrets,private],
            }}),
        ),
    ]);
    let merged = config.resolve().unwrap();
    assert_eq!(
        merged.value().pointer("/sandbox/filesystem/writableRoots"),
        Some(&json!([y, w, x]))
    );
    assert_eq!(
        merged
            .value()
            .pointer("/sandbox/filesystem/readOnlySubpaths"),
        Some(&json!([secrets, private]))
    );
    let mut inputs = inputs(&w);
    inputs.workspace_roots = vec![w.clone()];
    inputs.additional_roots = vec![x.clone(), w.clone()];
    let result = resolve_sandbox(&config, PermissionMode::Workspace, &inputs);
    assert_eq!(
        result.policy,
        SandboxPolicy::WorkspaceWrite {
            writable_roots: vec![w.clone(), x.clone(), y.clone()],
            read_only_subpaths: vec![
                w.join(".git"),
                w.join(".kiana"),
                secrets,
                x.join(".git"),
                x.join(".kiana"),
                private,
                y.join(".git"),
                y.join(".kiana"),
            ],
            network_access: false,
        }
    );
    assert_eq!(
        result.origins["sandbox.filesystem.protectDefaults"],
        Source::Managed
    );
    assert_eq!(
        result.origins["sandbox.filesystem.writableRoots"],
        Source::Project
    );
    assert_eq!(
        result.origins["sandbox.filesystem.readOnlySubpaths"],
        Source::Project
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.manager.enforces_read_only_subpaths());
    let denial = result
        .execution_policy
        .check_write_path(&w.join(".git/config"))
        .unwrap_err();
    assert!(denial.message().contains(".git"));
    assert!(
        result
            .execution_policy
            .check_write_path(&w.join("src/main.rs"))
            .is_ok()
    );

    let mut macos = inputs.clone();
    macos.platform = SandboxPlatform::Macos;
    macos.probe.seatbelt = Some(temp.path().join("fake-sandbox-exec"));
    let seatbelt = resolve_sandbox(&config, PermissionMode::Workspace, &macos);
    assert_eq!(seatbelt.manager.sandbox_type(), SandboxType::MacosSeatbelt);
    assert!(
        seatbelt
            .manager
            .native_manager()
            .unwrap()
            .enforces_read_only_subpaths()
    );
    assert_eq!(seatbelt.policy, result.policy);

    inputs.probe.bwrap = None;
    let landlock = resolve_sandbox(&config, PermissionMode::Workspace, &inputs);
    assert!(!landlock.manager.enforces_read_only_subpaths());
    assert_eq!(
        landlock.status.degradation.unwrap().unprotected_subpaths,
        result.policy.read_only_subpaths()
    );
}

#[test]
fn protect_defaults_can_be_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let secrets = cwd.join("secrets");
    let config = layers(&[
        (
            Source::User,
            json!({"filesystem":{"protectDefaults":false,"readOnlySubpaths":[secrets]}}),
        ),
        (
            Source::Project,
            json!({"filesystem":{"writableRoots":[cwd]}}),
        ),
    ]);
    let mut inputs = inputs(cwd);
    inputs.platform = SandboxPlatform::Macos;
    inputs.probe.seatbelt = Some(cwd.join("fake-sandbox-exec"));
    let result = resolve_sandbox(&config, PermissionMode::Workspace, &inputs);
    assert_eq!(
        result.policy.read_only_subpaths(),
        std::slice::from_ref(&secrets)
    );
    assert_eq!(
        result.origins["sandbox.filesystem.protectDefaults"],
        Source::User
    );
    assert!(
        result
            .execution_policy
            .check_write_path(&secrets.join("key"))
            .is_err()
    );
    let command = result.manager.wrap_command("/bin/true", &[]).unwrap();
    let profile = &command.args[1];
    // Inspect workspace write exclusions. The separate credential deny rules still apply.
    let excludes = |suffix: &str| {
        profile.lines().any(|line| {
            line.trim_start().starts_with("(require-not (subpath ") && line.ends_with(suffix)
        })
    };
    assert!(excludes("/secrets\"))"));
    assert!(!excludes("/.git\"))"));
    assert!(!excludes("/.kiana\"))"));
    assert!(result.diagnostics.is_empty());
}

#[test]
fn network_any_false_wins() {
    let temp = tempfile::tempdir().unwrap();
    for (lower, higher, expected, source) in [
        (true, false, false, Source::Local),
        (false, true, false, Source::Managed),
        // Without a deny declaration, the enforced managed setting owns the value.
        (true, true, true, Source::Managed),
    ] {
        let config = layers(&[
            (Source::Managed, json!({"network":{"enabled":lower}})),
            (Source::Local, json!({"network":{"enabled":higher}})),
        ]);
        for permission in [PermissionMode::ReadOnly, PermissionMode::Workspace] {
            let result = resolve_sandbox(&config, permission, &inputs(temp.path()));
            assert_eq!(result.policy.network_access(), expected);
            assert_eq!(result.execution_policy.policy().network_access(), expected);
            assert_eq!(result.origins["sandbox.network.enabled"], source);
            assert!(result.diagnostics.is_empty());
        }
    }
}

#[test]
fn missing_root_warns_and_falls_back() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("absent");
    let file = temp.path().join("plain-file");
    std::fs::write(&file, "").unwrap();
    let config = layers(&[(
        Source::User,
        json!({"filesystem":{"writableRoots":[missing]}}),
    )]);
    let mut inputs = inputs(temp.path());
    inputs.workspace_roots = vec![missing.clone()];
    inputs.additional_roots = vec![file.clone(), missing.clone()];
    let result = resolve_sandbox(&config, PermissionMode::Workspace, &inputs);
    assert_eq!(result.policy, SandboxPolicy::workspace_write(temp.path()));
    assert_eq!(result.diagnostics.len(), 2, "{:?}", result.diagnostics);
    for (diagnostic, path) in result.diagnostics.iter().zip([missing, file]) {
        assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
        assert!(diagnostic.message.contains(path.to_str().unwrap()));
        assert!(
            diagnostic
                .message
                .contains("does not exist or is not a directory")
        );
    }
}
