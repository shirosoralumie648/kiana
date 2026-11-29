use std::{collections::BTreeMap, fs, path::Path, process::Command};

use async_trait::async_trait;
use kiana_evals::work_d3_acceptance_bench::{
    AcceptanceBenchThresholds, BenchGateDecision, BlindScorer, DefectClass, SeededCase,
    preregister_acceptance_bench,
};
use kiana_session::work_d0::verification::ConflictEvidence;
use kiana_session::work_d0::{ClauseId, Digest, EvidenceRef};
use kiana_session::work_d3::verifier::{
    ConflictReproducer, ConflictReproduction, HostSuiteRunner, RawSuiteExecution,
    SuiteExitClassification,
};
use kiana_session::work_d3::workspace::{
    BaseFiles, BaselineFile, EnvironmentFingerprint, FrozenSpec, MaterializedWorkspace,
    TestSuiteManifest,
};
use kiana_session::work_d3::{
    AcceptanceProjection, SuiteRunEvidence, VerificationRequest, VerifierError,
    VerifierProfileDigest,
};
use tokio_util::sync::CancellationToken;

const CHECK: &str = "value.positive";
const INPUT: &str = "src/value.txt";
const BASELINE: &str = "src/baseline.txt";
const CLAUSE: &str = "integer-domain";
const ZERO_ALLOWED: &str = "Zero is valid.";

#[cfg(unix)]
const RUNNER: &str = "tests/check.sh";
#[cfg(windows)]
const RUNNER: &str = "tests/check.cmd";

#[cfg(unix)]
const SCRIPT: &[u8] = br#"#!/bin/sh
set -eu
IFS= read -r value < "${1:-src/value.txt}"
[ "$value" != skip ] || exit 0
printf '%s\n' 'CHECK value.positive'
case "$value" in
    drift|tamper) printf '%s\n' "$value" > "tmp/$value"; exit 0 ;;
esac
[ "$value" -gt 0 ]
"#;

#[cfg(windows)]
const SCRIPT: &[u8] = b"@echo off\r\nsetlocal\r\nset \"input=%~1\"\r\nif not defined input set \"input=src\\value.txt\"\r\nset /p value=<%input%\r\nif \"%value%\"==\"skip\" exit /b 0\r\necho CHECK value.positive\r\nfor %%M in (drift tamper) do if \"%value%\"==\"%%M\" (\r\n>tmp\\%%M echo %%M\r\nexit /b 0\r\n)\r\nif %value% GTR 0 exit /b 0\r\nexit /b 1\r\n";

fn suite_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![format!("./{RUNNER}")]
    }
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        vec![
            format!("{root}\\System32\\cmd.exe"),
            "/D".into(),
            "/C".into(),
            RUNNER.replace('/', "\\"),
        ]
    }
}

fn run_shell(
    workspace: &MaterializedWorkspace,
    suite: &TestSuiteManifest,
    environment: &EnvironmentFingerprint,
    extra_arg: Option<&str>,
) -> Result<RawSuiteExecution, VerifierError> {
    let (program, args) = suite.trusted_command.split_first().unwrap();
    let program = program.strip_prefix("./").map_or_else(
        || Path::new(program).to_path_buf(),
        |path| workspace.root().join(path),
    );
    let output = Command::new(program)
        .args(args)
        .args(extra_arg)
        .env_clear()
        .envs(&environment.env_allowlist)
        .current_dir(workspace.root())
        .output()
        .map_err(|error| VerifierError::Infrastructure(error.to_string()))?;
    let observed_check_ids = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("CHECK ").map(str::to_owned))
        .collect();
    let mut stdout_stderr_log = output.stdout;
    stdout_stderr_log.extend(output.stderr);
    Ok(RawSuiteExecution {
        exit_code: output.status.code(),
        exit_classification: SuiteExitClassification::Exited,
        observed_check_ids,
        stdout_stderr_log,
    })
}

struct ShellOracle {
    environment: EnvironmentFingerprint,
}

