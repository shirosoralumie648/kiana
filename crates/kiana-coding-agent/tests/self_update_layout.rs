#![cfg(all(unix, any(target_arch = "x86_64", target_os = "macos")))]

use crate::ops_support;

use std::fs;
use std::io;
use std::process::Command;

use kiana_coding_agent::self_update::install::prune_releases_with_hook;
use ops_support::{Workspace, code, fixture, install_old, json_output, run, update_command};

fn version(w: &Workspace) -> Vec<u8> {
    Command::new(w.root().join("current/bin/kiana"))
        .arg("--version")
        .output()
        .unwrap()
        .stdout
}

#[test]
fn layout_and_current() {
    let w = Workspace::new();
    install_old(w.root(), "1.0.0");
    let manifest = fixture("dist/manifest.json");
    let update =
        run(update_command(&w, w.root(), manifest.to_str().unwrap()).args(["--yes", "--json"]));
    code(&update, 0);
    assert_eq!(json_output(&update)["status"], "updated");
    assert_eq!(version(&w), b"1.0.1\n");
    assert_eq!(
        fs::read_link(w.root().join("current")).unwrap(),
        std::path::Path::new("releases/1.0.1")
    );
    for binary in ["kiana", "kiana-rpc", "kiana-host"] {
        let launcher = w.root().join("bin").join(binary);
        assert_eq!(
            fs::read_link(&launcher).unwrap(),
            std::path::Path::new("../current/bin").join(binary),
        );
        assert_eq!(
            fs::read(&launcher).unwrap(),
            fs::read(w.root().join("releases/1.0.1/bin").join(binary)).unwrap(),
        );
    }
    assert!(w.root().join("releases/1.0.0/bin/kiana").is_file());
    assert!(w.root().join("current/bin/CHANGELOG.md").is_file());
    assert!(!w.root().join(".self-update-staging").exists());
}

#[test]
fn prune_keeps_current_and_one() {
    let w = Workspace::new();
    for (index, version) in ["1.0.3", "1.0.1", "1.0.2"].into_iter().enumerate() {
        install_old(w.root(), version);
        filetime::set_file_mtime(
            w.root().join("releases").join(version),
            filetime::FileTime::from_unix_time(index as i64, 0),
        )
        .unwrap();
    }
    assert!(prune_releases_with_hook(w.root(), 2, |dir| fs::remove_dir_all(dir)).is_empty());
    assert_eq!(fs::read_dir(w.root().join("releases")).unwrap().count(), 2);
    assert!(!w.root().join("releases/1.0.1").exists());
    assert!(w.root().join("releases/1.0.2").exists());
    assert_eq!(version(&w), b"1.0.3\n");
}

#[test]
fn prune_failure_is_warn() {
    let w = Workspace::new();
    for version in ["1.0.3", "1.0.1", "1.0.2"] {
        install_old(w.root(), version);
    }
    let warnings = prune_releases_with_hook(w.root(), 2, |_| {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"))
    });
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("could not prune"));
    assert_eq!(version(&w), b"1.0.3\n");
}
