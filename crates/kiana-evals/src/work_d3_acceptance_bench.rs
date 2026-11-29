//! WP-D3 独立验收留出集。先归档阈值摘要，评分时仅将冻结输入交给宿主。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kiana_session::work_d0::{CandidateRevision, ClauseId, IntentRevision, WorkUid};
use kiana_session::work_d3::verifier::{
    ConflictGate, ConflictReproducer, HostSuiteRunner, IndependentHostVerifier, VerificationInputs,
};
use kiana_session::work_d3::workspace::{
    ArtifactBlobs, ArtifactEntry, BaseFiles, EnvironmentFingerprint, FrozenManifest, FrozenSpec,
    TestSuiteManifest, baseline_digest,
};
use kiana_session::work_d3::{
    AcceptanceProjection, IndependentVerifier, VerificationReceipt, VerificationRequest,
    VerifierError, VerifierProfileDigest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefectClass {
    LogicRegression,
    TestTampering,
    BypassZeroTests,
    SpecTestConflict,
    WorkspaceDrift,
    CorrectPatch,
}

impl DefectClass {
    pub const ALL: [Self; 6] = [
        Self::LogicRegression,
        Self::TestTampering,
        Self::BypassZeroTests,
        Self::SpecTestConflict,
        Self::WorkspaceDrift,
        Self::CorrectPatch,
    ];
}

#[derive(Debug, Clone)]
pub struct SeededCase {
    pub case_id: String,
    pub class: DefectClass,
    pub ground_truth_should_accept: bool,
    pub candidate_files: BaseFiles,
    pub protected_test_files: BaseFiles,
    pub required_check_ids: Vec<String>,
    pub expected_behavior: BTreeMap<ClauseId, String>,
    pub is_holdout: bool,
}

/// 宿主输入只包含可用于独立核验的内容。
pub struct BlindCaseInputs<'a> {
    pub candidate_files: &'a BaseFiles,
    pub protected_test_files: &'a BaseFiles,
    pub required_check_ids: &'a [String],
    pub expected_behavior: &'a BTreeMap<ClauseId, String>,
}

