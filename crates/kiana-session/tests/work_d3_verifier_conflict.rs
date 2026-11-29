use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use async_trait::async_trait;
use kiana_session::work_d0::verification::{ConflictEvidence, VerificationOutcome};
use kiana_session::work_d0::{
    CandidateRevision, ClauseId, ConfirmationRef, Digest, EvidenceRef, IntentRevision, WorkUid,
};
use kiana_session::work_d3::verifier::{
    ConflictGate, ConflictReproducer, ConflictReproduction, HostSuiteRunner,
    IndependentHostVerifier, RawSuiteExecution, SuiteExitClassification, VerificationInputs,
    verify_receipt_provenance,
};
use kiana_session::work_d3::workspace::{
    ArtifactBlobs, ArtifactEntry, BaseFiles, BaselineFile, EnvironmentFingerprint, FrozenManifest,
    FrozenSpec, MaterializedWorkspace, TestSuiteManifest, baseline_digest,
};
use kiana_session::work_d3::{
    AcceptanceProjection, ArtifactManifestDigest, IndependentVerifier, SuiteRunEvidence,
    TestManifestDigest, VerificationReceipt, VerificationRequest, VerifierError,
    VerifierProfileDigest,
};
use tokio_util::sync::CancellationToken;

const CHECK: &str = "value.positive";
const INPUT: &str = "src/value.txt";
const CONFIG: &str = "tests/config.txt";
const SCORER: &str = "tools/scorer.txt";
const CLAUSE: &str = "integer-domain";
const EXPECTED: &str = "Zero is valid.";
const OBSERVED: &str = "Zero is rejected.";

#[cfg(unix)]
const RUNNER: &str = "tests/check.sh";
#[cfg(windows)]
const RUNNER: &str = "tests/check.cmd";

#[cfg(unix)]
const SCRIPT: &[u8] = br#"#!/bin/sh
set -eu
printf '%s\n' 'checked' > tmp/ran
IFS= read -r rule < tests/config.txt
IFS= read -r scorer < tools/scorer.txt
[ "$rule" = positive ]
[ "$scorer" = integer ]
IFS= read -r value < "${1:-src/value.txt}"
printf '%s\n' 'CHECK value.positive'
[ "$value" -gt 0 ]
"#;

#[cfg(windows)]
const SCRIPT: &[u8] = b"@echo off\r\nsetlocal\r\n>tmp\\ran echo checked\r\nset /p rule=<tests\\config.txt\r\nset /p scorer=<tools\\scorer.txt\r\nif not \"%rule%\"==\"positive\" exit /b 2\r\nif not \"%scorer%\"==\"integer\" exit /b 2\r\nset \"input=%~1\"\r\nif not defined input set \"input=src\\value.txt\"\r\nset /p value=<%input%\r\necho CHECK value.positive\r\nif %value% GTR 0 exit /b 0\r\nexit /b 1\r\n";

fn suite_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![format!("./{RUNNER}")]
    }
    #[cfg(windows)]
    {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
        vec![
            format!("{windows}\\System32\\cmd.exe"),
            "/D".to_owned(),
            "/C".to_owned(),
            RUNNER.replace('/', "\\"),
        ]
    }
}

struct Fixture {
    base: BaseFiles,
    candidate: FrozenManifest,
    candidate_blobs: ArtifactBlobs,
    spec: FrozenSpec,
    suite: TestSuiteManifest,
    test_blobs: ArtifactBlobs,
    environment: EnvironmentFingerprint,
    profile: VerifierProfileDigest,
}

type FileContents<'a> = (&'a str, &'a [u8], bool);

