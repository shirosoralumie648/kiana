use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WORKFLOW: &str = include_str!("../../../.github/workflows/release.yml");

fn checker() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check_release_artifacts.py")
}

fn check_release_fixtures() -> Output {
    Command::new("python3")
        .arg(checker())
        .arg("--self-test")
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
                .take_while(|line| !line.trim_start().starts_with("- runner:"))
                .any(|line| line.trim() == format!("archive: {archive}"))
        );
    }
    let (_, packaging) = WORKFLOW
        .split_once("name: Collect installers and package signed binaries")
        .unwrap();
    let (packaging, verification) = packaging.split_once("  verify:\n").unwrap();
    assert!(packaging.contains(r#"("kiana", "kiana-rpc", "kiana-host")"#));
    assert!(packaging.contains(r#"("CHANGELOG.md", "LICENSE", "NOTICE")"#));
    assert!(packaging.contains("zipfile.ZipFile(archive_path"));
    assert!(packaging.contains("tarfile.open(archive_path"));
    assert!(verification.contains("python3 scripts/check_release_artifacts.py --dir dist"));
    assert!(verification.contains(r#"root / "manifest.json.sig""#));
    assert!(verification.contains("sha256sum --strict -c SHA256SUMS"));
    assert!(verification.contains("--notes-file dist/CHANGELOG.md"));
}

#[test]
fn release_checker_accepts_and_rejects_current_distribution_fixtures() {
    let result = check_release_fixtures();
    let report = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{}", report);
    assert!(report.contains("test_compliant_release_and_notice"));
    assert!(report.contains("test_tampered_archive"));
}

#[test]
fn release_archive_without_changelog_is_rejected() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/dist/missing-changelog/kiana-v1.0.1-linux-x86_64.tar.gz");
    let result = Command::new("python3")
        .args([
            "-c",
            "from pathlib import Path\nimport runpy, sys\ncheck = runpy.run_path(sys.argv[1])\ncheck['check_archive_contents'](Path(sys.argv[2]))",
        ])
        .arg(checker())
        .arg(archive)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("must contain exactly one CHANGELOG.md")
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
