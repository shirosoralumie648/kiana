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
        "scripts/release_ci.py publish",
    ] {
        assert!(WORKFLOW.contains(required), "missing {required}");
    }
}

#[test]
fn only_named_release_jobs_can_write_to_the_repository() {
    let (defaults, jobs) = WORKFLOW.split_once("\njobs:\n").unwrap();
    assert!(!defaults.contains("write"));
    let mut job = "";
    let mut writers = Vec::new();
    for line in jobs.lines() {
        if let Some(name) = line.strip_prefix("  ").and_then(|l| l.strip_suffix(':'))
            && !name.starts_with([' ', '#'])
        {
            job = name;
        } else if line.trim() == "contents: write" {
            writers.push(job);
        }
    }
    // release publishes the files. promote moves master and tags. record deletes the candidate branch.
    assert_eq!(writers, ["release", "promote", "record"]);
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
