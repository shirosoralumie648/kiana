//! Process-level checks for the support ZIP and its redaction boundary.

use crate::ops_support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use ops_support::{Workspace, code, json_output, run};
use serde_json::Value;

const ARCHIVE_ENTRIES: [&str; 4] = [
    "doctor_checks.json",
    "logs/recent.log",
    "manifest.json",
    "redaction_report.json",
];

const TRUNCATED_LEADING_VALUE: &str = "bundle-partial-leading-key-suffix";
const TRUNCATED_TRAILING_VALUE: &str = "bundle-unterminated-entry-value";
const BENIGN_LOG_JSON: &str =
    r#"{"DEBUG":"1","LANG":"utf-8","CI":"true","LOCALE":"en","MODE":"development"}"#;
const EXTRA_CONFIG_MARKERS: &[&str] = &[
    "global-mcp-fixture-value",
    "project-mcp-fixture-value",
    "root-mcp-fixture-value",
    "models-overlay-fixture-value",
    "opaque-header-fixture-value",
];

const SYNTHETIC_LOG: &str = r#"support-fixture: captured recent log
OpenAI sk-BUNDLEOpenAIFixture0123456789
Anthropic sk-ant-BUNDLEAnthropicFixture0123456789
Google AIzaBUNDLEGoogleFixture0123456789ABCDEF
GitHub ghp_BUNDLEGithubFixture0123456789
GitHub fine-grained github_pat_BUNDLEGithubPatFixture0123456789
Authorization: Bearer BUNDLEBearerFixture.0123456789==
credential handle ksh:BUNDLEHandleFixture:987654321
HTTP proxy https://bundle-http-user:bundle-http-pass%40encoded@proxy.example:8443
SOCKS proxy socks5h://bundle-socks-user:bundle-socks-pass@proxy.example:1080
KIANA_HOST_TOKEN=bundle-host-log-value
KIANA_MCP_TOOL_TOKEN="bundle MCP log value"
{"KIANA_MCP_CUSTOM_TOKEN":"bundle MCP JSON value"}
plain environment values: bundle-host-env-value bundle-mcp-env-value
Linux path /home/bundle-linux-user/project
macOS path /Users/bundle-macos-user/project
Windows path C:\Users\bundle-windows-user\project
{"path":"C:\\Users\\bundle-escaped-user\\project"}
IDE errors: E_ETAG_CONFLICT E_PATH_OUTSIDE_WORKSPACE E_SYNTHETIC_UNKNOWN
support-fixture: completed
"#;

const PLAINTEXT_MARKERS: &[&str] = &[
    "BUNDLEOpenAIFixture0123456789",
    "BUNDLEAnthropicFixture0123456789",
    "BUNDLEGoogleFixture0123456789ABCDEF",
    "BUNDLEGithubFixture0123456789",
    "BUNDLEGithubPatFixture0123456789",
    "BUNDLEBearerFixture.0123456789",
    "BUNDLEHandleFixture",
    "bundle-http-user",
    "bundle-http-pass",
    "bundle-socks-user",
    "bundle-socks-pass",
    "bundle-host-log-value",
    "bundle MCP log value",
    "bundle MCP JSON value",
    "bundle-host-env-value",
    "bundle-mcp-env-value",
    "bundle-linux-user",
    "bundle-macos-user",
    "bundle-windows-user",
    "bundle-escaped-user",
    "raw-auth-config-fixture-value",
    "raw-model-config-fixture-value",
    "raw-settings-fixture-value",
    TRUNCATED_LEADING_VALUE,
    TRUNCATED_TRAILING_VALUE,
];

fn assert_no_plaintext(text: &str, source: &str) {
    for &marker in PLAINTEXT_MARKERS.iter().chain(EXTRA_CONFIG_MARKERS) {
        assert!(!text.contains(marker), "{source} leaked marker {marker}");
    }
}

fn unpack_archive(path: &Path) -> BTreeMap<String, String> {
    // An independent ZIP reader validates the directory and the CRC as it decompresses each file.
    let script = r#"
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as archive:
    names = archive.namelist()
    if len(names) != len(set(names)):
        raise ValueError('duplicate ZIP entry')
    print(json.dumps({name: archive.read(name).decode('utf-8') for name in names}))
"#;
    let output = Command::new("python3")
        .args(["-c", script])
        .arg(path)
        .output()
        .expect("run Python ZIP reader");
    code(&output, 0);
    serde_json::from_slice(&output.stdout).expect("parse decompressed ZIP entries")
}

