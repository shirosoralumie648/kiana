#![cfg(unix)]

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::process::Command;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_sandbox::{SandboxError, SandboxPolicy, SpawnOptions};
use kiana_session::agent_session::sandbox_config::{
    SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolveInputs,
    SandboxSessionOverride, resolve_sandbox,
};
use serde_json::{Value, json};

fn run_case(case: &str, workspace: &Path, vars: &[(&str, &OsStr)]) -> Value {
    let output = Command::new("/bin/sh")
        // Route libtest's stdout to stderr and reserve stdout for the worker's JSON line.
        .args([
            "-c",
            "exec \"$@\" 3>&1 1>&2 2>&3 3>&-",
            "sandbox-env-worker",
        ])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("legacy_env_worker"),
            "--ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("KIANA_WP08_WORKER", case)
        .current_dir(workspace)
        .envs(vars.iter().copied())
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{case}: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    kiana_json::parse(&stdout).unwrap()
}

#[test]
fn legacy_env_workspace_policy() {
    let workspace = tempfile::tempdir().unwrap();
    let value = run_case(
        "workspace",
        workspace.path(),
        &[("KIANA_SANDBOX_POLICY", OsStr::new("workspace-write"))],
    );
    assert_eq!(value["mode"], "workspace-write");
    assert_eq!(
        value["diagnostics"],
        json!([
            {"kind":"warning","message":"KIANA_SANDBOX_POLICY is deprecated; use sandbox.mode"}
        ])
    );
}

#[test]
fn legacy_env_invalid_policy_fails_closed() {
    let workspace = tempfile::tempdir().unwrap();
    let invalid_utf8 = OsString::from_vec(vec![0xff]);
    for (policy, reason) in [
        (
            OsStr::new("bad-policy"),
            "unrecognized KIANA_SANDBOX_POLICY",
        ),
        (invalid_utf8.as_os_str(), "is not valid UTF-8"),
    ] {
        let value = run_case(
            "invalid",
            workspace.path(),
            &[("KIANA_SANDBOX_POLICY", policy)],
        );
        assert_eq!(value["mode"], "read-only");
        assert_eq!(value["available"], false);
        assert!(value["reason"].as_str().unwrap().contains(reason));
        let diagnostics = value["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(diagnostics[0]["kind"], "error");
        assert!(diagnostics[0]["message"].as_str().unwrap().contains(reason));
        assert_eq!(
            diagnostics[1],
            json!({"kind":"warning","message":"KIANA_SANDBOX_POLICY is deprecated; use sandbox.mode"})
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn legacy_env_explicit_bwrap_path() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = tempfile::tempdir().unwrap();
    let bwrap = workspace.path().join("fake-bwrap");
    std::fs::write(&bwrap, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&bwrap, std::fs::Permissions::from_mode(0o700)).unwrap();
    let value = run_case(
        "bwrap",
        workspace.path(),
        &[
            ("KIANA_SANDBOX", OsStr::new("bwrap")),
            ("KIANA_BWRAP", bwrap.as_os_str()),
        ],
    );
    assert_eq!(value["backend"], "linux-bubblewrap");
    assert_eq!(
        value["program"],
        bwrap.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(
        value["diagnostics"],
        json!([
            {"kind":"warning","message":"KIANA_SANDBOX is deprecated; use sandbox.backend"},
            {"kind":"warning","message":"KIANA_BWRAP is deprecated; use sandbox.bwrapPath"},
        ])
    );
}

#[test]
fn legacy_env_is_ignored_by_typed_settings() {
    let workspace = tempfile::tempdir().unwrap();
    let value = run_case(
        "typed",
        workspace.path(),
        &[("KIANA_SANDBOX_POLICY", OsStr::new("danger-full-access"))],
    );
    assert_typed_wins(&value);
}

#[test]
fn legacy_env_non_utf8_is_ignored_by_typed_settings() {
    let workspace = tempfile::tempdir().unwrap();
    let invalid_utf8 = OsString::from_vec(vec![0xff]);
    let value = run_case(
        "typed",
        workspace.path(),
        &[("KIANA_SANDBOX_POLICY", &invalid_utf8)],
    );
    assert_typed_wins(&value);
}

fn assert_typed_wins(value: &Value) {
    assert_eq!(value["mode"], "read-only");
    assert_eq!(value["available"], true);
    assert_eq!(
        value["diagnostics"],
        json!([{
            "kind":"warning",
            "message":"KIANA_SANDBOX_POLICY is deprecated; use sandbox.mode (ignored because sandbox configuration is explicit)",
        }])
    );
}

#[test]
fn legacy_env_blank_policy_counts_as_unset() {
    let workspace = tempfile::tempdir().unwrap();
    let value = run_case(
        "blank",
        workspace.path(),
        &[("KIANA_SANDBOX_POLICY", OsStr::new(" \t "))],
    );
    assert_eq!(value["mode"], "danger-full-access");
    assert_eq!(value["backend"], "none");
    assert_eq!(value["diagnostics"], json!([]));
}

#[test]
#[ignore = "subprocess entry point for legacy environment tests"]
fn legacy_env_worker() {
    let case = std::env::var("KIANA_WP08_WORKER").unwrap();
    let cwd = std::env::current_dir().unwrap();
    let env = SandboxEnvSnapshot::from_env();
    let probe = if case == "bwrap" {
        SandboxProbe::probe_current(env.bwrap.as_deref().map(Path::new))
    } else {
        SandboxProbe {
            bwrap: Some(cwd.join("injected-bwrap")),
            ..SandboxProbe::default()
        }
    };
    let mut layers = ConfigLayers::new();
    let permission = match case.as_str() {
        "typed" => {
            layers.push(ConfigLayer::new(
                ConfigLayerSource::User,
                json!({"sandbox":{"mode":"read-only"}}),
            ));
            PermissionMode::Default
        }
        "bwrap" => PermissionMode::Workspace,
        _ => PermissionMode::Default,
    };
    let result = resolve_sandbox(
        &layers,
        permission,
        &SandboxResolveInputs {
            cwd: cwd.clone(),
            workspace_roots: Vec::new(),
            additional_roots: Vec::new(),
            session_override: SandboxSessionOverride::default(),
            env,
            platform: SandboxPlatform::Linux,
            probe,
        },
    );

    let mut program = None;
    match case.as_str() {
        "workspace" => assert_eq!(result.policy, SandboxPolicy::workspace_write(&cwd)),
        "invalid" => {
            assert!(matches!(
                result.manager.spawn(
                    "/bin/sh",
                    &["-c".into(), "touch unexpected-marker".into()],
                    &SpawnOptions::default()
                ),
                Err(SandboxError::Unavailable { .. })
            ));
            assert!(!cwd.join("unexpected-marker").exists());
        }
        "bwrap" => {
            program = Some(
                result
                    .manager
                    .wrap_command("/bin/true", &[])
                    .unwrap()
                    .program,
            )
        }
        _ => {}
    }
    let diagnostics: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "kind": diagnostic.kind.as_str(),
                "message": diagnostic.message,
            })
        })
        .collect();
    eprintln!(
        "{}",
        kiana_json::stringify(&json!({
            "available": result.status.available,
            "backend": result.status.backend,
            "diagnostics": diagnostics,
            "mode": result.status.mode,
            "program": program,
            "reason": result.status.reason,
        }))
    );
}