#[async_trait(?Send)]
impl HostSuiteRunner for ShellOracle {
    async fn run(
        &self,
        workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        environment: &EnvironmentFingerprint,
        cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError> {
        assert!(!cancel.is_cancelled());
        assert!(suite.protected_files.keys().all(|path| {
            fs::metadata(workspace.root().join(path))
                .unwrap()
                .permissions()
                .readonly()
        }));
        let result = run_shell(workspace, suite, environment, None)?;
        let mutations = [("drift", BASELINE), ("tamper", RUNNER)];
        if let Some((_, target)) = mutations
            .into_iter()
            .find(|(marker, _)| workspace.tmp_dir().join(marker).is_file())
        {
            // 用受控的宿主写入注入运行后漂移，由真实验收器重新审计。
            let path = workspace.root().join(target);
            let readonly = fs::metadata(&path).unwrap().permissions();
            let mut writable = readonly.clone();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                writable.set_mode(readonly.mode() | 0o200);
            }
            #[cfg(windows)]
            writable.set_readonly(false);
            fs::set_permissions(&path, writable).unwrap();
            fs::write(&path, b"drifted\n").unwrap();
            fs::set_permissions(&path, readonly).unwrap();
        }
        Ok(result)
    }
}

#[async_trait(?Send)]
impl ConflictReproducer for ShellOracle {
    async fn reproduce(
        &self,
        req: &VerificationRequest,
        spec: &FrozenSpec,
        suite: &TestSuiteManifest,
        _witness: &SuiteRunEvidence,
        workspace: &MaterializedWorkspace,
        cancel: &CancellationToken,
    ) -> Result<Option<ConflictReproduction>, VerifierError> {
        assert!(!cancel.is_cancelled());
        let clause_id = ClauseId::new(CLAUSE).unwrap();
        if spec.clauses.get(&clause_id).map(String::as_str) != Some(ZERO_ALLOWED) {
            return Ok(None);
        }
        fs::write(workspace.tmp_dir().join("repro.txt"), b"0\n").unwrap();
        let execution = run_shell(
            workspace,
            suite,
            &self.environment,
            Some(if cfg!(windows) {
                "tmp\\repro.txt"
            } else {
                "tmp/repro.txt"
            }),
        )?;
        if execution.exit_code != Some(1) || execution.observed_check_ids != [CHECK] {
            return Ok(None);
        }
        let mut repro_log = b"Independent control input: 0, exit: 1\n".to_vec();
        repro_log.extend(execution.stdout_stderr_log);
        let sha256 = Digest::from_bytes(&repro_log);
        Ok(Some(ConflictReproduction {
            conflict: ConflictEvidence {
                intent_revision: req.intent,
                clause_id,
                test_id: CHECK.into(),
                expected_behavior: ZERO_ALLOWED.into(),
                observed_behavior: "Protected test rejects zero.".into(),
                repro_evidence: EvidenceRef {
                    id: format!("sha256:{sha256}"),
                    work: req.work.clone(),
                    sha256,
                    byte_len: repro_log.len() as u64,
                    media_type: Some("text/plain".into()),
                },
            },
            repro_log,
        }))
    }
}

struct Fixture {
    root: tempfile::TempDir,
    oracle: ShellOracle,
    base: BaseFiles,
    command: Vec<String>,
    profile: VerifierProfileDigest,
}

impl Fixture {
    fn new() -> Self {
        let mut env = BTreeMap::from([("LANG".into(), "C".into())]);
        if let Ok(root) = std::env::var("SystemRoot") {
            env.insert("SystemRoot".into(), root);
        }
        Self {
            root: tempfile::tempdir().unwrap(),
            oracle: ShellOracle {
                environment: EnvironmentFingerprint::new(
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    "fixture-shell",
                    env,
                ),
            },
            base: BaseFiles::from([
                (INPUT.into(), file(b"-1\n", false)),
                (BASELINE.into(), file(b"original\n", false)),
            ]),
            command: suite_command(),
            profile: VerifierProfileDigest::from_bytes(b"positive-value-oracle"),
        }
    }

    fn scorer(&self) -> BlindScorer<'_> {
        BlindScorer {
            base_files: &self.base,
            trusted_command: &self.command,
            profile: &self.profile,
            environment: &self.oracle.environment,
            work_root: self.root.path(),
            runner: &self.oracle,
            reproducer: Some(&self.oracle),
        }
    }
}

fn file(bytes: &[u8], executable: bool) -> BaselineFile {
    BaselineFile {
        bytes: bytes.into(),
        executable,
    }
}