fn seed_sensitive_inputs(workspace: &Workspace) -> String {
    let active_log = kiana_config::logging::log_path(&workspace.agent);
    fs::create_dir_all(active_log.parent().unwrap()).unwrap();
    // Put the byte seek inside a synthetic key and leave the final entry incomplete.
    let raw_log = format!(
        "OpenAI sk-{}{TRUNCATED_LEADING_VALUE}\n{SYNTHETIC_LOG}{BENIGN_LOG_JSON}\n{}\n{TRUNCATED_TRAILING_VALUE}",
        "x".repeat(300 * 1024),
        EXTRA_CONFIG_MARKERS.join(" "),
    );
    fs::write(active_log, &raw_log).unwrap();
    for (file, contents) in [
        (
            "auth.json",
            r#"{"anthropic":{"type":"api_key","key":"raw-auth-config-fixture-value"}}"#,
        ),
        (
            "models.json",
            r#"{"providers":{"anthropic":{"apiKey":"raw-model-config-fixture-value"}}}"#,
        ),
        (
            "mcp.json",
            r#"{"mcpServers":{"fixture":{"command":"fixture","env":{"API_AUTH":"global-mcp-fixture-value","DEBUG":"1","LANG":"utf-8","CI":"true","CI_TOKEN":"true","LOCALE":"en","MODE":"development"}}}}"#,
        ),
        (
            "models.d/fixture.json",
            r#"{
                // Model overlays use JSONC.
                "providers":{"anthropic":{"apiKey":"models-overlay-fixture-value"}},
            }"#,
        ),
        (
            "settings.json",
            r#"{
                "mcpServers":{"fixture":{"command":"fixture","env":{"TOKEN":"raw-settings-fixture-value"}}},
                "tools":{"lsp":{"servers":{"rust":{"command":"./fixture-missing-rust-analyzer"}}}}
            }"#,
        ),
    ] {
        let path = workspace.agent.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    fs::create_dir(workspace.cwd.join(".kiana")).unwrap();
    fs::write(
        workspace.cwd.join(".kiana/mcp.json"),
        r#"{"mcpServers":{"fixture":{"url":"https://example.test","headers":{"X-Service-Auth":"project-mcp-fixture-value","X-Identity":"Bearer ${BUNDLE_FIXTURE_BEARER}"}}}}"#,
    )
    .unwrap();
    fs::write(
        workspace.cwd.join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"command":"fixture","env":{"DB_PASS":"root-mcp-fixture-value"}}}}"#,
    )
    .unwrap();
    raw_log
}

fn logged_workspace_command(workspace: &Workspace) -> Command {
    let mut command = workspace.command();
    command
        .env("KIANA_HOST_TOKEN", "bundle-host-env-value")
        .env("KIANA_MCP_CUSTOM_TOKEN", "bundle-mcp-env-value")
        .env("BUNDLE_FIXTURE_BEARER", "opaque-header-fixture-value")
        .args(["doctor", "--offline"]);
    command
}

