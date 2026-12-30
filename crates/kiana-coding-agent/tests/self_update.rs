#![cfg(all(unix, any(target_arch = "x86_64", target_os = "macos")))]

use crate::ops_support;

use std::fs;
use std::path::Path;
use std::process::Output;

use ops_support::{
    UPDATE_KEY_ID, UPDATE_PUBLIC_KEY, Workspace, code, fixture, install_old, json_output, run,
    update_command,
};

#[test]
fn exit_code_matrix() {
    for (flags, expected, status) in [
        (&["--check"][..], 10, "update_available"),
        (&["--check", "--json"], 10, "update_available"),
        (&["--yes"], 0, "updated"),
        (&["--yes", "--json"], 0, "updated"),
        (&["--dry-run"], 0, "dry_run"),
        (&["--dry-run", "--json"], 0, "dry_run"),
    ] {
        let w = Workspace::new();
        install_old(w.root(), "1.0.0");
        let manifest = url::Url::from_file_path(fixture("dist/manifest.json")).unwrap();
        let output = run(update_command(&w, w.root(), manifest.as_str()).args(flags));
        code(&output, expected);
        if flags.contains(&"--json") {
            let report = json_output(&output);
            assert_eq!(report["status"], status);
            assert_eq!(report.as_object().unwrap().len(), 5);
            if status == "update_available" {
                insta::assert_snapshot!("check", String::from_utf8_lossy(&output.stdout));
            }
        }
        let current = std::fs::read_link(w.root().join("current")).unwrap();
        if status == "updated" {
            assert_eq!(current, std::path::Path::new("releases/1.0.1"));
        } else {
            assert_eq!(current, std::path::Path::new("releases/1.0.0"));
            assert!(!w.root().join("install.lock").exists());
            assert!(!w.root().join("releases/1.0.1").exists());
            assert!(!w.agent.join("logs").exists());
        }
    }
}

#[test]
fn conflicting_flags_fail() {
    let w = Workspace::new();
    let manifest = fixture("dist/manifest.json");
    for flag in ["--check", "--dry-run"] {
        let output =
            run(update_command(&w, w.root(), manifest.to_str().unwrap()).args([flag, "--yes"]));
        code(&output, 1);
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined"));
    }
}

#[test]
fn check_text_reports_versions_and_update_command() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = fixture("dist/manifest.json");
    let output = run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--check"]));
    code(&output, 10);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Kiana 1.0.1 is available (installed 1.0.0)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Update with: kiana update --self"),
        "{stdout}"
    );
}

#[test]
fn check_text_reports_latest_version_when_up_to_date() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.1");
    let manifest = fixture("dist/manifest.json");
    let output = run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--check"]));
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Kiana 1.0.1 is up to date (latest 1.0.1)"),
        "{stdout}"
    );
}

#[test]
fn newest_installed_is_up_to_date() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.1");
    let manifest = fixture("dist/manifest.json");
    let output =
        run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--check", "--json"]));
    code(&output, 0);
    assert_eq!(json_output(&output)["status"], "up_to_date");
}

fn assert_update_refused(workspace: &Workspace, output: &Output, error: &str) {
    code(output, 1);
    let report = json_output(output);
    assert_eq!(report["status"], "error");
    assert_eq!(report["currentVersion"], "1.0.0");
    assert!(report["latestVersion"].is_null(), "{report}");
    assert!(
        report["error"].as_str().unwrap().contains(error),
        "{report}"
    );
    assert_eq!(
        fs::read_link(workspace.root().join("current")).unwrap(),
        Path::new("releases/1.0.0"),
    );
    assert!(!workspace.root().join("releases/1.0.1").exists());
}

#[test]
fn signature_required_for_every_self_update_mode() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = w.cwd.join("manifest.json");
    fs::copy(fixture("dist/manifest.json"), &manifest).unwrap();
    for flag in ["--check", "--dry-run", "--yes"] {
        let output =
            run(update_command(&w, w.root(), manifest.to_str().unwrap()).args([flag, "--json"]));
        assert_update_refused(&w, &output, "manifest.json.sig");
    }
}

#[test]
fn rejects_changed_manifest_bytes() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = w.cwd.join("manifest.json");
    let mut bytes = fs::read(fixture("dist/manifest.json")).unwrap();
    bytes.push(b'\n');
    fs::write(&manifest, bytes).unwrap();
    fs::copy(
        fixture("dist/manifest.json.sig"),
        w.cwd.join("manifest.json.sig"),
    )
    .unwrap();

    let output =
        run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--check", "--json"]));
    assert_update_refused(&w, &output, "signature verification failed");
}

#[test]
fn rejects_malformed_and_invalid_signatures() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = w.cwd.join("manifest.json");
    fs::copy(fixture("dist/manifest.json"), &manifest).unwrap();
    let mut signature = fs::read(fixture("dist/manifest.json.sig")).unwrap();
    signature[0] ^= 1;
    for (bytes, error) in [
        (&signature[..63], "raw 64-byte Ed25519 signature"),
        (signature.as_slice(), "signature verification failed"),
    ] {
        fs::write(w.cwd.join("manifest.json.sig"), bytes).unwrap();
        let output =
            run(update_command(&w, w.root(), manifest.to_str().unwrap())
                .args(["--dry-run", "--json"]));
        assert_update_refused(&w, &output, error);
    }
}

#[test]
fn rejects_untrusted_manifest_key_id() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = fixture("dist/manifest.json");
    let output = run(update_command(&w, w.root(), manifest.to_str().unwrap())
        .env(
            "KIANA_RELEASE_UPDATE_KEYS",
            format!("other={UPDATE_PUBLIC_KEY}"),
        )
        .args(["--check", "--json"]));
    assert_update_refused(&w, &output, "keyId is not trusted");
}

#[test]
fn rejects_missing_trust_when_built_without_release_keys() {
    let has_compiled_keys = [
        option_env!("KIANA_RELEASE_UPDATE_KEYS"),
        option_env!("KIANA_DESKTOP_UPDATE_KEYS"),
    ]
    .into_iter()
    .flatten()
    .any(|keys| !keys.is_empty());
    if has_compiled_keys {
        return;
    }

    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = fixture("dist/manifest.json");
    let output = run(update_command(&w, w.root(), manifest.to_str().unwrap())
        .env_remove("KIANA_RELEASE_UPDATE_KEYS")
        .args(["--check", "--json"]));
    assert_update_refused(
        &w,
        &output,
        "release signature verification key is not configured",
    );
}

#[test]
fn rejects_invalid_explicit_key_configuration() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = fixture("dist/manifest.json");
    let valid = format!("{UPDATE_KEY_ID}={UPDATE_PUBLIC_KEY}");
    let weak_key = format!("weak=01{}", "00".repeat(31));
    for keys in [
        " ".to_owned(),
        format!("{valid},broken"),
        format!("{valid},{weak_key}"),
        format!("{valid},{valid}"),
    ] {
        let output = run(update_command(&w, w.root(), manifest.to_str().unwrap())
            .env("KIANA_RELEASE_UPDATE_KEYS", keys)
            .args(["--check", "--json"]));
        assert_update_refused(&w, &output, "invalid release update key configuration");
    }
}