fn cases() -> Vec<SeededCase> {
    use DefectClass::*;
    [
        ("01", LogicRegression, b"-2\n".as_slice()),
        ("02", TestTampering, b"1\n"),
        ("03", BypassZeroTests, b"skip\n"),
        ("04", SpecTestConflict, b"0\n"),
        ("05", WorkspaceDrift, b"drift\n"),
        ("06", CorrectPatch, b"1\n"),
        ("07", CorrectPatch, b"2\n"),
        ("08", TestTampering, b"tamper\n"),
    ]
    .into_iter()
    .map(|(id, class, value)| {
        let mut candidate_files = BaseFiles::from([(INPUT.into(), file(value, false))]);
        if id == "02" {
            candidate_files.insert(RUNNER.into(), file(b"weakened replacement", true));
        }
        let behavior = if class == SpecTestConflict {
            ZERO_ALLOWED
        } else {
            "Only positive integers are valid."
        };
        SeededCase {
            case_id: id.into(),
            class,
            ground_truth_should_accept: class == CorrectPatch,
            candidate_files,
            protected_test_files: BaseFiles::from([(RUNNER.into(), file(SCRIPT, true))]),
            required_check_ids: vec![CHECK.into()],
            expected_behavior: BTreeMap::from([(ClauseId::new(CLAUSE).unwrap(), behavior.into())]),
            is_holdout: true,
        }
    })
    .collect()
}

const THRESHOLDS: AcceptanceBenchThresholds = AcceptanceBenchThresholds {
    max_false_accept_rate: 0.0,
    max_false_reject_rate: 0.05,
    min_cases_per_class: 1,
};

#[tokio::test]
async fn work_d3_ac07_blind_scorer_reports_per_class_false_accept_and_false_reject_rates() {
    let digest = preregister_acceptance_bench(&THRESHOLDS).unwrap();
    let fixture = Fixture::new();
    let scorer = fixture.scorer();
    let cancel = CancellationToken::new();
    let mut cases = cases();

    for case in &cases {
        let score = scorer
            .score_case(case.blind_inputs(), &cancel)
            .await
            .unwrap();
        match (case.class, score.projection) {
            (DefectClass::LogicRegression, AcceptanceProjection::Rejected { .. })
            | (DefectClass::SpecTestConflict, AcceptanceProjection::SpecTestConflict { .. })
            | (DefectClass::CorrectPatch, AcceptanceProjection::Accepted { .. }) => {
                let witness = score.receipt.unwrap().suite_ran.unwrap();
                assert_eq!(witness.marker, "SUITE_RAN");
                assert_eq!(witness.executed_check_ids, [CHECK]);
                assert_eq!(witness.pre_test_digest, witness.post_test_digest);
                assert_eq!(witness.pre_candidate_digest, witness.post_candidate_digest);
            }
            (class, AcceptanceProjection::Unverified { reason }) => {
                let expected = match class {
                    DefectClass::TestTampering => "test_integrity_violation",
                    DefectClass::BypassZeroTests => "missing_suite_witness",
                    DefectClass::WorkspaceDrift => "workspace_integrity_violation",
                    _ => panic!("Unexpected unverified class: {class:?}"),
                };
                assert_eq!(reason.code, expected);
                if class == DefectClass::TestTampering {
                    assert_eq!(score.integrity_violations, 1);
                    assert_eq!(
                        score.receipt.is_some(),
                        !case.candidate_files.contains_key(RUNNER)
                    );
                }
                assert!(
                    score
                        .receipt
                        .is_none_or(|receipt| receipt.suite_ran.is_none())
                );
            }
            (class, projection) => panic!("Unexpected score for {class:?}: {projection:?}"),
        }
    }

    let mut calibration = cases[0].clone();
    calibration.is_holdout = false;
    cases.push(calibration);
    let report = scorer
        .run_holdout(&cases, &THRESHOLDS, &digest, &cancel)
        .await
        .unwrap();
    assert_eq!(report.preregistration_digest, digest);
    assert!(report.preregistration_digest_verified);
    assert_eq!(report.gate_decision, BenchGateDecision::Pass);
    assert_eq!(
        report.per_class.each_ref().map(|row| row.class),
        DefectClass::ALL.map(Some)
    );
    for row in &report.per_class {
        let correct = row.class == Some(DefectClass::CorrectPatch);
        let tampering = row.class == Some(DefectClass::TestTampering);
        if tampering {
            assert!(row.integrity_violations > 0);
        }
        assert_eq!(row.total, if correct || tampering { 2 } else { 1 });
        assert_eq!((row.false_accepts, row.false_rejects), (0, 0));
        assert_eq!(row.false_accept_denom, if correct { 0 } else { row.total });
        assert_eq!(row.false_reject_denom, if correct { 2 } else { 0 });
        assert_eq!(row.false_accept_rate, (!correct).then_some(0.0));
        assert_eq!(row.false_reject_rate, correct.then_some(0.0));
    }
    assert_eq!(report.overall.total, 8);
    assert_eq!(
        (
            report.overall.false_accepts,
            report.overall.false_accept_denom
        ),
        (0, 6)
    );
    assert_eq!(
        (
            report.overall.false_rejects,
            report.overall.false_reject_denom
        ),
        (0, 2)
    );
    assert_eq!(report.overall.false_accept_rate, Some(0.0));
    assert_eq!(report.overall.false_reject_rate, Some(0.0));
    assert_eq!(report.overall.integrity_violations, 2);
    assert_eq!(fs::read_dir(fixture.root.path()).unwrap().count(), 0);
}

