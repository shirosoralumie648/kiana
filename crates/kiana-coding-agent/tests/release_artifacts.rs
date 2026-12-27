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

fn check_release_write_permissions(workflow: &str) {
    assert!(!workflow.contains("permissions: write-all"));
    let (header, jobs) = workflow.split_once("\njobs:\n").unwrap();
    assert!(!header.contains("contents: write"));

    let mut job = "";
    let mut writers = Vec::new();
    let mut publishers = Vec::new();
    for line in jobs.lines() {
        // Job IDs start two spaces into the jobs mapping. Their settings are nested.
        if let Some(id) = line
            .strip_prefix("  ")
            .and_then(|line| line.strip_suffix(':'))
            && !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            job = id;
        }
        if line.contains("contents: write") {
            writers.push(job);
        }
        if !line.trim_start().starts_with('#') && line.contains("scripts/release_ci.py publish") {
            publishers.push(job);
        }
    }
    // Promotion writes verified refs and recording deletes the completed candidate ref.
    // Package metadata publishes to the dedicated orphan packages branch only.
    writers.sort_unstable();
    assert_eq!(writers, ["packages", "promote", "record", "release"]);
    assert_eq!(publishers, ["release"]);
    // A run started by hand must never move master or tag a commit.
    for automatic in ["promote", "record"] {
        let body = jobs.split_once(&format!("\n  {automatic}:\n")).unwrap().1;
        let condition = body
            .lines()
            .find(|line| line.starts_with("    if: "))
            .unwrap();
        assert!(condition.starts_with("    if: ${{ inputs.automatic && "));
    }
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
    // Exercise the real packaging entrypoint in scripts/test_wave_d1_scripts.py.
    // This test guards the CI handoff, not a particular inline Python snippet.
    for required in [
        "scripts/release.py package",
        "scripts/release.py seal",
        "scripts/check_release_artifacts.py --dir dist --candidate",
        "scripts/release_ci.py evidence",
        "scripts/release.py sign",
        "uses: actions/attest@",
        "sha256sum --strict -c SHA256SUMS",
        "scripts/release.py verify",
    ] {
        assert!(WORKFLOW.contains(required), "missing {required}");
    }
    check_release_write_permissions(WORKFLOW);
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
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/wiki/13-release-and-compatibility.md"),
    )
    .unwrap();
    assert!(doc.contains("## 构建证明、签名和自更新"));
    assert!(doc.contains("KIANA_RELEASE_UPDATE_KEYS"));
    assert!(doc.contains("scripts/check_release_artifacts.py"));
    assert!(doc.contains("SHA256SUMS"));
}