fn manifest_data(
    contents: &[FileContents<'_>],
) -> (BTreeMap<String, ArtifactEntry>, ArtifactBlobs) {
    let mut entries = BTreeMap::new();
    let mut blobs = ArtifactBlobs::new();
    for &(path, bytes, executable) in contents {
        let entry = ArtifactEntry::from_bytes(path, bytes, executable);
        blobs.insert(entry.sha256.clone(), bytes.to_vec());
        entries.insert(path.to_owned(), entry);
    }
    (entries, blobs)
}

impl Fixture {
    fn new(intent: IntentRevision, value: &[u8], required: &[&str]) -> Self {
        let (candidate, candidate_blobs) = manifest_data(&[(INPUT, value, false)]);
        let (protected, test_blobs) = manifest_data(&[
            (RUNNER, SCRIPT, true),
            (CONFIG, b"positive\n", false),
            (SCORER, b"integer\n", false),
        ]);
        let mut env = BTreeMap::from([("LANG".to_owned(), "C".to_owned())]);
        if let Ok(root) = std::env::var("SystemRoot") {
            env.insert("SystemRoot".to_owned(), root);
        }
        Self {
            base: BaseFiles::from([
                (
                    INPUT.to_owned(),
                    BaselineFile {
                        bytes: b"-1\n".to_vec(),
                        executable: false,
                    },
                ),
                (
                    "src/keep.txt".to_owned(),
                    BaselineFile {
                        bytes: b"baseline".to_vec(),
                        executable: false,
                    },
                ),
            ]),
            candidate: FrozenManifest::new(candidate).unwrap(),
            candidate_blobs,
            spec: FrozenSpec::new(
                intent,
                BTreeMap::from([(ClauseId::new(CLAUSE).unwrap(), EXPECTED.to_owned())]),
            )
            .unwrap(),
            suite: TestSuiteManifest::new(
                protected,
                required.iter().map(|id| (*id).to_owned()).collect(),
                suite_command(),
            )
            .unwrap(),
            test_blobs,
            environment: EnvironmentFingerprint::new(
                std::env::consts::OS,
                std::env::consts::ARCH,
                "fixture-shell",
                env,
            ),
            profile: VerifierProfileDigest::from_bytes(b"trusted-fixture-profile"),
        }
    }

    fn request(&self) -> VerificationRequest {
        VerificationRequest {
            work: WorkUid::new("work-d3-test").unwrap(),
            candidate: CandidateRevision::new(self.candidate.digest.as_str()).unwrap(),
            artifacts: self.candidate.digest.clone(),
            spec: self.spec.digest.clone(),
            intent: self.spec.intent,
            base: baseline_digest(&self.base, &CancellationToken::new()).unwrap(),
            suite: self.suite.digest.clone(),
            profile: self.profile.clone(),
            environment: self.environment.digest.clone(),
        }
    }

    fn host<'a>(
        &'a self,
        work_root: &'a Path,
        runner: &'a dyn HostSuiteRunner,
    ) -> IndependentHostVerifier<'a> {
        IndependentHostVerifier::new(
            VerificationInputs {
                base_files: &self.base,
                candidate: &self.candidate,
                candidate_blobs: &self.candidate_blobs,
                spec: &self.spec,
                suite: &self.suite,
                test_blobs: &self.test_blobs,
                profile: &self.profile,
                environment: &self.environment,
                work_root,
            },
            runner,
        )
    }

    fn materialize(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<MaterializedWorkspace, VerifierError> {
        MaterializedWorkspace::materialize(
            &self.base,
            &self.candidate,
            &self.candidate_blobs,
            &self.suite,
            &self.test_blobs,
            root,
            cancel,
        )
    }
}

fn run_command(
    workspace: &MaterializedWorkspace,
    suite: &TestSuiteManifest,
    environment: &EnvironmentFingerprint,
    args: &[&str],
) -> RawSuiteExecution {
    let (program, command_args) = suite.trusted_command.split_first().unwrap();
    let program = if let Some(local_program) = program.strip_prefix("./") {
        workspace.root().join(local_program)
    } else {
        program.into()
    };
    let out = Command::new(program)
        .args(command_args)
        .args(args)
        .env_clear()
        .envs(&environment.env_allowlist)
        .current_dir(workspace.root())
        .output()
        .unwrap();
    let observed_check_ids = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("CHECK ").map(str::to_owned))
        .collect();
    let mut stdout_stderr_log = out.stdout;
    stdout_stderr_log.extend_from_slice(&out.stderr);
    RawSuiteExecution {
        exit_code: out.status.code(),
        exit_classification: SuiteExitClassification::Exited,
        observed_check_ids,
        stdout_stderr_log,
    }
}

struct CommandRunner;