#[test]
fn doctor_bundle_redacts_every_decompressed_file() {
    let workspace = Workspace::new();
    let raw_log = seed_sensitive_inputs(&workspace);
    let path = workspace.cwd.join("support.zip");
    let preview = run(logged_workspace_command(&workspace).arg("--bundle-preview"));
    code(&preview, 0);
    assert!(!path.exists());
    let preview_text = std::str::from_utf8(&preview.stdout).unwrap();
    assert_no_plaintext(preview_text, "preview stdout");
    assert_no_plaintext(
        std::str::from_utf8(&preview.stderr).unwrap(),
        "preview stderr",
    );
    let preview_json = json_output(&preview);
    assert_eq!(preview_json["format"], "zip");
    let mut planned: Vec<_> = preview_json["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap())
        .collect();
    planned.sort_unstable();
    assert_eq!(planned, ARCHIVE_ENTRIES);

    let output = run(logged_workspace_command(&workspace)
        .arg("--bundle")
        .arg(&path));
    code(&output, 0);
    assert_no_plaintext(
        std::str::from_utf8(&output.stdout).unwrap(),
        "bundle stdout",
    );
    assert_no_plaintext(
        std::str::from_utf8(&output.stderr).unwrap(),
        "bundle stderr",
    );
    let files = unpack_archive(&path);
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ARCHIVE_ENTRIES
    );
    for (name, contents) in &files {
        assert_no_plaintext(name, "ZIP entry name");
        assert_no_plaintext(contents, name);
    }

    let log = &files["logs/recent.log"];
    assert!(log.contains("support-fixture: captured recent log"));
    assert!(log.contains("support-fixture: completed"));
    assert!(log.contains("~/project"));
    assert!(log.contains("proxy.example:1080"));
    assert!(log.lines().any(|line| line == BENIGN_LOG_JSON));
    let manifest: Value = serde_json::from_str(&files["manifest.json"]).unwrap();
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest["os"], std::env::consts::OS);
    assert_eq!(manifest["arch"], std::env::consts::ARCH);
    assert_eq!(manifest["terminal"]["term"], "xterm-256color");
    assert!(manifest["config"]["layers"].is_array());
    assert!(manifest["model_provider"].is_object());
    assert_eq!(manifest["lsp"]["status"], "warn");
    assert_eq!(manifest["lsp"]["configured"], 1);
    assert_eq!(manifest["lsp"]["available"], 0);
    assert!(manifest["sidecar"]["status"].is_string());
    let checks: Value = serde_json::from_str(&files["doctor_checks.json"]).unwrap();
    assert_eq!(
        checks["observed_error_codes"],
        serde_json::json!(["E_ETAG_CONFLICT", "E_PATH_OUTSIDE_WORKSPACE"])
    );
    assert!(
        checks["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["code"] == "E_SECRET_DETECTED")
    );
    assert!(
        checks["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| { check["name"] == "lsp" && check["code"] == "E_LSP_NOT_FOUND" })
    );
    let report: Value = serde_json::from_str(&files["redaction_report.json"]).unwrap();
    assert!(report["total"].as_u64().unwrap() >= 18);
    assert!(report["categories"].as_u64().unwrap() >= 6);
    assert_eq!(preview_json["redaction"], report);
    assert_eq!(
        fs::read_to_string(kiana_config::logging::log_path(&workspace.agent)).unwrap(),
        raw_log
    );
}

#[test]
fn doctor_bundle_preview_with_destination_does_not_write() {
    let workspace = Workspace::new();
    let output = workspace.run(&[
        "doctor",
        "--offline",
        "--bundle",
        "support.zip",
        "--bundle-preview",
    ]);
    code(&output, 0);
    assert!(!workspace.cwd.join("support.zip").exists());
    assert!(!workspace.agent.join("logs").exists());
    assert!(!workspace.agent.join("sessions").exists());
    let preview = json_output(&output);
    assert!(preview.is_object());
}

#[test]
fn doctor_bundle_requires_a_destination() {
    let workspace = Workspace::new();
    let output = workspace.run(&["doctor", "--offline", "--bundle"]);
    code(&output, 1);
    assert!(output.stdout.is_empty());
    assert!(
        std::str::from_utf8(&output.stderr)
            .unwrap()
            .contains("--bundle")
    );
    assert_eq!(fs::read_dir(&workspace.cwd).unwrap().count(), 0);
}

#[test]
fn doctor_bundle_requires_direct_cli_for_export() {
    let workspace = Workspace::new();
    let output = workspace.run(&["-p", "/doctor --bundle support.zip"]);
    code(&output, 1);
    assert!(output.stdout.is_empty());
    assert!(
        std::str::from_utf8(&output.stderr)
            .unwrap()
            .contains("kiana doctor --bundle <path>")
    );
    assert!(!workspace.cwd.join("support.zip").exists());
}

#[test]
fn doctor_bundle_writes_a_report_for_failed_checks_and_preserves_an_existing_file() {
    let workspace = Workspace::new();
    fs::write(workspace.agent.join("settings.json"), "{").unwrap();
    fs::write(workspace.agent.join("auth.json"), "{}").unwrap();
    let args = ["doctor", "--bundle", "support.zip"];
    let path = workspace.cwd.join("support.zip");

    let output = workspace.run(&args);
    code(&output, 0);
    let archive_bytes = fs::read(&path).unwrap();
    let files = unpack_archive(&path);
    let checks: Value = serde_json::from_str(&files["doctor_checks.json"]).unwrap();
    assert_eq!(checks["ok"], false);
    assert!(
        checks["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| { check["name"] == "settings.global" && check["status"] == "fail" })
    );
    assert!(
        checks["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| { check["name"] == "auth" && check["code"] == "E_MODEL_AUTH_MISSING" })
    );

    let existing = workspace.run(&args);
    code(&existing, 1);
    assert_eq!(fs::read(path).unwrap(), archive_bytes);
}
