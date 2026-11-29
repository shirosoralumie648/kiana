mod ops_support;

use std::path::Path;
use std::process::{Command, Output};

const WORKFLOW: &str = include_str!("../../../.github/workflows/release.yml");

fn check(directory: &str) -> Output {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check_release_artifacts.py");
    Command::new("python3")
        .arg(script)
        .arg(ops_support::fixture(directory))
        .output()
        .unwrap()
}

#[test]
fn manifest_matches_workflow() {
    let matrix = [
        ("linux-x86_64", "tar.gz"),
        ("macos-aarch64", "tar.gz"),
        ("macos-x86_64", "tar.gz"),
        ("windows-x86_64", "zip"),
    ];
    for (platform, archive) in matrix {
        let row = WORKFLOW
            .split_once(&format!("platform: {platform}\n"))
            .unwrap()
            .1;
        assert!(
            row.lines()
                .take(2)
                .any(|line| line.trim() == format!("archive: {archive}"))
        );
    }
    let (packaging, windows) = WORKFLOW
        .split_once("name: Package the release (Windows)")
        .unwrap();
    assert!(packaging.contains("crates/kiana-coding-agent/CHANGELOG.md \"$STAGE/\""));
    assert!(packaging.contains("tar -C dist -czf"));
    assert!(
        windows.contains("crates/kiana-coding-agent/CHANGELOG.md\" \"dist/$stage/CHANGELOG.md")
    );
    assert!(windows.contains("Compress-Archive"));
    assert!(WORKFLOW.contains("sha256sum kiana-*.tar.gz kiana-*.zip > SHA256SUMS"));
    assert!(WORKFLOW.contains("python3 scripts/check_release_artifacts.py dist"));
    assert!(WORKFLOW.contains("dist/manifest.json"));
    assert!(WORKFLOW.contains("dist/CHANGELOG.md"));
}

#[test]
fn fixture_dist_passes() {
    let result = check("dist");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("Verified 4 release archives"));
    #[cfg(target_os = "linux")]
    assert!(
        Command::new("sha256sum")
            .args(["-c", "SHA256SUMS"])
            .current_dir(ops_support::fixture("dist"))
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn missing_changelog_fails() {
    let result = check("dist/missing-changelog");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("must contain one nonempty CHANGELOG.md")
    );
}

#[test]
fn release_doc_updated() {
    let doc = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/release/release-process.md"),
    )
    .unwrap();
    assert!(doc.contains("## 7. 自更新闭环"));
    assert!(doc.contains("scripts/check_release_artifacts.py"));
    assert!(doc.contains("SHA256SUMS"));
}
