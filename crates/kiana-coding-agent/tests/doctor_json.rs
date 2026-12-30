use crate::ops_support;

use std::fs;
use std::path::Path;

use ops_support::{Workspace, code, json_output, run};
use serde_json::Value;

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn assert_private_output(workspace: &Workspace, output: &std::process::Output) {
    for bytes in [&output.stdout, &output.stderr] {
        let text = std::str::from_utf8(bytes).unwrap();
        for secret in [
            workspace.root().to_str().unwrap(),
            "private-auth-token",
            "private-model-token",
            "private-mcp-token",
            "private-provider-token",
            "private-invalid-value",
        ] {
            assert!(!text.contains(secret), "doctor revealed private input");
        }
    }
}

fn normalize_volatile_disk_free(bytes: &[u8]) -> String {
    let text = std::str::from_utf8(bytes).unwrap();
    let needle = r#"{"name":"disk","status":"ok","detail":""#;
    let Some(start) = text.find(needle) else {
        return text.to_owned();
    };
    let detail_start = start + needle.len();
    let Some(detail_end_rel) = text[detail_start..].find('"') else {
        return text.to_owned();
    };
    let mut normalized = String::with_capacity(text.len());
    normalized.push_str(&text[..detail_start]);
    normalized.push_str("<disk-free>");
    normalized.push_str(&text[detail_start + detail_end_rel..]);
    normalized
}

#[test]
fn json_matches_cli() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("auth.json"),
        r#"{"anthropic":{"type":"api_key","key":"private-auth-token"}}"#,
    )
    .unwrap();
    fs::write(
        workspace.agent.join("models.json"),
        r#"{"providers":{"anthropic":{"apiKey":"private-model-token"}}}"#,
    )
    .unwrap();
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"mcpServers":{"fixture":{"command":"fixture","env":{"TOKEN":"private-mcp-token"}}}}"#,
    )
    .unwrap();

    let doctor = |args: &[&str]| {
        run(workspace
            .command()
            .env("ANTHROPIC_API_KEY", "private-provider-token")
            // The repository holds the same protocol/ folder that a package installs.
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            )
            .args(args))
    };
    let cli = doctor(&["doctor", "--json"]);
    let headless = doctor(&["-p", "/doctor --json"]);
    let headless_no_session = doctor(&["--no-session", "-p", "/doctor --json"]);
    for output in [&cli, &headless, &headless_no_session] {
        code(output, 0);
        assert_private_output(&workspace, output);
        assert!(output.stderr.is_empty());
    }
    assert_eq!(
        normalize_volatile_disk_free(&cli.stdout),
        normalize_volatile_disk_free(&headless.stdout)
    );
    assert_eq!(
        normalize_volatile_disk_free(&cli.stdout),
        normalize_volatile_disk_free(&headless_no_session.stdout)
    );
    assert!(cli.stdout.ends_with(b"\n"));
    assert_eq!(cli.stdout.iter().filter(|byte| **byte == b'\n').count(), 1);

    let report = json_output(&cli);
    assert_eq!(keys(&report), ["ok", "checks", "config"]);
    assert_eq!(report["ok"], true);
    assert_eq!(
        keys(&report["config"]),
        ["fingerprint", "layers", "watch", "audit", "inactive"]
    );
    let checks = report["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 14);
    for check in checks {
        assert_eq!(keys(check), ["name", "status", "detail", "hint"]);
        assert!(matches!(
            check["status"].as_str(),
            Some("ok" | "warn" | "fail")
        ));
        assert!(check["name"].is_string());
        assert!(check["detail"].is_string());
        assert!(check["hint"].is_null() || check["hint"].is_string());
    }
    assert_eq!(checks[13]["name"], "work_protocol_fixture");
    assert_eq!(checks[13]["status"], "ok");
    assert!(
        checks[13]["detail"]
            .as_str()
            .unwrap()
            .contains("golden fixture JSON validated")
    );
    assert!(!workspace.agent.join("logs").exists());
}