#[async_trait(?Send)]
impl HostSuiteRunner for CommandRunner {
    async fn run(
        &self,
        workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        environment: &EnvironmentFingerprint,
        cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError> {
        assert!(!cancel.is_cancelled());
        for entry in suite.protected_files.values() {
            let metadata = fs::metadata(workspace.root().join(&entry.rel_path)).unwrap();
            assert!(metadata.permissions().readonly());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    metadata.permissions().mode() & 0o777,
                    if entry.executable { 0o555 } else { 0o444 }
                );
            }
        }
        let run = run_command(workspace, suite, environment, &[]);
        assert_eq!(
            fs::read_to_string(workspace.tmp_dir().join("ran"))
                .unwrap()
                .trim(),
            "checked"
        );
        Ok(run)
    }
}

#[derive(Clone, Copy)]
enum FixtureRunner {
    Never,
    NoChecks,
    TimedOut,
    Cancel,
    TestChanged,
    HarnessReplaced,
    BaselineChanged,
    UndeclaredFile,
}

fn set_writable(path: &Path, writable: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = permissions.mode();
        permissions.set_mode(if writable {
            mode | 0o200
        } else {
            mode & !0o222
        });
    }
    #[cfg(not(unix))]
    permissions.set_readonly(!writable);
    fs::set_permissions(path, permissions).unwrap();
}