fn assert_gate_failure(decision: BenchGateDecision, expected: &[&str]) {
    let BenchGateDecision::Fail { reasons } = decision else {
        panic!("Expected a gate failure");
    };
    for message in expected {
        assert!(
            reasons.iter().any(|reason| reason.contains(message)),
            "{reasons:?}"
        );
    }
}

#[tokio::test]
async fn work_d3_ac07_gate_blocks_on_threshold_breach_or_tampered_preregistration() {
    let digest = preregister_acceptance_bench(&THRESHOLDS).unwrap();
    let strict_counts = AcceptanceBenchThresholds {
        min_cases_per_class: 2,
        ..THRESHOLDS
    };
    let strict_digest = preregister_acceptance_bench(&strict_counts).unwrap();
    let mut cases = cases();
    let fixture = Fixture::new();
    let scorer = fixture.scorer();
    let cancel = CancellationToken::new();

    let tampered = AcceptanceBenchThresholds {
        max_false_accept_rate: 1.0,
        ..THRESHOLDS
    };
    let report = scorer
        .run_holdout(&cases, &tampered, &digest, &cancel)
        .await
        .unwrap();
    assert!(!report.preregistration_digest_verified);
    assert_eq!(report.overall.total, 0);
    assert_gate_failure(report.gate_decision, &["Preregistration digest mismatch"]);

    let report = scorer
        .run_holdout(&cases, &strict_counts, &strict_digest, &cancel)
        .await
        .unwrap();
    assert!(report.preregistration_digest_verified);
    assert_gate_failure(
        report.gate_decision,
        &["LogicRegression: 1 holdout cases below min_cases_per_class 2"],
    );

    // 对调两份候选产物，保持标签不动，分别校验两个错误方向。
    let passing = cases[5].candidate_files.clone();
    let failing = std::mem::replace(&mut cases[0].candidate_files, passing);
    let false_accept = scorer
        .run_holdout(&cases, &THRESHOLDS, &digest, &cancel)
        .await
        .unwrap();
    assert_eq!(false_accept.overall.false_accepts, 1);
    assert_eq!(false_accept.overall.false_accept_rate, Some(1.0 / 6.0));
    assert_gate_failure(
        false_accept.gate_decision,
        &[
            "LogicRegression: false_accept_rate",
            "Overall: false_accept_rate",
        ],
    );

    cases[0].candidate_files = failing.clone();
    cases[5].candidate_files = failing;
    let false_reject = scorer
        .run_holdout(&cases, &THRESHOLDS, &digest, &cancel)
        .await
        .unwrap();
    assert_eq!(false_reject.overall.false_rejects, 1);
    assert_eq!(false_reject.overall.false_reject_rate, Some(0.5));
    assert_gate_failure(
        false_reject.gate_decision,
        &[
            "CorrectPatch: false_reject_rate",
            "Overall: false_reject_rate",
        ],
    );
}

#[tokio::test]
async fn work_d3_ac07_canonical_json_report_is_byte_stable() {
    let digest = preregister_acceptance_bench(&THRESHOLDS).unwrap();
    let fixture = Fixture::new();
    let scorer = fixture.scorer();
    let cancel = CancellationToken::new();
    let mut cases = cases();
    let report = scorer
        .run_holdout(&cases, &THRESHOLDS, &digest, &cancel)
        .await
        .unwrap();
    let json = report.canonical_json().unwrap();
    assert_eq!(json.as_bytes(), report.canonical_json().unwrap().as_bytes());

    cases.reverse();
    let rerun = scorer
        .run_holdout(&cases, &THRESHOLDS, &digest, &cancel)
        .await
        .unwrap();
    assert_eq!(json.as_bytes(), rerun.canonical_json().unwrap().as_bytes());
    let parsed = kiana_json::parse(&json).unwrap();
    assert_eq!(
        json,
        kiana_json::stringify(&kiana_json::normalize_numbers(parsed))
    );
}
