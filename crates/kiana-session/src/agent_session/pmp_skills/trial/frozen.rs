//! Host-owned, deterministic verification of a captured plan response.
//!
//! Both arms must use the same task and expectations. The protected suite
//! includes both, so mixing different tasks or checks changes the suite digest.
//! Each arm owns its verifier inputs and work root; keep its verifier alive
//! until the pair has been submitted to `record_verifier_trial`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::work_d0::{CandidateRevision, IntentRevision, WorkUid};
use crate::work_d3::types::{
    IndependentVerifier, VerificationReceipt, VerificationRequest, VerifierError,
    VerifierProfileDigest,
};
use crate::work_d3::verifier::{
    HostSuiteRunner, IndependentHostVerifier, RawSuiteExecution, SuiteExitClassification,
    VerificationInputs,
};
use crate::work_d3::workspace::{
    ArtifactBlobs, ArtifactEntry, BaseFiles, EnvironmentFingerprint, FrozenManifest, FrozenSpec,
    MaterializedWorkspace, TestSuiteManifest, baseline_digest,
};

const CHECK_ID: &str = "pmp-plan-json-v1";
const COMMAND: &str = "kiana-pmp-plan-check-v1";
const EXPECTATIONS: &str = "expected.json";
const PLAN: &str = "plan.json";
const ARM: &str = "arm.txt";

#[derive(Serialize, Deserialize)]
struct Expectations {
    task: String,
    expected: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    // The typed field rejects non-strings, missing/duplicate `steps`, and non-arrays.
    steps: Vec<String>,
}

/// The runner reads the materialized files, not the originally supplied answer.
struct PlanRunner {
    task: String,
}

#[async_trait(?Send)]
impl HostSuiteRunner for PlanRunner {
    async fn run(
        &self,
        workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        _environment: &EnvironmentFingerprint,
        cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError> {
        if cancel.is_cancelled() {
            return Err(VerifierError::Cancelled);
        }
        // The command/check are fixed host code, never read as executable candidate input.
        let suite_matches = suite.trusted_command.len() == 1
            && suite.trusted_command[0] == COMMAND
            && suite.required_check_ids.len() == 1
            && suite.required_check_ids[0] == CHECK_ID;
        let pass = suite_matches
            && fs::read(workspace.root().join(EXPECTATIONS))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Expectations>(&bytes).ok())
                .filter(|expectations| expectations.task == self.task)
                .and_then(|expectations| {
                    fs::read(workspace.root().join(PLAN))
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Plan>(&bytes).ok())
                        .map(|plan| plan_matches(&plan.steps, &expectations.expected))
                })
                .unwrap_or(false);
        Ok(RawSuiteExecution {
            exit_code: Some(if pass { 0 } else { 1 }),
            exit_classification: SuiteExitClassification::Exited,
            observed_check_ids: vec![CHECK_ID.to_owned()],
            stdout_stderr_log: if pass {
                b"plan check passed\n"
            } else {
                b"plan check failed\n"
            }
            .to_vec(),
        })
    }
}

/// Only the exact approved action identifiers count. A negated sentence,
/// repeated action or extra instruction must not satisfy a machine check.
fn plan_matches(steps: &[String], expected: &[String]) -> bool {
    steps == expected && steps.iter().collect::<BTreeSet<_>>().len() == steps.len()
}

/// Describe only the verifier-owned steps. Never quote arbitrary answer text,
/// e.g. a malformed model reply containing terminal escapes.
pub(super) fn deviation(text: &str, expected: &[&str]) -> Option<String> {
    let Ok(plan) = serde_json::from_str::<Plan>(text) else {
        return Some("计划格式无效".into());
    };
    let missing = expected
        .iter()
        .copied()
        .filter(|&step| !plan.steps.iter().any(|s| s == step))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        Some(format!("缺少 {}", missing.join("、")))
    } else if plan
        .steps
        .iter()
        .map(String::as_str)
        .ne(expected.iter().copied())
    {
        Some("动作顺序、额外步骤或重复项不符".into())
    } else {
        None
    }
}

/// Stable inputs for one arm. Keep the returned verifier alive while using its receipt.
pub(super) struct FrozenRun {
    base: BaseFiles,
    artifacts: FrozenManifest,
    blobs: ArtifactBlobs,
    spec: FrozenSpec,
    suite: TestSuiteManifest,
    suite_blobs: ArtifactBlobs,
    environment: EnvironmentFingerprint,
    profile: VerifierProfileDigest,
    root: TempDir,
    runner: PlanRunner,
    request: VerificationRequest,
}