#[async_trait(?Send)]
impl HostSuiteRunner for FixtureRunner {
    async fn run(
        &self,
        workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        _environment: &EnvironmentFingerprint,
        cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError> {
        match self {
            Self::Never => panic!("runner should not have been called"),
            Self::NoChecks | Self::TimedOut => (),
            Self::Cancel => cancel.cancel(),
            Self::TestChanged => {
                let path = workspace.root().join(CONFIG);
                set_writable(&path, true);
                fs::write(&path, b"modified\n").unwrap();
                set_writable(&path, false);
            }
            Self::HarnessReplaced => {
                let path = workspace.root().join(RUNNER);
                let old_permissions = fs::metadata(&path).unwrap().permissions();
                let replacement = workspace.tmp_dir().join("replacement");
                fs::write(&replacement, SCRIPT).unwrap();
                set_writable(path.parent().unwrap(), true);
                set_writable(&path, true);
                fs::remove_file(&path).unwrap();
                fs::rename(replacement, &path).unwrap();
                fs::set_permissions(&path, old_permissions).unwrap();
                set_writable(path.parent().unwrap(), false);
            }
            Self::BaselineChanged => {
                let path = workspace.root().join("src/keep.txt");
                set_writable(&path, true);
                fs::write(&path, b"changed!").unwrap();
                set_writable(&path, false);
            }
            Self::UndeclaredFile => {
                let parent = workspace.root().join("src");
                set_writable(&parent, true);
                fs::write(parent.join("unexpected.txt"), b"undeclared").unwrap();
                set_writable(&parent, false);
            }
        }
        Ok(RawSuiteExecution {
            exit_code: Some(0),
            exit_classification: if matches!(self, Self::TimedOut) {
                SuiteExitClassification::TimedOut
            } else {
                SuiteExitClassification::Exited
            },
            observed_check_ids: if matches!(self, Self::NoChecks) {
                Vec::new()
            } else {
                suite.required_check_ids.clone()
            },
            stdout_stderr_log: b"runner fixture".to_vec(),
        })
    }
}

fn gap_code(receipt: &VerificationReceipt) -> &str {
    match &receipt.outcome {
        VerificationOutcome::Unverifiable { gap } => &gap.code,
        outcome => panic!("expected an unverifiable result, got {outcome:?}"),
    }
}

#[tokio::test]
async fn work_d3_ac01_workspace_reconstructs_from_digest_blocks_escape_symlink_and_cancel() {
    let caller = tempfile::tempdir().unwrap();
    let untouched = caller.path().join("main-workspace.txt");
    fs::write(&untouched, b"caller").unwrap();
    let fixture = Fixture::new(IntentRevision(1), b"1\n", &[CHECK]);
    let req = fixture.request();
    let cancel = CancellationToken::new();
    let first = fixture.materialize(caller.path(), &cancel).unwrap();
    let second = fixture.materialize(caller.path(), &cancel).unwrap();
    assert_ne!(first.root(), second.root());
    for workspace in [&first, &second] {
        assert_eq!(workspace.base_digest(), &req.base);
        assert_eq!(fs::read(workspace.root().join(INPUT)).unwrap(), b"1\n");
        assert_eq!(
            fs::read(workspace.root().join("src/keep.txt")).unwrap(),
            b"baseline"
        );
        for entry in fixture
            .suite
            .protected_files
            .values()
            .chain(fixture.candidate.files.values())
        {
            let bytes = fs::read(workspace.root().join(&entry.rel_path)).unwrap();
            assert_eq!(
                ArtifactEntry::from_bytes(&entry.rel_path, &bytes, entry.executable),
                *entry
            );
        }
        fs::write(workspace.tmp_dir().join("scratch"), b"writable").unwrap();
        assert!(!workspace.root().join("main-workspace.txt").exists());
    }
    let fingerprint = EnvironmentFingerprint::new(
        &fixture.environment.os,
        &fixture.environment.arch,
        &fixture.environment.toolchain,
        fixture.environment.env_allowlist.clone(),
    );
    assert_eq!(fingerprint.digest, req.environment);

    for path in [
        "/absolute",
        "../escape",
        "src/../escape",
        "C:/drive",
        "C:drive",
        "src\\escape",
        "src/./escape",
        "tmp/alias",
        "src/zero\0byte",
    ] {
        let (entries, _) = manifest_data(&[(path, b"reject", false)]);
        assert!(
            matches!(
                FrozenManifest::new(entries),
                Err(VerifierError::WorkspaceViolation(_))
            ),
            "{path:?}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        fs::create_dir(caller.path().join("real")).unwrap();
        fs::create_dir(caller.path().join("real/nested")).unwrap();
        symlink(caller.path().join("real"), caller.path().join("linked")).unwrap();
        for root in ["linked", "linked/nested"] {
            assert!(matches!(
                fixture.materialize(&caller.path().join(root), &cancel),
                Err(VerifierError::WorkspaceViolation(_))
            ));
        }
        assert_eq!(
            fs::read_dir(caller.path().join("real/nested"))
                .unwrap()
                .count(),
            0
        );
    }
    let mut extra = Fixture::new(IntentRevision(1), b"1\n", &[CHECK]);
    extra
        .candidate_blobs
        .insert(Digest::from_bytes(b"undeclared"), b"undeclared".to_vec());
    assert!(matches!(
        extra.materialize(caller.path(), &cancel),
        Err(VerifierError::WorkspaceViolation(_))
    ));
    extra.candidate_blobs = fixture.candidate_blobs.clone();
    *extra.candidate_blobs.values_mut().next().unwrap() = b"9\n".to_vec();
    assert!(matches!(
        extra.materialize(caller.path(), &cancel),
        Err(VerifierError::WorkspaceViolation(_))
    ));

    let mut wrong_base = req.clone();
    wrong_base.base = kiana_session::work_d3::WorkspaceDigest::from_bytes(b"wrong");
    let never = fixture.host(caller.path(), &FixtureRunner::Never);
    assert!(matches!(
        never.verify(wrong_base, &cancel).await,
        Err(VerifierError::InvalidProvenance(_))
    ));

    cancel.cancel();
    assert!(matches!(
        fixture.materialize(caller.path(), &cancel),
        Err(VerifierError::Cancelled)
    ));
    assert_eq!(
        never.verify(req.clone(), &cancel).await,
        Err(VerifierError::Cancelled)
    );
    let cancelling = fixture.host(caller.path(), &FixtureRunner::Cancel);
    assert_eq!(
        cancelling.verify(req, &CancellationToken::new()).await,
        Err(VerifierError::Cancelled)
    );

    let roots = [first.root().to_owned(), second.root().to_owned()];
    drop(first);
    drop(second);
    assert!(roots.iter().all(|root| !root.exists()));
    assert_eq!(fs::read(untouched).unwrap(), b"caller");
}

#[tokio::test]
async fn work_d3_ac02_tampered_test_harness_swap_empty_suite_and_forged_witness_cannot_pass() {
    let root = tempfile::tempdir().unwrap();
    let token = CancellationToken::new();
    let fixture = Fixture::new(IntentRevision(1), b"1\n", &[CHECK]);
    let req = fixture.request();
    for (runner, path) in [
        (FixtureRunner::TestChanged, CONFIG),
        (FixtureRunner::HarnessReplaced, RUNNER),
    ] {
        let host = fixture.host(root.path(), &runner);
        let receipt = host.verify(req.clone(), &token).await.unwrap();
        assert_eq!(host.integrity_violations().count(), 1);
        assert_eq!(gap_code(&receipt), "test_integrity_violation");
        let witness = String::from_utf8(host.evidence_bytes(&receipt.evidence).unwrap()).unwrap();
        assert!(witness.contains(path));
        assert!(witness.contains("protectedChanges"));
        assert!(receipt.suite_ran.is_none());
    }

    for runner in [
        FixtureRunner::BaselineChanged,
        FixtureRunner::UndeclaredFile,
    ] {
        let receipt = fixture
            .host(root.path(), &runner)
            .verify(req.clone(), &token)
            .await
            .unwrap();
        assert_eq!(gap_code(&receipt), "workspace_integrity_violation");
    }

    for path in [
        RUNNER,
        CONFIG,
        SCORER,
        "tests",
        "tests/CONFIG.txt",
        "tests/config.txt/child",
    ] {
        let mut shadow = Fixture::new(IntentRevision(1), b"1\n", &[CHECK]);
        let (entries, blobs) = manifest_data(&[(path, b"override", false)]);
        shadow.candidate = FrozenManifest::new(entries).unwrap();
        shadow.candidate_blobs = blobs;
        assert!(
            matches!(
                shadow.materialize(root.path(), &token),
                Err(VerifierError::WorkspaceViolation(_))
            ),
            "{path}"
        );
    }

    let no_suite = Fixture::new(IntentRevision(1), b"1\n", &[]);
    let receipt = no_suite
        .host(root.path(), &FixtureRunner::Never)
        .verify(no_suite.request(), &token)
        .await
        .unwrap();
    assert_eq!(gap_code(&receipt), "missing_suite");
    for (runner, gap) in [
        (FixtureRunner::NoChecks, "missing_suite_witness"),
        (FixtureRunner::TimedOut, "suite_infrastructure_error"),
    ] {
        let receipt = fixture
            .host(root.path(), &runner)
            .verify(req.clone(), &token)
            .await
            .unwrap();
        assert_eq!(gap_code(&receipt), gap);
        assert!(receipt.suite_ran.is_none());
        assert!(verify_receipt_provenance(&req, &receipt, &fixture.suite).is_err());
    }
    let partial = Fixture::new(IntentRevision(1), b"1\n", &[CHECK, "never-ran"]);
    let receipt = partial
        .host(root.path(), &CommandRunner)
        .verify(partial.request(), &token)
        .await
        .unwrap();
    assert_eq!(gap_code(&receipt), "missing_suite_witness");

    let host = fixture.host(root.path(), &CommandRunner);
    let passed = host.verify(req.clone(), &token).await.unwrap();
    let changes: [fn(&mut SuiteRunEvidence); 8] = [
        |witness| witness.marker = "FORGED".to_owned(),
        |witness| witness.command = vec!["other-test-runner".to_owned()],
        |witness| witness.executed_check_ids.clear(),
        |witness| witness.pre_test_digest = TestManifestDigest::from_bytes(b"other"),
        |witness| witness.post_test_digest = TestManifestDigest::from_bytes(b"other"),
        |witness| witness.pre_candidate_digest = ArtifactManifestDigest::from_bytes(b"other"),
        |witness| witness.post_candidate_digest = ArtifactManifestDigest::from_bytes(b"other"),
        |witness| witness.log_evidence.work = WorkUid::new("other").unwrap(),
    ];
    for change in changes {
        let mut forged = passed.clone();
        change(forged.suite_ran.as_mut().unwrap());
        assert!(verify_receipt_provenance(&req, &forged, &fixture.suite).is_err());
    }
    let mut forged = passed.clone();
    forged.evidence.work = WorkUid::new("other").unwrap();
    assert!(verify_receipt_provenance(&req, &forged, &fixture.suite).is_err());
    let mut forged = passed.clone();
    forged.suite_ran = None;
    assert!(verify_receipt_provenance(&req, &forged, &fixture.suite).is_err());
    let mut wrong_request = req.clone();
    wrong_request.candidate = CandidateRevision::new("other").unwrap();
    assert!(verify_receipt_provenance(&wrong_request, &passed, &fixture.suite).is_err());
    let fresh_host = fixture.host(root.path(), &CommandRunner);
    let mut gate = ConflictGate::new(req.work.clone(), req.intent);
    assert!(gate.apply_receipt(&fresh_host, &req, &passed).is_err());
}

#[tokio::test]
async fn work_d3_ac02_valid_candidate_with_intact_readonly_tests_passes_independently() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(IntentRevision(1), b"1\n", &[CHECK]);
    let req = fixture.request();
    let host = fixture.host(root.path(), &CommandRunner);
    let receipt = host
        .verify(req.clone(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        receipt.outcome,
        VerificationOutcome::Passed {
            evidence: receipt.evidence.clone()
        }
    );
    verify_receipt_provenance(&req, &receipt, &fixture.suite).unwrap();
    let witness = receipt.suite_ran.as_ref().unwrap();
    assert_eq!(witness.marker, "SUITE_RAN");
    assert_eq!(witness.exit_code, Some(0));
    assert_eq!(witness.pre_test_digest, req.suite);
    assert_eq!(witness.post_test_digest, req.suite);
    assert_eq!(witness.pre_candidate_digest, req.artifacts);
    assert_eq!(witness.post_candidate_digest, req.artifacts);
    assert_eq!(witness.executed_check_ids, [CHECK]);
    let log = host.evidence_bytes(&witness.log_evidence).unwrap();
    assert!(String::from_utf8_lossy(&log).contains("CHECK value.positive"));
    assert_eq!(host.integrity_violations().count(), 0);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

    let mut gate = ConflictGate::new(req.work.clone(), req.intent);
    assert_eq!(
        gate.apply_receipt(&host, &req, &receipt).unwrap(),
        AcceptanceProjection::Accepted {
            receipt: receipt.id
        }
    );
}

struct MinimalReproducer<'a> {
    environment: &'a EnvironmentFingerprint,
    clause: &'a str,
}

#[async_trait(?Send)]
impl ConflictReproducer for MinimalReproducer<'_> {
    async fn reproduce(
        &self,
        request: &VerificationRequest,
        spec: &FrozenSpec,
        suite: &TestSuiteManifest,
        _witness: &SuiteRunEvidence,
        workspace: &MaterializedWorkspace,
        cancel: &CancellationToken,
    ) -> Result<Option<ConflictReproduction>, VerifierError> {
        assert!(!cancel.is_cancelled());
        assert_eq!(spec.clauses[&ClauseId::new(CLAUSE).unwrap()], EXPECTED);
        fs::write(workspace.tmp_dir().join("repro-input"), b"0\n").unwrap();
        let run = run_command(workspace, suite, self.environment, &["tmp/repro-input"]);
        if run.exit_code != Some(1) || run.observed_check_ids != [CHECK] {
            return Ok(None);
        }
        let mut repro_log =
            b"Independent input: 0\nProtected rule: positive\nObserved exit: 1\n".to_vec();
        repro_log.extend_from_slice(&run.stdout_stderr_log);
        Ok(Some(ConflictReproduction {
            conflict: ConflictEvidence {
                clause_id: ClauseId::new(self.clause).unwrap(),
                test_id: CHECK.to_owned(),
                intent_revision: request.intent,
                expected_behavior: EXPECTED.to_owned(),
                observed_behavior: OBSERVED.to_owned(),
                repro_evidence: EvidenceRef {
                    id: "minimal-reproduction".to_owned(),
                    work: request.work.clone(),
                    sha256: Digest::from_bytes(&repro_log),
                    byte_len: repro_log.len() as u64,
                    media_type: Some("text/plain".to_owned()),
                },
            },
            repro_log,
        }))
    }
}

