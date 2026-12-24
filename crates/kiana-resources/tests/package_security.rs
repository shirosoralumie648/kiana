#![cfg(unix)]
#![allow(clippy::await_holding_lock)] // TestEnv serializes mutation of shared process variables.

use crate::common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::TestEnv;
use kiana_config::settings::schema::{PackageSource, Settings};
use kiana_resources::package::{InstallOptions, InstallScope, PackageManager};

#[tokio::test]
async fn rejects_unsafe_npm_names_and_git_refs_before_any_subprocess() {
    let env = TestEnv::new();
    let settings = env.settings_manager(Settings::default());
    let manager = env.manager(&settings);
    for source in [
        "npm:../evil",
        "npm:--flag",
        "npm:@scope/../outside",
        "npm:@scope/-flag",
        "npm:dot..dot",
        "npm:back\\slash",
        "npm:@scope",
        "npm:Upper",
        "npm:node_modules",
        "npm:favicon.ico",
        "npm:with\u{7f}control",
        "git:github.com/org/repo@-invalid",
        "https://github.com/org/repo@-invalid",
        "https://github.com/org/repo@new\nline",
    ] {
        let error = manager
            .install(source, InstallOptions::default())
            .await
            .expect_err("invalid source");
        assert!(
            error.message().starts_with("Invalid"),
            "{source:?}: {error}"
        );
    }
    assert!(env.invocations().is_empty());
}

#[tokio::test]
async fn refuses_managed_npm_paths_linked_outside_the_install_root() {
    let env = TestEnv::new();
    let settings = env.settings_manager(Settings::default());
    let manager = env.manager(&settings);
    let npm_root = Path::new(&env.agent_dir).join("npm");
    let outside = env.temp.path().join("outside");
    fs::create_dir_all(&npm_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, npm_root.join("node_modules")).unwrap();

    let error = manager
        .install("npm:@scope/pkg", InstallOptions::default())
        .await
        .expect_err("symlink leaves managed npm root");
    assert!(error.message().contains("outside package install root"));
    assert!(env.invocations().is_empty());
}

#[tokio::test]
async fn all_package_managers_disable_scripts_for_both_install_workflows() {
    for program in ["npm", "pnpm", "bun"] {
        let env = TestEnv::new();
        env.set_env(
            "KIANA_FAKE_GIT_CLONE_PACKAGE_JSON",
            r#"{"name":"git-package"}"#,
        );
        let settings = env.settings_manager(Settings {
            npm_command: Some(vec![program.to_string()]),
            ..Settings::default()
        });
        let manager = env.manager(&settings);
        for allow_scripts in [false, true] {
            let manager = if allow_scripts {
                manager.clone().with_lifecycle_scripts(true)
            } else {
                manager.clone()
            };
            manager
                .install("npm:@scope/_supported", InstallOptions::default())
                .await
                .unwrap();
            let git_source = format!("git:github.com/org/repo-{allow_scripts}");
            manager
                .install(&git_source, InstallOptions::default())
                .await
                .unwrap();
            let calls = env.calls(program);
            assert_eq!(calls.len(), 2, "{program}, allow={allow_scripts}");
            for call in &calls {
                assert_eq!(call.args.first().map(String::as_str), Some("install"));
                assert_eq!(
                    call.args.iter().any(|arg| arg == "--ignore-scripts"),
                    !allow_scripts
                );
                assert!(
                    !call
                        .args
                        .iter()
                        .any(|arg| arg == "--config.strict-dep-builds=false")
                );
            }
            env.clear_log();
        }
    }
}

#[tokio::test]
async fn configured_subprocess_deadline_applies_to_installation() {
    let env = TestEnv::new();
    let settings = env.settings_manager(Settings {
        npm_command: Some(vec!["sh".into(), "-c".into(), "exec sleep 5".into()]),
        ..Settings::default()
    });
    let manager = env
        .manager(&settings)
        .with_command_timeout(Duration::from_millis(40));
    let start = Instant::now();
    let error = manager
        .install("npm:pkg", InstallOptions::default())
        .await
        .expect_err("command times out");
    assert!(error.message().ends_with("timed out after 40ms"));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn verified_npm_installs_record_and_report_a_changed_binary_file() {
    let env = TestEnv::new();
    env.set_env(
        "KIANA_FAKE_INSTALL_PACKAGE_JSON",
        r#"{"name":"pkg","version":"1.0.0"}"#,
    );
    env.set_env("KIANA_FAKE_INSTALL_FILE", "extensions/index.js");
    let settings = env.settings_manager(Settings {
        packages: Some(vec![PackageSource::Text("npm:pkg".into())]),
        ..Settings::default()
    });
    let manager = env.manager(&settings).with_integrity_verification(true);

    let installed = manager.resolve(None).await.unwrap();
    assert_eq!(installed.extensions.len(), 1);
    assert!(
        manager
            .verify_managed_package_integrity("npm:pkg", InstallScope::User)
            .unwrap()
    );

    let installed_file = Path::new(&env.agent_dir).join("npm/node_modules/pkg/extensions/index.js");
    fs::write(installed_file, [0, 255, 0, 1]).unwrap();
    let resolved = manager.resolve(None).await.unwrap();
    assert!(resolved.extensions.is_empty());
    let diagnostics = resolved.install_failures.unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .contains("SHA-256 fingerprint mismatch")
    );
}

#[test]
fn records_can_enroll_existing_git_packages_and_ignore_git_housekeeping() {
    let env = TestEnv::new();
    let settings = env.settings_manager(Settings::default());
    let manager = env.manager(&settings);
    let source = "git:github.com/org/repo";
    let root = Path::new(&env.agent_dir).join("git/github.com/org/repo");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("extension.ts"), b"original").unwrap();
    fs::write(root.join(".git/index"), b"before").unwrap();

    assert!(
        !manager
            .verify_managed_package_integrity(source, InstallScope::User)
            .unwrap()
    );
    manager
        .record_managed_package_integrity(source, InstallScope::User)
        .unwrap();
    fs::write(root.join(".git/index"), b"after").unwrap();
    assert!(
        manager
            .verify_managed_package_integrity(source, InstallScope::User)
            .unwrap()
    );

    fs::rename(root.join("extension.ts"), root.join("renamed.ts")).unwrap();
    let error = manager
        .verify_managed_package_integrity(source, InstallScope::User)
        .expect_err("file names are included in the fingerprint");
    assert!(error.message().contains("SHA-256 fingerprint mismatch"));
}