impl FrozenRun {
    /// `baseline` requires no revision; `candidate` requires the skill's frozen
    /// `evaluation_revision()`. Different arm labels produce different manifests
    /// even when both answers are byte-identical.
    pub(super) fn new(
        task: &str,
        arm: &str,
        answer: &str,
        expected: &[&str],
        candidate_revision: Option<CandidateRevision>,
    ) -> Result<Self, String> {
        let work = WorkUid::new(task)?;
        let candidate = match (arm, candidate_revision) {
            ("baseline", None) => CandidateRevision::new("pmp-plan-baseline")?,
            ("candidate", Some(candidate))
                if !candidate.as_str().trim().is_empty()
                    && candidate.as_str() != "pmp-plan-baseline" =>
            {
                candidate
            }
            _ => return Err("invalid arm or candidate revision".into()),
        };
        if expected.is_empty() || expected.iter().any(|item| item.trim().is_empty()) {
            return Err("expected checks must be nonempty".into());
        }
        let expectations = kiana_json::stringify_native(
            &serde_json::to_value(&Expectations {
                task: task.to_owned(),
                expected: expected.iter().map(|item| (*item).to_owned()).collect(),
            })
            .map_err(|e| e.to_string())?,
        )
        .into_bytes();
        let test_entry = ArtifactEntry::from_bytes(EXPECTATIONS, &expectations, false);
        let suite = TestSuiteManifest::new(
            BTreeMap::from([(test_entry.rel_path.clone(), test_entry.clone())]),
            vec![CHECK_ID.to_owned()],
            vec![COMMAND.to_owned()],
        )
        .map_err(|e| e.to_string())?;
        let suite_blobs = ArtifactBlobs::from([(test_entry.sha256.clone(), expectations)]);
        let plan = ArtifactEntry::from_bytes(PLAN, answer.as_bytes(), false);
        let arm_entry = ArtifactEntry::from_bytes(ARM, arm.as_bytes(), false);
        let artifacts = FrozenManifest::new(BTreeMap::from([
            (plan.rel_path.clone(), plan.clone()),
            (arm_entry.rel_path.clone(), arm_entry.clone()),
        ]))
        .map_err(|e| e.to_string())?;
        let blobs = ArtifactBlobs::from([
            (plan.sha256.clone(), answer.as_bytes().to_vec()),
            (arm_entry.sha256.clone(), arm.as_bytes().to_vec()),
        ]);
        let base = BaseFiles::new();
        let spec =
            FrozenSpec::new(IntentRevision(1), BTreeMap::new()).map_err(|e| e.to_string())?;
        let environment =
            EnvironmentFingerprint::new("host", "portable", "pmp-plan-v1", BTreeMap::new());
        let profile = VerifierProfileDigest::from_bytes(b"pmp-plan-verifier-v1");
        let request = VerificationRequest {
            work,
            candidate,
            artifacts: artifacts.digest.clone(),
            spec: spec.digest.clone(),
            intent: spec.intent,
            base: baseline_digest(&base, &CancellationToken::new()).map_err(|e| e.to_string())?,
            suite: suite.digest.clone(),
            profile: profile.clone(),
            environment: environment.digest.clone(),
        };
        Ok(Self {
            base,
            artifacts,
            blobs,
            spec,
            suite,
            suite_blobs,
            environment,
            profile,
            root: tempfile::tempdir().map_err(|e| e.to_string())?,
            runner: PlanRunner {
                task: task.to_owned(),
            },
            request,
        })
    }

    pub(super) fn request(&self) -> &VerificationRequest {
        &self.request
    }

    pub(super) fn verifier(&self) -> IndependentHostVerifier<'_> {
        IndependentHostVerifier::new(
            VerificationInputs {
                base_files: &self.base,
                candidate: &self.artifacts,
                candidate_blobs: &self.blobs,
                spec: &self.spec,
                suite: &self.suite,
                test_blobs: &self.suite_blobs,
                profile: &self.profile,
                environment: &self.environment,
                work_root: self.root.path(),
            },
            &self.runner,
        )
    }

    /// Pass in the same verifier later to the skill trial gate; do not drop it.
    pub(super) async fn verify(
        &self,
        verifier: &IndependentHostVerifier<'_>,
    ) -> Result<VerificationReceipt, String> {
        verifier
            .verify(self.request.clone(), &CancellationToken::new())
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_d0::verification::VerificationOutcome;

    #[test]
    fn only_json_ordered_nonduplicated_steps_pass() {
        let expected = vec!["scan".to_string(), "test".to_string()];
        let parse = |s: &str| serde_json::from_str::<Plan>(s).ok();
        assert!(plan_matches(
            &parse(r#"{"steps":["scan","test"]}"#).unwrap().steps,
            &expected
        ));
        assert!(!plan_matches(
            &parse(r#"{"steps":["test","scan"]}"#).unwrap().steps,
            &expected
        ));
        assert!(!plan_matches(
            &parse(r#"{"steps":["scan","scan","test"]}"#).unwrap().steps,
            &expected
        ));
        assert!(parse(r#"{"steps":["scan",4]}"#).is_none());
        assert!(parse(r#"{"steps":[],"steps":[]}"#).is_none());
        assert!(parse("{\"steps\":[]} trailing").is_none());
        assert!(parse("prefix {\"steps\":[]}").is_none());
    }

    #[tokio::test]
    async fn verifies_disk_json_with_arm_and_task_binding() {
        let expected = ["scan", "test"];
        let answer = r#"{"steps":["scan", "test"]}"#;
        let base = FrozenRun::new("work-a", "baseline", answer, &expected, None).unwrap();
        let trial = FrozenRun::new(
            "work-a",
            "candidate",
            answer,
            &expected,
            Some(CandidateRevision::new("card-v1").unwrap()),
        )
        .unwrap();
        assert_eq!(base.request.suite, trial.request.suite);
        assert_eq!(base.request.spec, trial.request.spec);
        assert_ne!(base.request.artifacts, trial.request.artifacts);
        let verifier = base.verifier();
        let receipt = base.verify(&verifier).await.unwrap();
        assert!(matches!(
            receipt.outcome,
            VerificationOutcome::Passed { .. }
        ));
        let invalid = FrozenRun::new("work-a", "baseline", "{bad", &expected, None).unwrap();
        let invalid_verifier = invalid.verifier();
        let receipt = invalid.verify(&invalid_verifier).await.unwrap();
        assert!(matches!(
            receipt.outcome,
            VerificationOutcome::Failed { .. }
        ));
        let other = FrozenRun::new("work-b", "baseline", answer, &expected, None).unwrap();
        assert_ne!(base.request.suite, other.request.suite);
        let changed = FrozenRun::new("work-a", "baseline", answer, &["scan"], None).unwrap();
        assert_ne!(base.request.suite, changed.request.suite);
    }
}