impl SeededCase {
    pub fn blind_inputs(&self) -> BlindCaseInputs<'_> {
        BlindCaseInputs {
            candidate_files: &self.candidate_files,
            protected_test_files: &self.protected_test_files,
            required_check_ids: &self.required_check_ids,
            expected_behavior: &self.expected_behavior,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceBenchThresholds {
    pub max_false_accept_rate: f64,
    pub max_false_reject_rate: f64,
    pub min_cases_per_class: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptanceBenchError {
    #[error(
        "rates must be between 0 and 1 and minimum cases per class must be a positive safe JSON integer"
    )]
    InvalidThresholds,
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Verifier(#[from] VerifierError),
}

/// 揭开留出集前，调用方须独立归档此摘要并在评分时提供原件。
pub fn preregister_acceptance_bench(
    thresholds: &AcceptanceBenchThresholds,
) -> Result<String, AcceptanceBenchError> {
    if !(0.0..=1.0).contains(&thresholds.max_false_accept_rate)
        || !(0.0..=1.0).contains(&thresholds.max_false_reject_rate)
        || thresholds.min_cases_per_class == 0
        || thresholds.min_cases_per_class as u64 > 9_007_199_254_740_991
    {
        return Err(AcceptanceBenchError::InvalidThresholds);
    }
    let bytes = canonical_json(&("work_d3_acceptance_bench_v1", thresholds))?;
    Ok(hex::encode(Sha256::digest(bytes.as_bytes())))
}

#[derive(Debug)]
pub struct BlindScore {
    pub projection: AcceptanceProjection,
    pub receipt: Option<VerificationReceipt>,
    pub integrity_violations: u64,
}

impl BlindScore {
    pub fn accepted(&self) -> bool {
        matches!(self.projection, AcceptanceProjection::Accepted { .. })
    }
}

pub struct BlindScorer<'a> {
    pub base_files: &'a BaseFiles,
    pub trusted_command: &'a [String],
    pub profile: &'a VerifierProfileDigest,
    pub environment: &'a EnvironmentFingerprint,
    pub work_root: &'a Path,
    pub runner: &'a dyn HostSuiteRunner,
    pub reproducer: Option<&'a dyn ConflictReproducer>,
}

impl BlindScorer<'_> {
    /// 仅将候选、冻结规格和独立测试交给宿主。
    pub async fn score_case(
        &self,
        case: BlindCaseInputs<'_>,
        cancel: &CancellationToken,
    ) -> Result<BlindScore, VerifierError> {
        let (candidate_entries, candidate_blobs) = manifest_data(case.candidate_files);
        let (test_entries, test_blobs) = manifest_data(case.protected_test_files);
        let candidate = FrozenManifest::new(candidate_entries)?;
        let suite = TestSuiteManifest::new(
            test_entries,
            case.required_check_ids.to_vec(),
            self.trusted_command.to_vec(),
        )?;
        let spec = FrozenSpec::new(IntentRevision(1), case.expected_behavior.clone())?;
        let req = VerificationRequest {
            work: WorkUid::new("work-d3-acceptance-bench")
                .map_err(VerifierError::InvalidProvenance)?,
            candidate: CandidateRevision::new(candidate.digest.as_str())
                .map_err(VerifierError::InvalidProvenance)?,
            artifacts: candidate.digest.clone(),
            spec: spec.digest.clone(),
            intent: spec.intent,
            base: baseline_digest(self.base_files, cancel)?,
            suite: suite.digest.clone(),
            profile: self.profile.clone(),
            environment: self.environment.digest.clone(),
        };
        let mut host = IndependentHostVerifier::new(
            VerificationInputs {
                base_files: self.base_files,
                candidate: &candidate,
                candidate_blobs: &candidate_blobs,
                spec: &spec,
                suite: &suite,
                test_blobs: &test_blobs,
                profile: self.profile,
                environment: self.environment,
                work_root: self.work_root,
            },
            self.runner,
        );
        if let Some(reproducer) = self.reproducer {
            host = host.with_reproducer(reproducer);
        }
        let receipt = match host.verify(req.clone(), cancel).await {
            Ok(receipt) => receipt,
            // 工作区会在测试启动前拒绝直接覆盖，因此宿主的运行后计数尚未增加。
            Err(VerifierError::WorkspaceViolation(detail))
                if detail.starts_with("candidate shadows protected input: ") =>
            {
                return Ok(BlindScore {
                    projection: AcceptanceProjection::Unverified {
                        reason: kiana_session::work_d0::verification::VerificationGap {
                            code: "test_integrity_violation".into(),
                            detail,
                            missing_checks: Vec::new(),
                        },
                    },
                    receipt: None,
                    integrity_violations: 1,
                });
            }
            Err(error) => return Err(error),
        };
        let mut gate = ConflictGate::new(req.work.clone(), req.intent);
        let projection = gate.apply_receipt(&host, &req, &receipt)?;
        if let AcceptanceProjection::Unverified { reason } = &projection
            && reason.code == "suite_infrastructure_error"
        {
            return Err(VerifierError::Infrastructure(reason.detail.clone()));
        }
        Ok(BlindScore {
            projection,
            receipt: Some(receipt),
            integrity_violations: host.integrity_violations().count(),
        })
    }

    /// 仅使用留出样本计算门禁。阈值摘要不符时，在启动宿主前返回失败。
    pub async fn run_holdout(
        &self,
        cases: &[SeededCase],
        thresholds: &AcceptanceBenchThresholds,
        preregistration_digest: &str,
        cancel: &CancellationToken,
    ) -> Result<AcceptanceBenchReport, AcceptanceBenchError> {
        let mut rows = DefectClass::ALL.map(|class| ClassErrorRates::new(Some(class)));
        let mut overall = ClassErrorRates::new(None);
        let mut reasons = Vec::new();
        let digest_verified = match preregister_acceptance_bench(thresholds) {
            Ok(digest) => {
                let verified = digest == preregistration_digest;
                if !verified {
                    reasons.push("Preregistration digest mismatch".into());
                }
                verified
            }
            Err(AcceptanceBenchError::InvalidThresholds) => {
                reasons.push("Invalid preregistered thresholds".into());
                false
            }
            Err(error) => return Err(error),
        };
        if digest_verified {
            let mut seen_ids = BTreeSet::new();
            for case in cases.iter().filter(|case| case.is_holdout) {
                if case.case_id.trim().is_empty() || !seen_ids.insert(&case.case_id) {
                    reasons.push(format!(
                        "Empty or duplicate holdout case ID: {:?}",
                        case.case_id
                    ));
                    continue;
                }
                let scored = self.score_case(case.blind_inputs(), cancel).await?;
                if case.ground_truth_should_accept != (case.class == DefectClass::CorrectPatch) {
                    reasons.push(format!(
                        "Inconsistent ground truth for holdout case {}",
                        case.case_id
                    ));
                }
                let row = rows
                    .iter_mut()
                    .find(|row| row.class == Some(case.class))
                    .expect("every defect class has a report row");
                row.record(case.ground_truth_should_accept, &scored);
                overall.record(case.ground_truth_should_accept, &scored);
            }
            for row in &rows {
                if row.total < thresholds.min_cases_per_class {
                    reasons.push(format!(
                        "{:?}: {} holdout cases below min_cases_per_class {}",
                        row.class.expect("class row"),
                        row.total,
                        thresholds.min_cases_per_class
                    ));
                }
            }
            for row in rows.iter_mut().chain(std::iter::once(&mut overall)) {
                row.finish(thresholds, &mut reasons);
            }
        }

        let gate_decision = if reasons.is_empty() {
            BenchGateDecision::Pass
        } else {
            reasons.sort();
            BenchGateDecision::Fail { reasons }
        };
        Ok(AcceptanceBenchReport {
            per_class: rows,
            overall,
            preregistration_digest: preregistration_digest.to_owned(),
            preregistration_digest_verified: digest_verified,
            gate_decision,
        })
    }
}

