use crate::ops_support;

use std::fs;
use std::io;
use std::process::Command;

use kiana_coding_agent::self_update::install::{extract_archive, replace_binary_with_hook};

#[cfg(all(unix, any(target_arch = "x86_64", target_os = "macos")))]
mod checksum {
    use super::*;
    use ops_support::{Workspace, code, fixture, install_old, json_output, platform_archive, run};

    fn update(case: &str) -> String {
        let w = Workspace::new();
        install_old(w.root(), "1.0.0");
        let assets = w.cwd.join("assets");
        fs::create_dir_all(&assets).unwrap();
        let manifest = assets.join("manifest.json");
        let binary = w.root().join("current/bin/kiana");
        let archive = platform_archive();
        fs::copy(fixture("dist/manifest.json"), &manifest).unwrap();
        fs::copy(
            fixture("dist/manifest.json.sig"),
            assets.join("manifest.json.sig"),
        )
        .unwrap();
        if case != "missing" {
            let sums = fs::read_to_string(fixture("dist/SHA256SUMS")).unwrap();
            let sums = if case == "no-platform" {
                sums.lines()
                    .filter(|line| !line.ends_with(&archive))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                sums
            };
            fs::write(assets.join("SHA256SUMS"), sums).unwrap();
        }
        fs::write(assets.join(&archive), b"altered archive").unwrap();
        let output = run(
            ops_support::update_command(&w, w.root(), manifest.to_str().unwrap())
                .args(["--yes", "--json"]),
        );
        code(&output, 1);
        assert_eq!(
            Command::new(binary)
                .arg("--version")
                .output()
                .unwrap()
                .stdout,
            b"1.0.0\n"
        );
        assert!(!w.root().join("releases/1.0.1").exists());
        json_output(&output)["error"].as_str().unwrap().to_owned()
    }

    #[test]
    fn checksum_mismatch_keeps_old() {
        let error = update("mismatch");
        assert!(error.contains("SHA256 mismatch"));
        assert_eq!(
            error
                .split_whitespace()
                .filter(|word| word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()))
                .count(),
            2
        );
    }

    #[test]
    fn missing_sums_aborts() {
        assert!(update("missing").contains("SHA256SUMS"));
    }

    #[test]
    fn sums_without_platform_aborts() {
        assert!(update("no-platform").contains("SHA256SUMS has no entry"));
    }
}

#[cfg(unix)]
#[test]
fn replace_running_binary() {
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("kiana");
    let src = dir.path().join("new");
    fs::copy("/bin/sleep", &dst).unwrap();
    fs::write(&src, b"#!/bin/sh\necho new\n").unwrap();
    let mut child = Command::new(&dst).arg("30").spawn().unwrap();
    let result = replace_binary_with_hook(&src, &dst, || Ok(()));
    let running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap();
    assert!(running);
    assert_eq!(Command::new(&dst).output().unwrap().stdout, b"new\n");
    assert!(!dir.path().join("kiana.old").exists());
}

fn copy_failure(kind: io::ErrorKind) {
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("kiana");
    let src = dir.path().join("new");
    fs::write(&dst, b"old").unwrap();
    fs::write(&src, b"new").unwrap();
    let result = replace_binary_with_hook(&src, &dst, || Err(io::Error::new(kind, "injected")));
    assert_eq!(result.unwrap_err().kind(), kind);
    assert_eq!(fs::read(&dst).unwrap(), b"old");
    assert!(!dir.path().join("kiana.old").exists());
}

#[test]
fn copy_failure_restores() {
    copy_failure(io::ErrorKind::Other);
}

#[test]
fn copy_permission_denied_restores() {
    copy_failure(io::ErrorKind::PermissionDenied);
}

#[test]
fn rejects_path_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("archive.tar");
    let script = "import sys, tarfile, io\nwith tarfile.open(sys.argv[1], 'w') as out:\n item = tarfile.TarInfo('../outside'); item.size = 1; out.addfile(item, io.BytesIO(b'x'))";
    assert!(
        Command::new("python3")
            .args(["-c", script])
            .arg(&archive)
            .status()
            .unwrap()
            .success()
    );
    let dest = dir.path().join("extract");
    assert!(extract_archive(&archive, &dest).is_err());
    assert!(!dest.exists());
    assert!(!dir.path().join("outside").exists());
}
