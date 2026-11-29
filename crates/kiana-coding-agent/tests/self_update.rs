#![cfg(all(unix, any(target_arch = "x86_64", target_os = "macos")))]

mod ops_support;

use ops_support::{Workspace, code, fixture, install_old, json_output, run, update_command};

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
fn newest_installed_is_up_to_date() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.1");
    let manifest = fixture("dist/manifest.json");
    let output =
        run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--check", "--json"]));
    code(&output, 0);
    assert_eq!(json_output(&output)["status"], "up_to_date");
}