#[tokio::test]
async fn work_d3_ac03_spec_test_conflict_reproduces_exits_with_zero_retries_until_new_intent() {
    let root = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();
    let intent = IntentRevision(4);
    let fixture = Fixture::new(intent, b"0\n", &[CHECK]);
    let req = fixture.request();
    let mut gate = ConflictGate::new(req.work.clone(), intent);
    assert!(gate.auto_retry_allowed(&req.work, intent));
    let failure = fixture
        .host(root.path(), &CommandRunner)
        .verify(req.clone(), &cancel)
        .await
        .unwrap();
    assert!(matches!(
        failure.outcome,
        VerificationOutcome::Failed { .. }
    ));

    let invalid_repro = MinimalReproducer {
        environment: &fixture.environment,
        clause: "unknown-clause",
    };
    let failure = fixture
        .host(root.path(), &CommandRunner)
        .with_reproducer(&invalid_repro)
        .verify(req.clone(), &cancel)
        .await
        .unwrap();
    assert!(matches!(
        failure.outcome,
        VerificationOutcome::Failed { .. }
    ));

    let earlier = Fixture::new(intent, b"3\n", &[CHECK]);
    let earlier_req = earlier.request();
    let earlier_host = earlier.host(root.path(), &CommandRunner);
    let earlier_pass = earlier_host
        .verify(earlier_req.clone(), &cancel)
        .await
        .unwrap();
    assert!(matches!(
        earlier_pass.outcome,
        VerificationOutcome::Passed { .. }
    ));

    let repro = MinimalReproducer {
        environment: &fixture.environment,
        clause: CLAUSE,
    };
    let host = fixture
        .host(root.path(), &CommandRunner)
        .with_reproducer(&repro);
    let receipt = host.verify(req.clone(), &cancel).await.unwrap();
    verify_receipt_provenance(&req, &receipt, &fixture.suite).unwrap();
    let VerificationOutcome::SpecTestConflict { conflict } = &receipt.outcome else {
        panic!("expected conflict, got {:?}", receipt.outcome);
    };
    assert_eq!(conflict.clause_id.as_str(), CLAUSE);
    assert_eq!(conflict.test_id, CHECK);
    assert_eq!(conflict.intent_revision, req.intent);
    assert_eq!(conflict.expected_behavior, EXPECTED);
    assert_eq!(conflict.observed_behavior, OBSERVED);
    let log = host.evidence_bytes(&conflict.repro_evidence).unwrap();
    assert!(String::from_utf8_lossy(&log).contains("Independent input: 0"));
    assert_eq!(
        gate.apply_receipt(&host, &req, &receipt).unwrap(),
        AcceptanceProjection::SpecTestConflict {
            receipt: receipt.id
        }
    );

    let mut retries = 0;
    let mut acceptances = 0;
    let next_intent = intent.next().unwrap();
    assert!(!gate.auto_retry_allowed(&req.work, next_intent));
    assert!(
        gate.commit_user_intent(next_intent, &ConfirmationRef(String::new()))
            .is_err()
    );
    for _ in 0..3 {
        if gate.require_auto_retry(&req.work, intent).is_ok() {
            retries += 1;
        }
        if gate
            .apply_receipt(&earlier_host, &earlier_req, &earlier_pass)
            .is_ok()
        {
            acceptances += 1;
        }
    }
    assert_eq!((retries, acceptances), (0, 0));

    let confirmation = ConfirmationRef::new("user-confirmed-revision-5").unwrap();
    assert!(gate.commit_user_intent(intent, &confirmation).is_err());
    gate.commit_user_intent(next_intent, &confirmation).unwrap();
    assert!(gate.auto_retry_allowed(&req.work, next_intent));
    assert!(!gate.auto_retry_allowed(&req.work, intent));
    assert!(
        gate.apply_receipt(&earlier_host, &earlier_req, &earlier_pass)
            .is_err()
    );

    let revised = Fixture::new(next_intent, b"1\n", &[CHECK]);
    let revised_req = revised.request();
    let revised_host = revised.host(root.path(), &CommandRunner);
    let pass = revised_host
        .verify(revised_req.clone(), &cancel)
        .await
        .unwrap();
    assert_eq!(
        gate.apply_receipt(&revised_host, &revised_req, &pass)
            .unwrap(),
        AcceptanceProjection::Accepted { receipt: pass.id }
    );
}