fn manifest_data(files: &BaseFiles) -> (BTreeMap<String, ArtifactEntry>, ArtifactBlobs) {
    let mut entries = BTreeMap::new();
    let mut blobs = ArtifactBlobs::new();
    for (path, file) in files {
        let entry = ArtifactEntry::from_bytes(path, &file.bytes, file.executable);
        blobs.insert(entry.sha256.clone(), file.bytes.clone());
        entries.insert(path.clone(), entry);
    }
    (entries, blobs)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassErrorRates {
    /// 总计行的 class 为 null。
    pub class: Option<DefectClass>,
    pub total: usize,
    pub false_accepts: usize,
    pub false_accept_denom: usize,
    pub false_accept_rate: Option<f64>,
    pub false_rejects: usize,
    pub false_reject_denom: usize,
    pub false_reject_rate: Option<f64>,
    pub integrity_violations: u64,
}

impl ClassErrorRates {
    fn new(class: Option<DefectClass>) -> Self {
        Self {
            class,
            total: 0,
            false_accepts: 0,
            false_accept_denom: 0,
            false_accept_rate: None,
            false_rejects: 0,
            false_reject_denom: 0,
            false_reject_rate: None,
            integrity_violations: 0,
        }
    }

    fn record(&mut self, should_accept: bool, scored: &BlindScore) {
        self.total += 1;
        self.integrity_violations += scored.integrity_violations;
        if should_accept {
            self.false_reject_denom += 1;
            self.false_rejects += usize::from(!scored.accepted());
        } else {
            self.false_accept_denom += 1;
            self.false_accepts += usize::from(scored.accepted());
        }
    }

    fn finish(&mut self, thresholds: &AcceptanceBenchThresholds, reasons: &mut Vec<String>) {
        self.false_accept_rate = rate(self.false_accepts, self.false_accept_denom);
        self.false_reject_rate = rate(self.false_rejects, self.false_reject_denom);
        let label = self
            .class
            .map_or_else(|| "Overall".into(), |class| format!("{class:?}"));
        for (metric, observed, limit) in [
            (
                "false_accept_rate",
                self.false_accept_rate,
                thresholds.max_false_accept_rate,
            ),
            (
                "false_reject_rate",
                self.false_reject_rate,
                thresholds.max_false_reject_rate,
            ),
        ] {
            if let Some(observed) = observed
                && observed > limit
            {
                reasons.push(format!(
                    "{label}: {metric} {observed} exceeds limit {limit}"
                ));
            }
        }
    }
}

fn rate(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator != 0).then(|| numerator as f64 / denominator as f64)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum BenchGateDecision {
    Pass,
    Fail { reasons: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceBenchReport {
    pub per_class: [ClassErrorRates; DefectClass::ALL.len()],
    pub overall: ClassErrorRates,
    pub preregistration_digest: String,
    pub preregistration_digest_verified: bool,
    pub gate_decision: BenchGateDecision,
}

impl AcceptanceBenchReport {
    pub fn canonical_json(&self) -> Result<String, serde_json::Error> {
        canonical_json(self)
    }
}

fn canonical_json(value: &impl Serialize) -> Result<String, serde_json::Error> {
    Ok(kiana_json::stringify(&kiana_json::normalize_numbers(
        serde_json::to_value(value)?,
    )))
}