#[test]
fn corrupt_settings_fail_for_both_entry_points() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"theme":"private-invalid-value","#,
    )
    .unwrap();
    let cli = workspace.run(&["doctor", "--json", "--offline"]);
    let headless = workspace.run(&["-p", "/doctor --json --offline"]);
    for output in [&cli, &headless] {
        code(output, 1);
        assert_private_output(&workspace, output);
        assert!(output.stderr.is_empty());
    }
    assert_eq!(
        normalize_volatile_disk_free(&cli.stdout),
        normalize_volatile_disk_free(&headless.stdout)
    );
    let report = json_output(&headless);
    assert_eq!(report["ok"], false);
    let failure = &report["checks"][2];
    assert_eq!(failure["name"], "settings.global");
    assert_eq!(failure["status"], "fail");
    let detail = failure["detail"].as_str().unwrap();
    assert!(detail.contains("settings.json"));
    assert!(detail.contains("invalid"));
}

#[test]
fn unknown_flag_reports_usage_on_stderr() {
    let workspace = Workspace::new();
    let cli = workspace.run(&["doctor", "--bogus"]);
    let headless = workspace.run(&["-p", "/doctor --bogus"]);
    for output in [&cli, &headless] {
        code(output, 1);
        assert_private_output(&workspace, output);
        assert!(output.stdout.is_empty());
        let stderr = std::str::from_utf8(&output.stderr).unwrap();
        assert!(stderr.contains("unknown doctor argument: --bogus"));
        assert!(stderr.contains("Usage: kiana doctor"));
    }
    assert_eq!(cli.stderr, headless.stderr);
}

#[test]
fn installed_protocol_manifest_must_be_valid() {
    let workspace = Workspace::new();
    let package = workspace.root().join("package");
    let protocol = package.join("protocol");
    fs::create_dir_all(&protocol).unwrap();
    fs::write(protocol.join("manifest.json"), "{").unwrap();
    let output = run(workspace
        .command()
        .env("KIANA_PACKAGE_DIR", &package)
        .args(["doctor", "--json", "--offline"]));
    code(&output, 1);
    assert_private_output(&workspace, &output);
    let check = &json_output(&output)["checks"][13];
    assert_eq!(check["name"], "work_protocol_fixture");
    assert_eq!(check["status"], "fail");
    assert!(check["detail"].as_str().unwrap().contains("manifest JSON"));
}

#[test]
fn corrupt_golden_fixture_fails_the_offline_check() {
    let workspace = Workspace::new();
    let package = workspace.root().join("package");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let protocol = package.join("protocol");
    fs::create_dir_all(&protocol).unwrap();
    fs::copy(source.join("manifest.json"), protocol.join("manifest.json")).unwrap();
    let mut directories = vec![std::path::PathBuf::from("fixtures")];
    while let Some(dir) = directories.pop() {
        fs::create_dir(protocol.join(&dir)).unwrap();
        for entry in fs::read_dir(source.join(&dir)).unwrap() {
            let entry = entry.unwrap();
            let path = dir.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                directories.push(path);
            } else {
                fs::copy(entry.path(), protocol.join(path)).unwrap();
            }
        }
    }
    fs::write(protocol.join("fixtures/expected/normal.json"), "{").unwrap();
    let output = run(workspace
        .command()
        .env("KIANA_PACKAGE_DIR", &package)
        .args(["-p", "/doctor --json --offline"]));
    code(&output, 1);
    assert_private_output(&workspace, &output);
    let check = &json_output(&output)["checks"][13];
    assert_eq!(check["name"], "work_protocol_fixture");
    assert_eq!(check["status"], "fail");
    assert_eq!(check["detail"], "invalid protocol JSON fixture");
}

#[test]
fn config_inactive_check_lists_dead_settings_in_json() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"theme":"dark","statusLine":{"type":"items"},"notifications":{"enabled":true}}"#,
    )
    .unwrap();
    let output = workspace.run(&["doctor", "--json", "--offline"]);
    code(&output, 0);
    let report = json_output(&output);
    let inactive = &report["config"]["inactive"];
    assert_eq!(inactive["status"], "warn");
    let detail = inactive["detail"].as_str().unwrap();
    assert!(detail.contains("statusLine.type (global)"), "{detail}");
    assert!(
        detail.contains("notifications.enabled (global)"),
        "{detail}"
    );
    let hint = inactive["hint"].as_str().unwrap();
    assert!(hint.contains("确认后再手动修改"), "{hint}");
    assert!(
        hint.contains("`notifications.enabled` 请改用 `ui.notify`"),
        "{hint}"
    );
}
